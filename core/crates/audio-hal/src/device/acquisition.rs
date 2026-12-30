//! Segurar o device: no exclusivo, hog, rate e formato, nesta ordem; no compartilhado, só o rate (ADR 0005).

use coreaudio_sys::*;

use super::query::{
    OutputDevice, format_family, hog_owner, pcm_format, physical_format, process_name,
    without_mixing_flag,
};
use super::{
    HoggedDevice, SCOPE_GLOBAL, same_rate, wait_for_physical_format, wait_for_rate,
    wait_for_stream_format,
};
use crate::device_watch::Watched;
use crate::ffi::{get_property, os_status_text, property_address, set_property};
use audio_domain::format::{Assumed, FileFormat, check_assumed};
use audio_domain::recovery::{Baseline, SharedBaseline};

/// O erro de quando outro app já tem o device em modo exclusivo.
fn hog_busy_message(owner: pid_t, app: Option<&str>) -> String {
    format!(
        "o device está em uso exclusivo por {} (pid {owner})",
        app.unwrap_or("outro app")
    )
}

/// Confere que ninguém tem o hog, antes de qualquer escrita: num device de outro app, escrever mexeria no áudio
/// dele. O nosso próprio pid também é erro — reescrever o hog com o mesmo pid o desliga.
fn confirm_free(device: AudioObjectID) -> Result<(), String> {
    let me = std::process::id().cast_signed();
    match hog_owner(device) {
        Some(owner) if owner == me => {
            Err("este processo já tem o device em modo exclusivo".to_string())
        }
        Some(owner) if owner > 0 => Err(hog_busy_message(owner, process_name(owner).as_deref())),
        Some(_) => Ok(()),
        // O dono pode ser este processo, de uma volta que ficou para depois: escrever o soltaria.
        None => Err("não consegui ler quem usa o device em modo exclusivo".to_string()),
    }
}

/// Confere que o hog é deste processo. `unowned` é a causa quando não é de ninguém.
fn confirm_hog(device: AudioObjectID, unowned: &str) -> Result<(), String> {
    match hog_owner(device) {
        Some(owner) if owner == std::process::id().cast_signed() => Ok(()),
        Some(owner) if owner > 0 => Err(hog_busy_message(owner, process_name(owner).as_deref())),
        Some(_) => Err(unowned.to_string()),
        None => Err("não consegui ler quem usa o device em modo exclusivo".to_string()),
    }
}

/// O callback pode chegar ao formato físico depois dele. Só o não misturável promete chegar; sem listener
/// para isso, a espera confere no intervalo.
fn wait_for_callback_format(stream: AudioObjectID, target: &AudioStreamBasicDescription) -> bool {
    let target = physical_format(&without_mixing_flag(target));
    wait_for_stream_format(stream, kAudioStreamPropertyVirtualFormat, None, |current| {
        physical_format(&without_mixing_flag(current)).same_as(&target)
    })
}

impl HoggedDevice {
    /// As etapas do modo exclusivo, na ordem em que correm: hog, rate e formato. A que falha deixa marcado o que
    /// já mudou, e `restore` o devolve.
    pub fn acquire(
        &mut self,
        device: &OutputDevice,
        rate: f64,
        physical: &AudioStreamBasicDescription,
    ) -> Result<(), String> {
        // Uma segunda aquisição gravaria o estado já modificado por cima do original, e a
        // restauração passaria a devolver o device ao estado errado.
        if self.saved_formats || self.hogged {
            return Err("este device já foi tomado por esta instância".to_string());
        }

        self.device_id = device.id;
        self.stream_id = device.stream_id;

        // Com o hog de outro app, nada aqui pode ficar marcado para restaurar.
        confirm_free(self.device_id)?;
        self.save_original()?;
        self.take_hog()?;
        self.switch_rate(self.original_rate, rate)?;

        // Formatos de faixa contínua chegam com a taxa zerada; é aqui que ela vira concreta.
        let target = AudioStreamBasicDescription {
            mSampleRate: rate,
            ..*physical
        };
        self.switch_physical_format(&target)?;
        self.switch_callback_format(&target);
        self.stream_format = self.callback_format()?;

        self.record_baseline()?;
        Ok(())
    }

