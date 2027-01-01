//! O volume guardado para a próxima partida: de onde ele veio, se serve ao device de agora e quando é esquecido
//! (ADR 0008). Puro: quem lê o device e escreve nele é o engine.

use crate::output_mode::OutputMode;
use crate::recovery::{Problem, request_applies};
use crate::volume::{VolumeRequest, VolumeUnit};

#[derive(Debug)]
pub struct RequestedVolume {
    pub request: VolumeRequest,
    /// O UID do device em que ele foi pedido. `None` vale para qualquer um.
    uid: Option<String>,
    source: VolumeSource,
    /// O device já o assumiu.
    delivered: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VolumeSource {
    /// O `--volume`: sem cumpri-lo, a CLI prefere não tocar.
    CommandLine,
    /// O slider. Num device sem volume ajustável não há o que cumprir, e a tela avisa.
    Listener,
    /// O volume lido do device, que a próxima partida mantém. Ninguém o pediu: se não serve, sai em silêncio.
    Device,
}

impl RequestedVolume {
    pub fn by_command_line(request: VolumeRequest) -> Self {
        Self {
            request,
            uid: None,
            source: VolumeSource::CommandLine,
            delivered: false,
        }
    }

    /// O que o ouvinte pediu no slider, de 0 a 1.
    pub fn by_listener(scalar: f32, uid: Option<&str>) -> Self {
        Self::percent(scalar, uid, VolumeSource::Listener)
    }

    /// O volume em que o device está, de 0 a 1.
    pub fn read_from_device(scalar: f32, uid: Option<&str>) -> Self {
        Self::percent(scalar, uid, VolumeSource::Device)
    }

    fn percent(scalar: f32, uid: Option<&str>, source: VolumeSource) -> Self {
        Self {
            request: VolumeRequest {
                valid: true,
                unit: VolumeUnit::Percent,
                value: f64::from(scalar),
                reason: String::new(),
            },
            uid: uid.map(str::to_string),
            source,
            delivered: false,
        }
    }

    /// Vale no device de UID `uid`.
    pub fn is_for(&self, uid: &str) -> bool {
        request_applies(self.uid.as_deref(), uid)
    }

    pub fn mark_delivered(&mut self) {
        self.delivered = true;
    }

    /// O slider pediu isto ao device de UID `uid`, e não deu para escrever: ele sumiu, ou estava sob suspeita. A
    /// tela mostra o pedido, e o device continua em outro volume.
    pub fn awaits(&self, uid: Option<&str>) -> bool {
        let asked_here = uid.is_some_and(|uid| self.is_for(uid));
        self.source == VolumeSource::Listener && !self.delivered && asked_here
    }
}

/// O que o player consegue fazer com o volume do device durante a partida.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeAccess {
    Adjustable,
    /// Só se ajusta no próprio aparelho. A tela mostra o volume dele.
    ReadOnly,
    /// O device não tem volume, e a tela não tem o que mostrar.
    Absent,
    /// O volume respondia antes da aquisição e não responde mais: não se sabe em quanto a faixa sairia.
    Lost,
}

/// Uma pergunta ao device sobre o volume dele.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumeAnswer {
    pub adjustable: bool,
    pub readable: bool,
}

impl VolumeAccess {
    /// `before` é a resposta de antes da aquisição, que reconfigura o device, e `now`, a de com ele já tomado: o
    /// que sumiu também responde que não tem volume.
    pub fn from_answers(before: VolumeAnswer, now: VolumeAnswer) -> Self {
        let stopped_reading = before.readable && !now.readable;
        let stopped_adjusting = before.adjustable && !now.adjustable;
        if stopped_reading || stopped_adjusting {
            Self::Lost
        } else if now.adjustable {
            Self::Adjustable
        } else if now.readable {
            Self::ReadOnly
        } else {
            Self::Absent
        }
    }
}

/// O que a partida faz com o volume guardado.
#[derive(Debug, PartialEq, Eq)]
pub struct VolumePlan {
    /// O pedido vale neste device: sem cumpri-lo, a faixa não toca.
    pub applies: bool,
    /// O pedido é esquecido se a faixa tocar. Numa partida que falha, o ouvinte não perde o que pediu.
    pub forgets: bool,
    pub warning: Option<String>,
}

/// O device em que a faixa vai tocar.
#[derive(Clone, Copy, Debug)]
pub struct Target<'a> {
    pub uid: &'a str,
    pub name: &'a str,
    pub access: VolumeAccess,
    pub mode: OutputMode,
    pub ceiling: f64,
}

