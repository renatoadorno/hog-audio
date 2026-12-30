//! A saída padrão do macOS: qual é, e quando ela parou de mudar.

use coreaudio_sys::*;
use std::time::Duration;

use super::query::{OutputDevice, query_output_device};
use super::{Check, Clock, SCOPE_GLOBAL, SystemClock, wait_until, wait_until_by};
use crate::device_watch::{WatchState, Watched};
use crate::ffi::{get_property, os_status_text, property_address};

/// Entre as duas leituras da saída padrão que precisam bater. A volta dela depois de um hog
/// solto não depende desta folga: quem soltou espera a volta com `wait_for_default_output`.
const DEFAULT_OUTPUT_SETTLE: Duration = Duration::from_millis(150);

/// A saída padrão que muda sem parar por mais que isto não tem para onde seguir.
const DEFAULT_OUTPUT_LIMIT: Duration = Duration::from_secs(1);

/// Quanto a troca para o compartilhado espera o macOS devolver a saída padrão ao device solto.
/// Medido em 31/10/2026 no MacBook Air M1: ela já voltou quando a soltura do hog termina.
pub const DEFAULT_OUTPUT_RETURN_LIMIT: Duration = Duration::from_secs(1);

fn default_output_id() -> Result<AudioObjectID, OSStatus> {
    get_property(
        kAudioObjectSystemObject,
        &property_address(kAudioHardwarePropertyDefaultOutputDevice, SCOPE_GLOBAL),
    )
}

/// A saída padrão depois de assentar: a mesma em duas leituras seguidas, com
/// `DEFAULT_OUTPUT_SETTLE` entre elas. Uma notificação no meio adianta a leitura seguinte.
/// `None` se ela não assentou dentro do prazo.
pub fn settled_default_output(watch: Option<&WatchState>) -> Option<AudioObjectID> {
    settle(&SystemClock, || default_output_id().ok(), watch)
}

/// A regra de `settled_default_output`, com o relógio e a leitura de quem chama.
fn settle(
    clock: &impl Clock,
    mut read: impl FnMut() -> Option<AudioObjectID>,
    watch: Option<&WatchState>,
) -> Option<AudioObjectID> {
    let mut last = None;
    let mut settled = None;
    wait_until_by(
        clock,
        || {
            let now = read().filter(|&id| id != kAudioObjectUnknown);
            if now.is_some() && now == last {
                settled = now;
                return Check::Ready;
            }
            last = now;
            Check::NotYet
        },
        watch.map(|watch| (watch, Watched::DefaultOutput)),
        DEFAULT_OUTPUT_SETTLE,
        DEFAULT_OUTPUT_LIMIT,
    );
    settled
}

/// Depois de um hog solto, o macOS devolve a saída padrão ao device. Espera até ela voltar a
/// `device`, até `limit`; `false` se não voltou.
pub fn wait_for_default_output(
    device: AudioObjectID,
    watch: Option<&WatchState>,
    limit: Duration,
) -> bool {
    wait_until(
        || match default_output_id() {
            Ok(id) if id == device => Check::Ready,
            _ => Check::NotYet,
        },
        watch.map(|watch| (watch, Watched::DefaultOutput)),
        Duration::from_millis(10),
        limit,
    )
}

/// Descreve o device de saída padrão.
pub fn query_default_output_device() -> Result<OutputDevice, String> {
    let id = default_output_id().map_err(|s| {
        format!(
            "não encontrei o device de saída padrão: {}",
            os_status_text(s)
        )
    })?;

    if id == kAudioObjectUnknown {
        return Err("não encontrei o device de saída padrão".to_string());
    }
    query_output_device(id)
}

#[cfg(test)]
mod tests {
    use super::super::{SCOPE_OUTPUT, testing};
    use super::*;
    use crate::ffi::{get_property_array, set_property};
    use std::cell::Cell;
    use std::time::Instant;

    /// Outra saída que o macOS aceita como padrão, além de `current`.
    fn other_output(current: AudioObjectID) -> Option<AudioObjectID> {
        let devices: Vec<AudioObjectID> = get_property_array(
            kAudioObjectSystemObject,
            &property_address(kAudioHardwarePropertyDevices, SCOPE_GLOBAL),
        )
        .ok()?;
        devices.into_iter().filter(|&id| id != current).find(|&id| {
            get_property::<u32>(
                id,
                &property_address(kAudioDevicePropertyDeviceCanBeDefaultDevice, SCOPE_OUTPUT),
            )
            .is_ok_and(|allowed| allowed != 0)
        })
    }

