//! O veredito: se o que sai agora é bit-perfect, se não é, ou se não dá para afirmar.
//!
//! É o único lugar do core que decide isso e que escreve a palavra para o ouvinte. Quem lê os fatos são o
//! engine e o `device`.

use crate::output_mode::OutputMode;

/// Para onde o som vai, no que importa para o veredito.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// O fone ligado no Mac. O macOS aplica o volume dele nas amostras, depois do callback.
    Headphones,
    /// As caixas do Mac. O macOS processa o som delas.
    Speakers,
    /// Um device externo ligado por fio, como um DAC USB ou um HDMI.
    External,
    Bluetooth,
    AirPlay,
    /// O macOS não diz o que é, ou diz algo que o player não conhece.
    Unrecognized,
}

/// O volume que o device tem agora, e não o que foi pedido.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeLevel {
    /// O device não tem volume.
    NoControl,
    /// Ele tem, e o player não consegue ler ou acompanhar.
    Unreadable,
    /// Mudo, com o volume em qualquer ponto.
    Muted,
    BelowFull,
    /// Em 100%, que neste device não são 0 dB.
    FullWithGain,
    /// Em 100%, com o balanço puxado para um lado.
    Unbalanced,
    Full,
}

impl VolumeLevel {
    /// `decibels` é `None` se eles não se leem, o que não muda nada: o volume ainda se lê. `balance` é `None`
    /// no device que não tem balanço, e NaN se a leitura falhou. As duas só são chamadas quando decidem: no
    /// arrasto do slider, cada leitura do device conta.
    pub fn at(
        scalar: f32,
        muted: bool,
        decibels: impl FnOnce() -> Option<f32>,
        balance: impl FnOnce() -> Option<f32>,
    ) -> Self {
        const CENTER: f32 = 0.5;
        if muted {
            return VolumeLevel::Muted;
        }
        if !is_full(scalar) {
            return VolumeLevel::BelowFull;
        }
        if decibels().is_some_and(|decibels| decibels.abs() > 0.0) {
            return VolumeLevel::FullWithGain;
        }
        let Some(balance) = balance() else {
            return VolumeLevel::Full;
        };
        if balance.is_nan() {
            VolumeLevel::Unreadable
        } else if (balance - CENTER).abs() <= f32::EPSILON {
            VolumeLevel::Full
        } else {
            VolumeLevel::Unbalanced
        }
    }
}

/// 100% é exatamente 100%: em 99,8% o ganho do fone já não é 1 (ADR 0008).
pub fn is_full(scalar: f32) -> bool {
    scalar >= 1.0
}

/// O caminho da faixa que está no device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundPath {
    pub lossy: bool,
    pub tuned: bool,
    pub mode: OutputMode,
    pub output: Output,
    /// Os do formato em uso no device, que pode ter mais que a faixa.
    pub channels: u32,
    pub volume: VolumeLevel,
}

/// O que só se sabe com a faixa tocando.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Playing {
    /// O arquivo parou de dar música antes do fim.
    pub ended_early: bool,
    pub underruns: u64,
    /// O device continua como a partida o conferiu.
    pub confirmed: bool,
}

/// O que o player pode dizer do som. Só `judge` decide qual é.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Verdict {
    BitPerfect,
    Altered {
        cause: Alteration,
    },
    /// Nada prova que altere, e nada prova que não.
    Unknown {
        doubt: Doubt,
    },
}

/// Por que não é bit-perfect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Alteration {
    LossyTrack,
    Tuned,
    SharedMode,
    Speakers,
    Bluetooth,
    AirPlay,
    EndedEarly,
    Underrun,
    HeadphonesMuted,
    HeadphonesVolume,
}

/// Por que não dá para afirmar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Doubt {
    DeviceUnconfirmed,
    UnrecognizedOutput,
    MoreThanTwoChannels,
    UnreadableVolume,
    ExternalMuted,
    ExternalVolume,
    GainAtFullVolume,
    Balance,
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Verdict::BitPerfect => write!(f, "bit-perfect"),
            Verdict::Altered { cause } => write!(f, "não é bit-perfect: {cause}"),
            Verdict::Unknown { doubt } => {
                write!(f, "não dá para afirmar que é bit-perfect: {doubt}")
            }
        }
    }
}