/// `Err` traz o motivo de não tocar.
pub fn plan(requested: Option<&RequestedVolume>, target: Target<'_>) -> Result<VolumePlan, String> {
    let Target {
        uid,
        name,
        access,
        mode,
        ceiling,
    } = target;
    let plan = match requested {
        None => VolumePlan {
            applies: false,
            forgets: false,
            warning: None,
        },
        Some(requested) => {
            let by_listener = requested.source == VolumeSource::Listener;
            let cannot_adjust = match access {
                VolumeAccess::ReadOnly | VolumeAccess::Absent => true,
                VolumeAccess::Adjustable | VolumeAccess::Lost => false,
            };
            let nothing_to_adjust = requested.source != VolumeSource::CommandLine && cannot_adjust;
            let asked_here = requested.is_for(uid);
            match (asked_here, nothing_to_adjust) {
                // No compartilhado, o pedido vale uma vez: aplicado, está consumido.
                (true, false) => VolumePlan {
                    applies: true,
                    forgets: mode == OutputMode::Shared,
                    warning: None,
                },
                (true, true) => VolumePlan {
                    applies: false,
                    forgets: true,
                    warning: by_listener.then(|| {
                        format!("o player não ajusta o volume de {name}: vale o do próprio device")
                    }),
                },
                // 80% num fone pode ser alto demais numa caixa. No compartilhado não há teto a que voltar: o
                // volume fica o do sistema.
                (false, false) => VolumePlan {
                    applies: false,
                    forgets: true,
                    warning: (by_listener && mode == OutputMode::Exclusive).then(|| {
                        format!(
                            "a saída agora é {name}: o volume pedido era para outro device e voltou ao teto \
                             de {:.0}%",
                            ceiling * 100.0
                        )
                    }),
                },
                // Sem volume neste device, a tela continua com o pedido, e ele espera a volta do dele. Com o
                // volume deste na tela, o pedido voltaria escondido.
                (false, true) => VolumePlan {
                    applies: false,
                    forgets: access == VolumeAccess::ReadOnly,
                    warning: None,
                },
            }
        }
    };
    // Sem pedido, só o exclusivo depende do volume: é nele que o teto protege.
    if access == VolumeAccess::Lost && (plan.applies || mode == OutputMode::Exclusive) {
        return Err(format!(
            "o volume de {name} deixou de responder; tente de novo (escolhida de novo na fila, a faixa pode sair no \
             volume do device, sem teto)"
        ));
    }
    Ok(plan)
}

