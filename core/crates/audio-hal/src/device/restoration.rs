//! Devolver o device como o player o achou.

use coreaudio_sys::*;

use super::query::{hog_owner, live_physical, physical_format};
use super::{HoggedDevice, SCOPE_GLOBAL, same_rate, wait_for_physical_format, wait_for_rate};
use crate::ffi::{get_property, property_address, set_property};
use audio_domain::recovery::PhysicalFormat;

/// Só se restaura rate, formato e volume de um device vivo e ainda nosso. Escrever num device
/// que outro processo tomou mexeria no áudio dele; num device que sumiu, cada escrita só
/// espera o teto.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "são fatos lidos do device, separados para a regra ter teste sem hardware"
)]
fn give_back_decision(
    hogged: bool,
    alive: bool,
    owner: Option<pid_t>,
    me: pid_t,
) -> GiveBackDecision {
    if !hogged || !alive {
        return GiveBackDecision::Forget;
    }
    match owner {
        Some(owner) if owner == me => GiveBackDecision::Now,
        Some(_) => GiveBackDecision::Forget,
        None => GiveBackDecision::Later,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GiveBackDecision {
    Now,
    /// Não há o que devolver, ou não é mais nosso.
    Forget,
    /// O device não diz o dono. Escrever nele agora poderia mexer no de outro app, e esquecê-lo o deixaria preso.
    Later,
}

/// No compartilhado, a soltura final só devolve o rate original a um device vivo, sem dono do
/// hog e ainda no rate que o player pôs: quem trocou o rate depois, como uma DAW, fez de
/// propósito.
fn may_restore_shared_rate(
    alive: bool,
    owner: Option<pid_t>,
    live_rate: f64,
    imposed_rate: f64,
    original_rate: f64,
) -> bool {
    alive
        && owner == Some(-1)
        && same_rate(live_rate, imposed_rate)
        && !same_rate(original_rate, imposed_rate)
}

/// A soltura final do modo compartilhado: devolve o rate de antes do player, se ainda couber.
/// Formato e volume nunca são restaurados no compartilhado.
pub fn restore_shared_rate(
    device: AudioObjectID,
    original_rate: f64,
    imposed_rate: f64,
) -> Result<(), String> {
    let address = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
    let live_rate = get_property::<f64>(device, &address).unwrap_or(0.0);
    if !may_restore_shared_rate(
        crate::device_watch::is_alive(device),
        hog_owner(device),
        live_rate,
        imposed_rate,
        original_rate,
    ) {
        return Ok(());
    }
    if set_property(device, &address, &original_rate) != 0
        || !wait_for_rate(device, original_rate, None)
    {
        return Err("não consegui devolver o sample rate original ao device".to_string());
    }
    Ok(())
}

/// Um device que ficou no rate ou no formato que o player pôs, porque a volta falhou.
#[derive(Debug)]
pub struct Unrestored {
    stream_id: AudioObjectID,
    /// O formato físico em que ele ficou, que inclui o rate.
    left_in: PhysicalFormat,
    error: String,
}

impl Unrestored {
    /// O erro da volta, enquanto o device continuar como ficou. `None` se alguém já o ajustou ou se ele
    /// sumiu.
    pub fn pending_error(&self) -> Option<&str> {
        let unchanged =
            live_physical(self.stream_id).is_some_and(|format| format.same_as(&self.left_in));
        unchanged.then_some(self.error.as_str())
    }
}

impl HoggedDevice {
    /// Devolve o device ao estado original agora, em vez de esperar o `Drop`, e informa o que
    /// falhou. Chamar de novo (ou pelo `Drop`) não repete o trabalho, e só tenta o que `owner_unknown` deixou.
    pub fn finish(&mut self) -> Result<(), String> {
        self.restore();
        match self.restore_error.take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Depois de `finish`: o device não disse o dono, e não foi devolvido. Guarde-o e chame `finish` de novo.
    pub fn owner_unknown(&self) -> bool {
        self.hogged
    }

    /// Como o device ficou depois de `finish` falhar com `error`. `None` se o formato voltou e o que falhou
    /// foi outra coisa, ou se ele sumiu.
    pub fn unrestored(&self, error: String) -> Option<Unrestored> {
        let left_in = live_physical(self.stream_id)?;
        if left_in.same_as(&physical_format(&self.original_physical)) {
            return None;
        }
        Some(Unrestored {
            stream_id: self.stream_id,
            left_in,
            error,
        })
    }

    fn restore(&mut self) {
        if self.device_id == kAudioObjectUnknown {
            return;
        }

        self.stop();
        if self.proc_id.is_some() {
            // SAFETY: `proc_id` foi registrado neste device e é zerado logo abaixo: ninguém o usa de
            // novo.
            let status = unsafe { AudioDeviceDestroyIOProcID(self.device_id, self.proc_id) };
            self.destroy_failed = status != 0;
            self.proc_id = None;
            // Se nem o stop nem o destroy funcionaram, o callback pode continuar vivo, e o `Playback`
            // que ele lê fica vazado de propósito.
            let playback = self.playback.take();
            if self.stop_failed && self.destroy_failed {
                std::mem::forget(playback);
            }
        }

        // No compartilhado o rate, o formato e o volume são do sistema: a soltura só para o
        // IOProc. O rate original volta na soltura final, pelo engine (ADR 0005).
        if self.shared {
            self.original_volume = -1.0;
            return;
        }

        let me = std::process::id().cast_signed();
        // O dono antes de perguntar se está vivo: o device que some no meio não responde nenhum dos dois, e não
        // pode parecer um que só não diz o dono.
        let owner = hog_owner(self.device_id);
        let alive = crate::device_watch::is_alive(self.device_id);
        match give_back_decision(self.hogged, alive, owner, me) {
            GiveBackDecision::Now => {}
            GiveBackDecision::Forget => {
                // Sem erro: não há o que o usuário possa fazer, e a perda já foi relatada.
                self.saved_formats = false;
                self.original_volume = -1.0;
                self.hogged = false;
                return;
            }
            GiveBackDecision::Later => {
                self.restore_error = Some(
                    "o device não diz quem o usa e pode continuar em modo exclusivo; o player \
                     tenta devolvê-lo no próximo Play ou ao fechar"
                        .to_string(),
                );
                return;
            }
        }

        if self.saved_formats {
            self.restore_rate_and_formats();
            self.saved_formats = false;
        }

        // Depois dos formatos, porque a reconfiguração deles descarta escritas de volume; e
        // ainda sob posse exclusiva, para que a escrita não dispute o device com outro
        // processo.
        if self.original_volume >= 0.0 {
            if !self.write_volume_confirmed(self.original_volume) {
                self.restore_error =
                    Some("não consegui devolver o volume original ao device".to_string());
            }
            self.original_volume = -1.0;
        }

        if self.hogged {
            let release: pid_t = -1;
            let hog_address = property_address(kAudioDevicePropertyHogMode, SCOPE_GLOBAL);
            if set_property(self.device_id, &hog_address, &release) != 0 {
                self.restore_error =
                    Some("não consegui liberar o modo exclusivo do device".to_string());
            }
            self.hogged = false;
        }
    }

    /// Espelha a ordem de `acquire`: o rate primeiro, confirmado, e só então os formatos. Aplicar formato
    /// enquanto o device ainda está no rate negociado escreveria sobre um estado prestes a mudar.
    fn restore_rate_and_formats(&mut self) {
        let rate_address = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
        if set_property(self.device_id, &rate_address, &self.original_rate) != 0
            || !wait_for_rate(self.device_id, self.original_rate, self.watch.as_deref())
        {
            self.restore_error =
                Some("não consegui devolver o sample rate original ao device".to_string());
        }

        let physical_address = property_address(kAudioStreamPropertyPhysicalFormat, SCOPE_GLOBAL);
        let original = physical_format(&self.original_physical);
        if set_property(self.stream_id, &physical_address, &self.original_physical) != 0
            || !wait_for_physical_format(self.stream_id, &original, self.watch.as_deref())
        {
            self.restore_error =
                Some("não consegui devolver o formato físico original ao device".to_string());
        }
        let virtual_address = property_address(kAudioStreamPropertyVirtualFormat, SCOPE_GLOBAL);
        set_property(self.stream_id, &virtual_address, &self.original_virtual);
    }
}

impl Drop for HoggedDevice {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn so_devolve_device_vivo_e_nosso_e_espera_o_que_nao_diz_o_dono() {
        let eu: pid_t = 4242;
        for (hogged, alive, owner, expected, case) in [
            (true, true, Some(eu), GiveBackDecision::Now, "ainda nosso"),
            (true, false, Some(eu), GiveBackDecision::Forget, "sumiu"),
            (true, false, None, GiveBackDecision::Forget, "sumiu calado"),
            (true, true, Some(99), GiveBackDecision::Forget, "de outro"),
            (true, true, Some(-1), GiveBackDecision::Forget, "de ninguém"),
            (true, true, None, GiveBackDecision::Later, "dono ilegível"),
            (
                false,
                true,
                Some(eu),
                GiveBackDecision::Forget,
                "nunca tomado",
            ),
            (
                false,
                true,
                None,
                GiveBackDecision::Forget,
                "nem tomado nem lido",
            ),
        ] {
            let decision = give_back_decision(hogged, alive, owner, eu);
            assert_eq!(decision, expected, "{case}");
        }
    }

    #[test]
    fn o_rate_original_so_volta_se_o_device_ainda_esta_no_rate_do_player() {
        let pode =
            |alive, owner, live| may_restore_shared_rate(alive, owner, live, 96_000.0, 44_100.0);
        assert!(pode(true, Some(-1), 96_000.0));
        assert!(!pode(true, Some(-1), 48_000.0), "outro app trocou o rate");
        assert!(!pode(true, Some(99), 96_000.0), "outro app tem o hog");
        assert!(!pode(true, None, 96_000.0), "dono ilegível");
        assert!(!pode(false, Some(-1), 96_000.0), "device que sumiu");
        assert!(
            !may_restore_shared_rate(true, Some(-1), 44_100.0, 44_100.0, 44_100.0),
            "o player não trocou o rate"
        );
    }
}
