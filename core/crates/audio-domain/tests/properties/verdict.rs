//! O veredito: só diz bit-perfect quando tudo o que a ADR 0008 pede está lá, e o motivo que dá é verdadeiro.

use audio_domain::bit_perfect::{
    Alteration, Doubt, Output, Playing, SoundPath, Verdict, VolumeLevel, judge,
};
use audio_domain::output_mode::OutputMode;
use proptest::prelude::*;
use proptest::sample::select;

fn outputs() -> impl Strategy<Value = Output> {
    select(vec![
        Output::Headphones,
        Output::Speakers,
        Output::External,
        Output::Bluetooth,
        Output::AirPlay,
        Output::Unrecognized,
    ])
}

fn volumes() -> impl Strategy<Value = VolumeLevel> {
    select(vec![
        VolumeLevel::NoControl,
        VolumeLevel::Unreadable,
        VolumeLevel::Muted,
        VolumeLevel::BelowFull,
        VolumeLevel::FullWithGain,
        VolumeLevel::Unbalanced,
        VolumeLevel::Full,
    ])
}

/// Quase sempre sem defeito, para os vereditos do fim da lista também aparecerem.
fn seldom() -> impl Strategy<Value = bool> {
    prop::bool::weighted(0.1)
}

prop_compose! {
    fn paths()(
        lossy in seldom(), tuned in seldom(), shared in seldom(),
        output in outputs(), channels in 1..=4u32, volume in volumes(),
    ) -> SoundPath {
        let mode = if shared { OutputMode::Shared } else { OutputMode::Exclusive };
        SoundPath { lossy, tuned, mode, output, channels, volume }
    }
}

prop_compose! {
    fn moments()(
        ended_early in seldom(), underruns in prop_oneof![9 => Just(0), 1 => 1..4u64],
        unconfirmed in seldom(),
    ) -> Playing {
        Playing { ended_early, underruns, confirmed: !unconfirmed }
    }
}

/// Se o que o veredito diz é o que está acontecendo.
fn is_true(verdict: Verdict, path: &SoundPath, playing: Playing) -> bool {
    match verdict {
        Verdict::BitPerfect => {
            let reaches_the_dac_whole = match path.output {
                Output::Headphones => path.volume == VolumeLevel::Full,
                // Sem controle de volume, não há quem mexa na amostra antes do DAC.
                Output::External => {
                    path.volume == VolumeLevel::Full || path.volume == VolumeLevel::NoControl
                }
                Output::Speakers | Output::Bluetooth | Output::AirPlay | Output::Unrecognized => {
                    false
                }
            };
            let as_the_file = !path.lossy && !path.tuned && !playing.ended_early;
            let alone = path.mode == OutputMode::Exclusive && playing.confirmed;
            as_the_file
                && alone
                && playing.underruns == 0
                && path.channels <= 2
                && reaches_the_dac_whole
        }
        Verdict::Altered { cause } => match cause {
            Alteration::LossyTrack => path.lossy,
            Alteration::Tuned => path.tuned,
            Alteration::SharedMode => path.mode == OutputMode::Shared,
            Alteration::Speakers => path.output == Output::Speakers,
            Alteration::Bluetooth => path.output == Output::Bluetooth,
            Alteration::AirPlay => path.output == Output::AirPlay,
            Alteration::EndedEarly => playing.ended_early,
            Alteration::Underrun => playing.underruns > 0,
            Alteration::HeadphonesMuted => {
                path.output == Output::Headphones && path.volume == VolumeLevel::Muted
            }
            Alteration::HeadphonesVolume => {
                path.output == Output::Headphones && path.volume == VolumeLevel::BelowFull
            }
        },
        Verdict::Unknown { doubt } => match doubt {
            Doubt::DeviceUnconfirmed => !playing.confirmed,
            Doubt::UnrecognizedOutput => path.output == Output::Unrecognized,
            Doubt::MoreThanTwoChannels => path.channels > 2,
            Doubt::UnreadableVolume => {
                path.volume == VolumeLevel::Unreadable || path.volume == VolumeLevel::NoControl
            }
            Doubt::ExternalMuted => path.volume == VolumeLevel::Muted,
            Doubt::ExternalVolume => path.volume == VolumeLevel::BelowFull,
            Doubt::GainAtFullVolume => path.volume == VolumeLevel::FullWithGain,
            Doubt::Balance => path.volume == VolumeLevel::Unbalanced,
        },
    }
}