/// O volume lido do device pode virar o pedido da próxima partida. Com outro app no device, não: o volume é dele, e
/// a faixa partiria nele sem teto. Se o pedido do slider ainda não chegou ao device (`awaits`), só o que for mais
/// baixo que o da tela: não se sabe qual dos dois é o último.
pub fn may_adopt(
    live: Option<f32>,
    shown: Option<f32>,
    problem: Option<Problem>,
    awaits: bool,
) -> bool {
    match problem {
        None | Some(Problem::FormatChanged | Problem::RateChanged) => {}
        Some(Problem::Disconnected | Problem::HogLost { .. }) => return false,
    }
    let Some(live) = live else {
        return false;
    };
    !awaits || shown.is_none_or(|shown| live < shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADPHONES: &str = "fone";
    const DAC: &str = "dac";

    fn on(uid: &'static str, access: VolumeAccess, mode: OutputMode) -> Target<'static> {
        Target {
            uid,
            name: "DAC",
            access,
            mode,
            ceiling: 0.5,
        }
    }

    fn by_command_line() -> RequestedVolume {
        RequestedVolume::by_command_line(crate::volume::parse_volume("35"))
    }

    fn from_headphones() -> [RequestedVolume; 2] {
        [
            RequestedVolume::by_listener(0.1, Some(HEADPHONES)),
            RequestedVolume::read_from_device(0.1, Some(HEADPHONES)),
        ]
    }

    #[test]
    fn no_device_em_que_foi_pedido_o_volume_vale() {
        for requested in from_headphones() {
            for (mode, forgets) in [(OutputMode::Exclusive, false), (OutputMode::Shared, true)] {
                let target = on(HEADPHONES, VolumeAccess::Adjustable, mode);
                let expected = VolumePlan {
                    applies: true,
                    forgets,
                    warning: None,
                };
                assert_eq!(plan(Some(&requested), target), Ok(expected), "{mode:?}");
            }
        }
    }

    #[test]
    fn so_espera_chegar_o_que_o_slider_pediu_a_este_device() {
        let [mut asked, read] = from_headphones();
        assert!(asked.awaits(Some(HEADPHONES)));
        assert!(!asked.awaits(Some(DAC)), "é de outro device");
        assert!(!asked.awaits(None), "não há device em uso");
        assert!(!read.awaits(Some(HEADPHONES)), "veio do device");
        assert!(!by_command_line().awaits(Some(HEADPHONES)));

        asked.mark_delivered();
        assert!(!asked.awaits(Some(HEADPHONES)), "já chegou");
    }

    /// Só o slider avisa: o volume que o player leu do device ninguém pediu.
    #[test]
    fn o_pedido_que_nao_serve_e_esquecido_e_so_o_do_slider_avisa() {
        for (uid, access, text) in [
            (HEADPHONES, VolumeAccess::ReadOnly, "não ajusta o volume"),
            (HEADPHONES, VolumeAccess::Absent, "não ajusta o volume"),
            (DAC, VolumeAccess::Adjustable, "voltou ao teto de 50%"),
        ] {
            let target = on(uid, access, OutputMode::Exclusive);
            let [asked, read] = from_headphones().map(|requested| {
                let plan = plan(Some(&requested), target).expect("a faixa toca");
                assert!(!plan.applies && plan.forgets, "{text}");
                plan.warning
            });
            assert!(asked.is_some_and(|warning| warning.contains(text)));
            assert_eq!(read, None, "{text}");
        }
        let shared = on(DAC, VolumeAccess::Adjustable, OutputMode::Shared);
        let [asked, _] = from_headphones();
        let plan = plan(Some(&asked), shared).expect("a faixa toca");
        assert_eq!(plan.warning, None, "sem teto, o volume é o do sistema");
    }

    /// O volume que só se lê toma o lugar do pedido na tela.
    #[test]
    fn o_pedido_de_outro_device_so_espera_se_este_nao_tem_volume_para_mostrar() {
        for requested in from_headphones() {
            for mode in [OutputMode::Exclusive, OutputMode::Shared] {
                for (access, forgets) in [
                    (VolumeAccess::Absent, false),
                    (VolumeAccess::ReadOnly, true),
                ] {
                    let expected = VolumePlan {
                        applies: false,
                        forgets,
                        warning: None,
                    };
                    let target = on(DAC, access, mode);
                    assert_eq!(plan(Some(&requested), target), Ok(expected), "{mode:?}");
                }
            }
        }
    }

    /// O engine tenta cumpri-lo, e a recusa do device impede a faixa de tocar.
    #[test]
    fn o_volume_da_linha_de_comando_vale_em_qualquer_device() {
        for access in [
            VolumeAccess::Adjustable,
            VolumeAccess::ReadOnly,
            VolumeAccess::Absent,
        ] {
            let target = on(DAC, access, OutputMode::Exclusive);
            let plan = plan(Some(&by_command_line()), target).expect("quem recusa é o device");
            assert!(plan.applies && !plan.forgets, "{access:?}");
        }
    }

    #[test]
    fn sem_o_volume_que_respondia_a_faixa_so_toca_se_nada_dependia_dele() {
        let [asked, _] = from_headphones();
        for (requested, uid, mode, plays) in [
            (None, HEADPHONES, OutputMode::Exclusive, false),
            (None, HEADPHONES, OutputMode::Shared, true),
            (Some(&asked), HEADPHONES, OutputMode::Exclusive, false),
            (Some(&asked), HEADPHONES, OutputMode::Shared, false),
            (Some(&asked), DAC, OutputMode::Exclusive, false),
            (Some(&asked), DAC, OutputMode::Shared, true),
        ] {
            let planned = plan(requested, on(uid, VolumeAccess::Lost, mode));
            assert_eq!(planned.is_ok(), plays, "{uid}, {mode:?}: {planned:?}");
        }
    }

    #[test]
    fn o_volume_so_se_perdeu_se_respondia_antes() {
        let answer = |adjustable, readable| VolumeAnswer {
            adjustable,
            readable,
        };
        let (ok, fixed, none) = (
            answer(true, true),
            answer(false, true),
            answer(false, false),
        );
        let hidden = answer(true, false);
        for (before, now, expected) in [
            (ok, ok, VolumeAccess::Adjustable),
            (ok, fixed, VolumeAccess::Lost),
            (ok, none, VolumeAccess::Lost),
            (ok, hidden, VolumeAccess::Lost),
            (fixed, fixed, VolumeAccess::ReadOnly),
            (fixed, none, VolumeAccess::Lost),
            (none, none, VolumeAccess::Absent),
            (none, ok, VolumeAccess::Adjustable),
            (fixed, ok, VolumeAccess::Adjustable),
            (hidden, hidden, VolumeAccess::Adjustable),
            (hidden, ok, VolumeAccess::Adjustable),
        ] {
            let access = VolumeAccess::from_answers(before, now);
            assert_eq!(access, expected, "{before:?} e depois {now:?}");
        }
    }

    #[test]
    fn so_o_volume_do_ouvinte_vira_pedido() {
        let taken = Some(Problem::HogLost { owner: 99 });
        for (live, shown, problem, suspect, expected, case) in [
            (Some(0.9), Some(0.3), None, false, true, "mudado por fora"),
            (Some(0.9), None, None, false, true, "a tela não sabia"),
            (None, Some(0.3), None, false, false, "não se lê"),
            (Some(0.1), Some(0.3), taken, false, false, "de outro app"),
            (
                Some(0.1),
                Some(0.3),
                Some(Problem::Disconnected),
                false,
                false,
                "sumiu",
            ),
            (
                Some(0.9),
                Some(0.3),
                Some(Problem::FormatChanged),
                false,
                true,
                "só o formato mudou",
            ),
            (Some(0.45), Some(0.1), None, true, false, "slider abaixo"),
            (Some(0.1), Some(0.45), None, true, true, "device abaixo"),
            (Some(0.45), Some(0.45), None, true, false, "os dois iguais"),
        ] {
            assert_eq!(may_adopt(live, shown, problem, suspect), expected, "{case}");
        }
    }
}