impl std::fmt::Display for Alteration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Alteration::LossyTrack => "a compressão do arquivo já perdeu parte da música",
            Alteration::Tuned => "a afinação altera as amostras",
            Alteration::SharedMode => {
                "no modo compartilhado, o macOS mistura o som dos outros apps"
            }
            Alteration::Speakers => "o macOS processa o som das caixas do Mac",
            Alteration::Bluetooth => "o Bluetooth comprime o som",
            Alteration::AirPlay => "o AirPlay converte o som",
            Alteration::EndedEarly => "a faixa acabou antes da hora, e faltou música",
            Alteration::Underrun => "a música atrasou, e saiu silêncio no lugar",
            Alteration::HeadphonesMuted => "o fone está no mudo",
            Alteration::HeadphonesVolume => {
                "abaixo de 100%, o macOS aplica o volume do fone nas amostras"
            }
        })
    }
}

impl std::fmt::Display for Doubt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Doubt::DeviceUnconfirmed => "algo mudou no device, e o player ainda não o conferiu",
            Doubt::UnrecognizedOutput => "o player não conhece este tipo de saída",
            Doubt::MoreThanTwoChannels => "o device está num formato de mais de 2 canais",
            Doubt::UnreadableVolume => "o player não consegue acompanhar o volume deste device",
            Doubt::ExternalMuted => "o device está no mudo, e o player não sabe onde ele o aplica",
            Doubt::ExternalVolume => {
                "o volume está abaixo de 100%, e o player não sabe onde o device o aplica"
            }
            Doubt::GainAtFullVolume => {
                "em 100%, o volume deste device não é 0 dB, e o player não sabe onde ele o aplica"
            }
            Doubt::Balance => {
                "o balanço está fora do centro, e o player não sabe onde o macOS o aplica"
            }
        })
    }
}

/// O que se sabe vence a dúvida. Entre dois motivos vale o primeiro no caminho do som: o arquivo, a afinação,
/// o modo, a saída e o que faltou tocando. O volume é sempre o último, para o ouvinte só o levar a 100%, que
/// no fone é alto, se for só isso que falta.
pub fn judge(path: &SoundPath, playing: Playing) -> Verdict {
    if let Some(cause) = alteration(path, playing) {
        return Verdict::Altered { cause };
    }
    if let Some(doubt) = doubt(path, playing) {
        return Verdict::Unknown { doubt };
    }
    Verdict::BitPerfect
}

fn alteration(path: &SoundPath, playing: Playing) -> Option<Alteration> {
    let SoundPath {
        lossy,
        tuned,
        mode,
        output,
        channels: _,
        volume,
    } = *path;
    let Playing {
        ended_early,
        underruns,
        confirmed: _,
    } = playing;
    if lossy {
        return Some(Alteration::LossyTrack);
    }
    if tuned {
        return Some(Alteration::Tuned);
    }
    if mode == OutputMode::Shared {
        return Some(Alteration::SharedMode);
    }
    match output {
        Output::Speakers => return Some(Alteration::Speakers),
        Output::Bluetooth => return Some(Alteration::Bluetooth),
        Output::AirPlay => return Some(Alteration::AirPlay),
        Output::Headphones | Output::External | Output::Unrecognized => {}
    }
    if ended_early {
        return Some(Alteration::EndedEarly);
    }
    if underruns > 0 {
        return Some(Alteration::Underrun);
    }
    if output != Output::Headphones {
        return None;
    }
    match volume {
        VolumeLevel::Muted => Some(Alteration::HeadphonesMuted),
        VolumeLevel::BelowFull => Some(Alteration::HeadphonesVolume),
        VolumeLevel::NoControl
        | VolumeLevel::Unreadable
        | VolumeLevel::FullWithGain
        | VolumeLevel::Unbalanced
        | VolumeLevel::Full => None,
    }
}