    /// Guarda o que `restore` vai devolver, lido do hardware agora.
    ///
    /// `OutputDevice::nominal_rate` não serve: ele pode ter sido lido com o hardware ainda retido por
    /// uma sessão anterior. `Engine::load` consulta o device antes de soltá-lo, de propósito, para
    /// poder negociar sem apagar a faixa em reprodução se a negociação falhar. Um valor
    /// cacheado dessa consulta não é o rate original do hardware — é o rate que a própria
    /// sessão anterior impôs. Confiar nele aqui gravaria o restaurar errado e, se coincidir
    /// com o rate da faixa nova, também pularia a troca de rate (`switch_rate`) com o
    /// hardware já devolvido a outra taxa por baixo. A fonte da verdade tem que ser o
    /// hardware agora, com o device já livre — `stop_and_release` sempre roda antes de
    /// qualquer `acquire` —, tanto para o que restaurar quanto para decidir a troca.
    fn save_original(&mut self) -> Result<(), String> {
        self.original_rate = self.live_rate()?;

        let physical_address = property_address(kAudioStreamPropertyPhysicalFormat, SCOPE_GLOBAL);
        let virtual_address = property_address(kAudioStreamPropertyVirtualFormat, SCOPE_GLOBAL);
        let (Ok(original_physical), Ok(original_virtual)) = (
            get_property::<AudioStreamBasicDescription>(self.stream_id, &physical_address),
            get_property::<AudioStreamBasicDescription>(self.stream_id, &virtual_address),
        ) else {
            return Err(
                "não consegui ler o formato atual do device para poder restaurá-lo depois"
                    .to_string(),
            );
        };
        self.original_physical = original_physical;
        self.original_virtual = original_virtual;
        Ok(())
    }

    fn live_rate(&self) -> Result<f64, String> {
        let address = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
        get_property(self.device_id, &address).map_err(|_| {
            "não consegui ler o sample rate atual do device para poder restaurá-lo depois"
                .to_string()
        })
    }

    /// Vem antes de mexer no formato: só o dono exclusivo troca o formato físico de
    /// maneira confiável, e é ele que impede o mixer de somar outros clientes ao stream.
    fn take_hog(&mut self) -> Result<(), String> {
        let address = property_address(kAudioDevicePropertyHogMode, SCOPE_GLOBAL);
        let me = std::process::id().cast_signed();
        let status = set_property(self.device_id, &address, &me);
        if status != 0 {
            return Err(format!(
                "não consegui tomar o device em modo exclusivo: {}",
                os_status_text(status)
            ));
        }

        // O set pode devolver sucesso sem que o device seja nosso. Marcado antes de conferir, porque o dono
        // que não se lê pode ser este processo; `restore` confere de novo, e só escreve no que é nosso.
        self.hogged = true;
        self.saved_formats = true;
        confirm_hog(self.device_id, "o device não confirmou o modo exclusivo")
    }

    /// Troca o rate, se o device não está nele, e espera o device assumir.
    fn switch_rate(&self, live: f64, target: f64) -> Result<(), String> {
        if same_rate(live, target) {
            return Ok(());
        }
        let address = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
        let status = set_property(self.device_id, &address, &target);
        if status != 0 {
            return Err(format!(
                "o device recusou o sample rate: {}",
                os_status_text(status)
            ));
        }
        if !wait_for_rate(self.device_id, target, self.watch.as_deref()) {
            return Err(
                "o device não assumiu o sample rate pedido dentro do tempo esperado".to_string(),
            );
        }
        Ok(())
    }

    fn switch_physical_format(&self, target: &AudioStreamBasicDescription) -> Result<(), String> {
        let address = property_address(kAudioStreamPropertyPhysicalFormat, SCOPE_GLOBAL);
        let status = set_property(self.stream_id, &address, target);
        if status != 0 {
            return Err(format!(
                "o device recusou o formato físico: {}",
                os_status_text(status)
            ));
        }
        // O virtual e o formato de entrega só são lidos depois de o físico assentar; lidos antes, o
        // decodificador prepararia o som para o formato velho. Sem falhar no teto: um device que
        // ajustou o pedido nunca assenta nele, e quem julga o que ele assumiu é `confirm_assumed`.
        let requested = physical_format(target);
        wait_for_physical_format(self.stream_id, &requested, self.watch.as_deref());
        Ok(())
    }

    /// O ideal é o IOProc ver exatamente o formato físico. Muitos devices recusam e mantêm
    /// float32 no formato virtual — o que ainda preserva os bits, porque a conversão de
    /// inteiro de até 24 bits para float32 e de volta é exata.
    fn switch_callback_format(&mut self, target: &AudioStreamBasicDescription) {
        let address = property_address(kAudioStreamPropertyVirtualFormat, SCOPE_GLOBAL);
        self.virtual_format_locked = set_property(self.stream_id, &address, target) == 0;
        // No misturável o callback fica em float32, e a espera iria sempre até o prazo. Sem falhar no teto,
        // pelo mesmo motivo do físico.
        if target.mFormatFlags & kAudioFormatFlagIsNonMixable != 0 {
            wait_for_callback_format(self.stream_id, target);
        }
    }

    fn callback_format(&self) -> Result<AudioStreamBasicDescription, String> {
        let address = property_address(kAudioStreamPropertyVirtualFormat, SCOPE_GLOBAL);
        get_property(self.stream_id, &address).map_err(|_| {
            "não consegui ler o formato que o device vai entregar ao callback".to_string()
        })
    }