proptest! {
    // Com os 256 de sempre, um caso sem nenhum outro defeito aparece pouco, e um motivo esquecido às vezes passava.
    #![proptest_config(ProptestConfig::with_cases(4096))]

    #[test]
    fn o_veredito_diz_a_verdade(path in paths(), playing in moments()) {
        let verdict = judge(&path, playing);
        prop_assert!(is_true(verdict, &path, playing), "{verdict:?}");
    }

    /// O outro lado: se tudo está no lugar, ele não inventa um motivo.
    #[test]
    fn o_que_e_bit_perfect_e_dito(path in paths(), playing in moments()) {
        if is_true(Verdict::BitPerfect, &path, playing) {
            prop_assert_eq!(judge(&path, playing), Verdict::BitPerfect);
        }
    }

    /// O volume é o último motivo: quem o leva a 100%, que no fone é alto, não descobre depois outra alteração.
    #[test]
    fn levar_o_volume_a_100_nunca_revela_outra_alteracao(
        path in paths(), playing in moments(),
        volume in select(vec![VolumeLevel::Muted, VolumeLevel::BelowFull]),
    ) {
        let path = SoundPath { output: Output::Headphones, volume, ..path };
        let blames_volume = match judge(&path, playing) {
            Verdict::Altered { cause } => {
                cause == Alteration::HeadphonesVolume || cause == Alteration::HeadphonesMuted
            }
            Verdict::BitPerfect | Verdict::Unknown { doubt: _ } => false,
        };
        if !blames_volume {
            return Ok(());
        }
        let louder = SoundPath { volume: VolumeLevel::Full, ..path };
        let altered = match judge(&louder, playing) {
            Verdict::Altered { cause: _ } => true,
            Verdict::BitPerfect | Verdict::Unknown { doubt: _ } => false,
        };
        prop_assert!(!altered);
    }

    #[test]
    fn so_o_bit_perfect_se_apresenta_como_tal(path in paths(), playing in moments()) {
        let verdict = judge(&path, playing);
        prop_assert_eq!(
            verdict.to_string().starts_with("bit-perfect"),
            verdict == Verdict::BitPerfect
        );
    }

    /// Só 100% exato é volume cheio, e a leitura que falhou nunca é.
    #[test]
    fn so_o_volume_cheio_sem_ganho_e_centrado_e_full(
        (scalar, at_the_top) in prop_oneof![
            Just((1.0, true)),
            Just((f32::NAN, false)),
            (0.0..1.0f32).prop_map(|scalar| (scalar, false)),
        ],
        muted in any::<bool>(),
        (decibels, no_gain) in prop_oneof![
            Just((None, true)),
            Just((Some(0.0), true)),
            (-90.0..-0.01f32).prop_map(|decibels| (Some(decibels), false)),
            (0.01..12.0f32).prop_map(|decibels| (Some(decibels), false)),
        ],
        balance in proptest::option::of(prop_oneof![Just(0.5f32), Just(f32::NAN), 0.0..1.0f32]),
    ) {
        let level = VolumeLevel::at(scalar, muted, || decibels, || balance);
        let centered = balance.is_none_or(|balance| (balance - 0.5).abs() < 1e-6);
        prop_assert_eq!(
            level == VolumeLevel::Full,
            at_the_top && !muted && no_gain && centered
        );
    }
}