    const HEADPHONES: Option<AudioObjectID> = Some(71);
    const DAC: Option<AudioObjectID> = Some(82);

    /// Só anda quando a espera dorme.
    struct SimulatedClock {
        started: Instant,
        slept: Cell<Duration>,
    }

    impl Clock for SimulatedClock {
        fn now(&self) -> Instant {
            self.started + self.slept.get()
        }

        fn sleep(&self, pause: Duration) {
            self.slept.set(self.slept.get() + pause);
        }
    }

    /// Lê `outputs` em ordem, repetindo a lista se a espera pedir mais. Devolve a saída que valeu e quando foi cada
    /// leitura.
    fn settle_over(outputs: &[Option<AudioObjectID>]) -> (Option<AudioObjectID>, Vec<Duration>) {
        let clock = SimulatedClock {
            started: Instant::now(),
            slept: Cell::new(Duration::ZERO),
        };
        let mut read_at = Vec::new();
        let settled = settle(
            &clock,
            || {
                let output = outputs[read_at.len() % outputs.len()];
                read_at.push(clock.slept.get());
                output
            },
            None,
        );
        (settled, read_at)
    }

    /// A primeira leitura nunca vale sozinha, porque a saída pode estar mudando.
    #[test]
    fn a_saida_padrao_so_vale_na_segunda_leitura_igual() {
        let (assentada, leituras) = settle_over(&[DAC]);

        assert_eq!(assentada, DAC);
        assert_eq!(leituras, [Duration::ZERO, DEFAULT_OUTPUT_SETTLE]);
    }

    #[test]
    fn a_saida_padrao_que_muda_ou_some_recomeca_a_contagem() {
        let ninguem = Some(kAudioObjectUnknown);
        for (saidas, valeu) in [
            (vec![HEADPHONES, DAC, DAC], DAC),
            (vec![DAC, None, DAC, DAC], DAC),
            (vec![ninguem, ninguem, HEADPHONES, HEADPHONES], HEADPHONES),
        ] {
            let (assentada, leituras) = settle_over(&saidas);
            assert_eq!(assentada, valeu, "{saidas:?}");
            assert_eq!(leituras.len(), saidas.len(), "{saidas:?}");
        }
    }

    #[test]
    fn a_saida_padrao_que_nunca_assenta_desiste_no_prazo() {
        let (assentada, leituras) = settle_over(&[HEADPHONES, DAC]);

        assert_eq!(assentada, None);
        assert_eq!(leituras.last(), Some(&DEFAULT_OUTPUT_LIMIT));
    }

    #[test]
    #[ignore = "precisa de duas saídas de áudio; troca a saída padrão por um instante, sem som"]
    fn a_saida_padrao_trocada_avisa_e_assenta_no_device_novo() {
        testing::wait_for_settled_output();
        let watch = crate::device_watch::default_output_watch().expect("deveria registrar");
        let original = settled_default_output(Some(&watch)).expect("a saída padrão");
        let Some(outra) = other_output(original) else {
            eprintln!("pulando: só há uma saída de áudio");
            return;
        };
        let endereco = property_address(kAudioHardwarePropertyDefaultOutputDevice, SCOPE_GLOBAL);
        let vista = watch.generation(Watched::DefaultOutput);

        let trocou = set_property(kAudioObjectSystemObject, &endereco, &outra);
        let avisou = watch.wait_for_change(Watched::DefaultOutput, vista, Duration::from_secs(2));
        let assentou = settled_default_output(Some(&watch));
        set_property(kAudioObjectSystemObject, &endereco, &original);
        let voltou = settled_default_output(Some(&watch));

        assert_eq!(trocou, 0, "o macOS recusou a troca da saída padrão");
        assert!(avisou, "a troca da saída padrão não gerou notificação");
        assert_eq!(assentou, Some(outra));
        assert_eq!(voltou, Some(original), "a saída padrão deveria ter voltado");
    }
}