fn doubt(path: &SoundPath, playing: Playing) -> Option<Doubt> {
    let SoundPath {
        lossy: _,
        tuned: _,
        mode: _,
        output,
        channels,
        volume,
    } = *path;
    let Playing {
        ended_early: _,
        underruns: _,
        confirmed,
    } = playing;
    if !confirmed {
        return Some(Doubt::DeviceUnconfirmed);
    }
    if output == Output::Unrecognized {
        return Some(Doubt::UnrecognizedOutput);
    }
    if channels > 2 {
        return Some(Doubt::MoreThanTwoChannels);
    }
    match volume {
        VolumeLevel::Full => None,
        VolumeLevel::Muted => Some(Doubt::ExternalMuted),
        VolumeLevel::BelowFull => Some(Doubt::ExternalVolume),
        VolumeLevel::FullWithGain => Some(Doubt::GainAtFullVolume),
        VolumeLevel::Unbalanced => Some(Doubt::Balance),
        VolumeLevel::Unreadable => Some(Doubt::UnreadableVolume),
        // Todo fone do Mac tem volume: um que diga não ter é um que o player não entende.
        VolumeLevel::NoControl => (output == Output::Headphones).then_some(Doubt::UnreadableVolume),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADPHONES: SoundPath = SoundPath {
        lossy: false,
        tuned: false,
        mode: OutputMode::Exclusive,
        output: Output::Headphones,
        channels: 2,
        volume: VolumeLevel::Full,
    };

    const DAC: SoundPath = SoundPath {
        output: Output::External,
        ..HEADPHONES
    };

    const HEALTHY: Playing = Playing {
        ended_early: false,
        underruns: 0,
        confirmed: true,
    };

    fn altered(cause: Alteration) -> Verdict {
        Verdict::Altered { cause }
    }

    fn unknown(doubt: Doubt) -> Verdict {
        Verdict::Unknown { doubt }
    }

    #[test]
    fn o_fone_em_100_por_cento_e_o_dac_sem_nada_no_caminho_sao_bit_perfect() {
        assert_eq!(judge(&HEADPHONES, HEALTHY), Verdict::BitPerfect);
        for volume in [VolumeLevel::Full, VolumeLevel::NoControl] {
            for channels in [1, 2] {
                let path = SoundPath {
                    channels,
                    volume,
                    ..DAC
                };
                assert_eq!(judge(&path, HEALTHY), Verdict::BitPerfect, "{path:?}");
            }
        }
    }

    #[test]
    fn cada_alteracao_sozinha_ja_nega_o_bit_perfect() {
        for (path, cause) in [
            (
                SoundPath {
                    lossy: true,
                    ..HEADPHONES
                },
                Alteration::LossyTrack,
            ),
            (
                SoundPath {
                    tuned: true,
                    ..HEADPHONES
                },
                Alteration::Tuned,
            ),
            (
                SoundPath {
                    mode: OutputMode::Shared,
                    ..HEADPHONES
                },
                Alteration::SharedMode,
            ),
            (
                SoundPath {
                    output: Output::Speakers,
                    ..HEADPHONES
                },
                Alteration::Speakers,
            ),
            (
                SoundPath {
                    output: Output::Bluetooth,
                    ..HEADPHONES
                },
                Alteration::Bluetooth,
            ),
            (
                SoundPath {
                    output: Output::AirPlay,
                    ..HEADPHONES
                },
                Alteration::AirPlay,
            ),
            (
                SoundPath {
                    volume: VolumeLevel::BelowFull,
                    ..HEADPHONES
                },
                Alteration::HeadphonesVolume,
            ),
        ] {
            assert_eq!(judge(&path, HEALTHY), altered(cause), "{path:?}");
        }
    }

    /// Com o mudo ligado, o slider pode estar em 100%: dizer "abaixo de 100%" confundiria o ouvinte.
    #[test]
    fn o_mudo_tem_o_seu_motivo() {
        for scalar in [1.0, 0.3] {
            let volume = VolumeLevel::at(scalar, true, || None, || None);
            for (path, verdict) in [
                (HEADPHONES, altered(Alteration::HeadphonesMuted)),
                (DAC, unknown(Doubt::ExternalMuted)),
            ] {
                let verdict_now = judge(&SoundPath { volume, ..path }, HEALTHY);
                assert_eq!(verdict_now, verdict);
                let text = verdict_now.to_string();
                assert!(text.contains("mudo") && !text.contains("100%"), "{text}");
            }
        }
    }

    #[test]
    fn a_musica_que_faltou_tocando_ja_nega_o_bit_perfect() {
        for path in [HEADPHONES, DAC] {
            let starved = Playing {
                underruns: 1,
                ..HEALTHY
            };
            assert_eq!(judge(&path, starved), altered(Alteration::Underrun));
            let short = Playing {
                ended_early: true,
                ..HEALTHY
            };
            assert_eq!(judge(&path, short), altered(Alteration::EndedEarly));
        }
    }

    #[test]
    fn cada_duvida_sozinha_ja_impede_de_afirmar() {
        for (path, doubt) in [
            (
                SoundPath {
                    output: Output::Unrecognized,
                    ..DAC
                },
                Doubt::UnrecognizedOutput,
            ),
            (SoundPath { channels: 6, ..DAC }, Doubt::MoreThanTwoChannels),
            (SoundPath { channels: 3, ..DAC }, Doubt::MoreThanTwoChannels),
            (
                SoundPath {
                    volume: VolumeLevel::BelowFull,
                    ..DAC
                },
                Doubt::ExternalVolume,
            ),
        ] {
            assert_eq!(judge(&path, HEALTHY), unknown(doubt), "{path:?}");
        }
        for path in [HEADPHONES, DAC] {
            for (volume, doubt) in [
                (VolumeLevel::Unreadable, Doubt::UnreadableVolume),
                (VolumeLevel::FullWithGain, Doubt::GainAtFullVolume),
                (VolumeLevel::Unbalanced, Doubt::Balance),
            ] {
                let path = SoundPath { volume, ..path };
                assert_eq!(judge(&path, HEALTHY), unknown(doubt), "{path:?}");
            }
            let changing = Playing {
                confirmed: false,
                ..HEALTHY
            };
            assert_eq!(judge(&path, changing), unknown(Doubt::DeviceUnconfirmed));
        }
    }

    #[test]
    fn o_fone_que_se_diz_sem_volume_nao_e_bit_perfect() {
        let path = SoundPath {
            volume: VolumeLevel::NoControl,
            ..HEADPHONES
        };
        assert_eq!(judge(&path, HEALTHY), unknown(Doubt::UnreadableVolume));
    }

    /// Cada passo conserta só o primeiro problema, e o motivo passa a ser o seguinte da ordem.
    #[test]
    fn com_varios_motivos_vale_o_primeiro_do_caminho_do_som() {
        let short = Playing {
            ended_early: true,
            underruns: 3,
            confirmed: false,
        };
        let starved = Playing {
            ended_early: false,
            ..short
        };
        let mut path = SoundPath {
            lossy: true,
            tuned: true,
            mode: OutputMode::Shared,
            output: Output::Speakers,
            channels: 8,
            volume: VolumeLevel::BelowFull,
        };
        assert_eq!(judge(&path, starved), altered(Alteration::LossyTrack));
        path.lossy = false;
        assert_eq!(judge(&path, starved), altered(Alteration::Tuned));
        path.tuned = false;
        assert_eq!(judge(&path, starved), altered(Alteration::SharedMode));
        path.mode = OutputMode::Exclusive;
        assert_eq!(judge(&path, starved), altered(Alteration::Speakers));
        path.output = Output::Headphones;
        assert_eq!(judge(&path, short), altered(Alteration::EndedEarly));
        assert_eq!(judge(&path, starved), altered(Alteration::Underrun));
        let changing = Playing {
            underruns: 0,
            ..starved
        };
        assert_eq!(
            judge(&path, changing),
            altered(Alteration::HeadphonesVolume),
            "a certeza vem antes da dúvida"
        );
        path.output = Output::Unrecognized;
        assert_eq!(judge(&path, changing), unknown(Doubt::DeviceUnconfirmed));
        assert_eq!(judge(&path, HEALTHY), unknown(Doubt::UnrecognizedOutput));
        path.output = Output::External;
        assert_eq!(judge(&path, HEALTHY), unknown(Doubt::MoreThanTwoChannels));
        path.channels = 2;
        assert_eq!(judge(&path, HEALTHY), unknown(Doubt::ExternalVolume));
        path.volume = VolumeLevel::Full;
        assert_eq!(judge(&path, HEALTHY), Verdict::BitPerfect);
    }

    #[test]
    fn so_100_por_cento_sem_mudo_e_no_centro_e_volume_cheio() {
        let zero = || Some(0.0);
        for balance in [None, Some(0.5)] {
            assert_eq!(
                VolumeLevel::at(1.0, false, zero, || balance),
                VolumeLevel::Full
            );
        }
        for balance in [0.0, 0.49, 1.0] {
            assert_eq!(
                VolumeLevel::at(1.0, false, zero, || Some(balance)),
                VolumeLevel::Unbalanced,
                "{balance}"
            );
        }
        assert_eq!(
            VolumeLevel::at(1.0, false, zero, || Some(f32::NAN)),
            VolumeLevel::Unreadable,
            "o balanço que não se lê não está fora do centro"
        );
        for (scalar, muted, expected) in [
            (1.0, true, VolumeLevel::Muted),
            (0.999, false, VolumeLevel::BelowFull),
            (0.0, false, VolumeLevel::BelowFull),
            (f32::NAN, false, VolumeLevel::BelowFull),
        ] {
            assert_eq!(
                VolumeLevel::at(
                    scalar,
                    muted,
                    || unreachable!("os decibéis não decidem aqui"),
                    || unreachable!("o balanço não decide aqui")
                ),
                expected,
                "{scalar} {muted}"
            );
        }
    }

    /// Um volume que não chega a 0 dB em 100% altera tanto quanto um que passa.
    #[test]
    fn em_100_por_cento_so_0_db_e_volume_cheio() {
        let centered = || Some(0.5);
        for decibels in [Some(0.0), Some(-0.0), Some(f32::NAN), None] {
            assert_eq!(
                VolumeLevel::at(1.0, false, || decibels, centered),
                VolumeLevel::Full,
                "{decibels:?}"
            );
        }
        for decibels in [6.0, 0.004, -0.004, -3.0] {
            assert_eq!(
                VolumeLevel::at(1.0, false, || Some(decibels), centered),
                VolumeLevel::FullWithGain,
                "{decibels}"
            );
        }
    }

    /// Uma frase solta não é conferida por ninguém: a CLI já afirmou bit-perfect antes de tomar o device, e
    /// no fone com o volume baixo. Comentário e teste podem usar a palavra.
    #[test]
    fn nenhum_outro_modulo_escreve_a_palavra_para_o_ouvinte() {
        fn check(folder: &std::path::Path) {
            for entry in std::fs::read_dir(folder).expect("a pasta do código") {
                let path = entry.expect("a entrada").path();
                if path.is_dir() {
                    check(&path);
                    continue;
                }
                if path.ends_with("src/bit_perfect.rs") {
                    continue;
                }
                let source = std::fs::read_to_string(&path).expect("o arquivo do código");
                let production = source.split("#[cfg(test)]\nmod tests").next();
                for line in production.unwrap_or_default().lines() {
                    let code = !line.trim_start().starts_with("//");
                    let says = line.to_lowercase().contains("bit-perfect");
                    assert!(!(code && says), "{}: {line}", path.display());
                }
            }
        }
        // Em todos os crates, e não só neste: quem fala com o ouvinte são os outros.
        let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut folders = vec![core.join("src")];
        for entry in std::fs::read_dir(core.join("crates")).expect("a pasta dos crates") {
            folders.push(entry.expect("o crate").path().join("src"));
        }
        folders.retain(|folder| folder.is_dir());
        assert!(!folders.is_empty(), "nenhum código para conferir");
        for folder in &folders {
            check(folder);
        }
    }

    /// Quem lê a tela ou o terminal não pode confundir as três respostas.
    #[test]
    fn so_o_texto_do_bit_perfect_o_afirma() {
        assert_eq!(Verdict::BitPerfect.to_string(), "bit-perfect");
        assert_eq!(
            altered(Alteration::HeadphonesVolume).to_string(),
            "não é bit-perfect: abaixo de 100%, o macOS aplica o volume do fone nas amostras"
        );
        assert_eq!(
            unknown(Doubt::ExternalVolume).to_string(),
            "não dá para afirmar que é bit-perfect: o volume está abaixo de 100%, e o player não sabe \
             onde o device o aplica"
        );
    }
}