    /// Guarda como linha de base o rate e o formato físico em que o device ficou, e os devolve: é contra isso
    /// que uma mudança por fora é julgada depois.
    fn record_baseline(&mut self) -> Result<(f64, AudioStreamBasicDescription), String> {
        let (nominal_rate, physical) = self.settled_state()?;
        self.baseline = Some(Baseline {
            pid: std::process::id().cast_signed(),
            nominal_rate,
            physical: physical_format(&physical),
        });
        Ok((nominal_rate, physical))
    }

    /// O rate e o formato físico em que o device ficou: o que ele assumiu, e não o que pedimos.
    fn settled_state(&self) -> Result<(f64, AudioStreamBasicDescription), String> {
        let rate = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
        let physical = property_address(kAudioStreamPropertyPhysicalFormat, SCOPE_GLOBAL);
        let (Ok(nominal_rate), Ok(physical)) = (
            get_property::<f64>(self.device_id, &rate),
            get_property::<AudioStreamBasicDescription>(self.stream_id, &physical),
        ) else {
            return Err(
                "não consegui ler o estado final do device depois de configurá-lo".to_string(),
            );
        };
        Ok((nominal_rate, physical))
    }

    /// A última conferência do modo exclusivo, com o volume já no lugar e antes de `start`: o device ainda é
    /// do player, recebe a faixa sem perda, e o callback pede o formato em que o som foi preparado. O `noErr`
    /// das escritas não garante nada disso, e um device lento pode mudar depois da aquisição.
    pub fn confirm_assumed(&mut self, file: &FileFormat) -> Result<(), String> {
        confirm_hog(
            self.device_id,
            "o device saiu do modo exclusivo durante a partida; tente de novo",
        )?;
        let (nominal_rate, physical) = self.record_baseline()?;
        let callback = property_address(kAudioStreamPropertyVirtualFormat, SCOPE_GLOBAL);
        let callback = get_property::<AudioStreamBasicDescription>(self.stream_id, &callback)
            .map_err(|_| "não consegui reler o formato do callback antes de tocar".to_string())?;
        let assumed = Assumed {
            nominal_rate,
            physical: pcm_format(&physical),
            callback: pcm_format(&callback),
        };
        check_assumed(file, &assumed)?;
        let delivered = physical_format(&self.stream_format);
        if !physical_format(&callback).same_as(&delivered) {
            return Err(
                "o device mudou o formato do callback durante a partida, e o som já preparado \
                 sairia como ruído; tente de novo"
                    .to_string(),
            );
        }
        Ok(())
    }

    /// Segura o device no modo compartilhado (ADR 0005): troca só o rate, sem tomar o
    /// hog e sem gravar formato nenhum. `physical` é o formato que a negociação escolheu, e o
    /// device tem de estar nele. Sem o hog, `restore` não escreve nada: a soltura deste device
    /// só para e destrói o IOProc.
    pub fn acquire_shared(
        &mut self,
        device: &OutputDevice,
        rate: f64,
        physical: &AudioStreamBasicDescription,
    ) -> Result<(), String> {
        if self.device_id != kAudioObjectUnknown {
            return Err("este device já foi tomado por esta instância".to_string());
        }
        self.device_id = device.id;
        self.stream_id = device.stream_id;
        self.shared = true;

        confirm_free(self.device_id)?;
        let live_rate = self.live_rate()?;
        self.shared_rate_before = Some(live_rate);
        self.switch_rate(live_rate, rate)?;
        self.confirm_shared_format(rate, physical)?;
        self.stream_format = self.callback_format()?;

        let (nominal_rate, physical) = self.settled_state()?;
        self.shared_baseline = Some(SharedBaseline {
            nominal_rate,
            physical: physical_format(&physical),
        });
        Ok(())
    }

    /// O formato físico acompanha o rate de forma assíncrona: lido antes de assentar, um
    /// device certo pareceria errado. A conferência é a do que preserva os bits, a família no
    /// rate da faixa; o que o callback recebe é o formato virtual, que `callback_format` lê.
    fn confirm_shared_format(
        &self,
        rate: f64,
        physical: &AudioStreamBasicDescription,
    ) -> Result<(), String> {
        let expected = format_family(physical);
        let settled = wait_for_stream_format(
            self.stream_id,
            kAudioStreamPropertyPhysicalFormat,
            self.watch
                .as_deref()
                .map(|watch| (watch, Watched::PhysicalFormat)),
            |current| {
                current.mFormatID == kAudioFormatLinearPCM
                    && format_family(current) == expected
                    && same_rate(current.mSampleRate, rate)
            },
        );
        if !settled {
            return Err(
                "o formato físico do device não é o que a negociação escolheu; não vou \
                 alimentá-lo"
                    .to_string(),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hog_ocupado_diz_o_app_e_o_pid() {
        let com_nome = hog_busy_message(99, Some("Spotifast"));
        let sem_nome = hog_busy_message(99, None);
        assert!(
            com_nome.contains("Spotifast") && com_nome.contains("99"),
            "{com_nome}"
        );
        assert!(sem_nome.contains("99"), "{sem_nome}");
    }
}
