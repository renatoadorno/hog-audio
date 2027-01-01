//! A negociação e a conferência do device, contra a conta feita nas próprias amostras.

use audio_domain::format::{
    Assumed, Decision, DeviceCaps, FileFormat, FormatFamily, PcmFormat, PhysicalFormatDesc,
    Resolution, Route, SampleRateRange, SampleType, check_assumed, negotiate, negotiate_shared,
    same_rate, validate_interleaved_format,
};
use proptest::prelude::*;
use proptest::sample::select;

const RATES: [f64; 4] = [44_100.0, 48_000.0, 96_000.0, 192_000.0];

/// Uma amostra guardada num formato: o tipo e os bits.
type Stored = (SampleType, u32);

/// O que um device publica. Float de 64 bits só existe em arquivo.
fn sample_types() -> impl Strategy<Value = Stored> {
    let integers = select(vec![8, 16, 20, 24, 32]).prop_map(|bits| (SampleType::Integer, bits));
    prop_oneof![4 => integers, 1 => Just((SampleType::Float, 32))]
}

fn files() -> impl Strategy<Value = FileFormat> {
    let lossless = prop_oneof![9 => sample_types(), 1 => Just((SampleType::Float, 64))]
        .prop_map(|(sample_type, bits)| Resolution::Lossless { sample_type, bits });
    let lossy = proptest::option::of(32..320u32)
        .prop_map(|bitrate_kbps| Resolution::Lossy { bitrate_kbps });
    let resolutions = prop_oneof![4 => lossless, 1 => lossy];
    (select(&RATES), resolutions, 1..=6u32).prop_map(|(sample_rate, resolution, channels)| {
        FileFormat {
            sample_rate,
            resolution,
            channels,
        }
    })
}

/// Um rate só ou, como nas interfaces profissionais, uma faixa contínua.
fn rate_ranges() -> impl Strategy<Value = SampleRateRange> {
    (select(&RATES), select(&RATES), any::<bool>()).prop_map(|(a, b, continuous)| SampleRateRange {
        minimum: if continuous { a.min(b) } else { a },
        maximum: if continuous { a.max(b) } else { a },
    })
}

fn physical_formats() -> impl Strategy<Value = PhysicalFormatDesc> {
    (rate_ranges(), sample_types(), 1..=8u32, any::<bool>()).prop_map(
        |(range, (sample_type, bits_per_channel), channels, mixable)| PhysicalFormatDesc {
            index: 0,
            sample_rate: range.minimum,
            sample_type,
            bits_per_channel,
            channels,
            mixable,
            sample_rate_minimum: range.minimum,
            sample_rate_maximum: range.maximum,
        },
    )
}

/// Uma faixa e um device. O sorteio puro quase nunca combina os dois: na maior parte das vezes, o device ganha um
/// formato no rate da faixa, com canais que chegam para ela.
///
/// Os índices não seguem a posição: quem os confundisse aplicaria outro formato.
fn files_and_devices() -> impl Strategy<Value = (FileFormat, DeviceCaps)> {
    let rates = proptest::collection::vec(rate_ranges(), 0..4);
    let formats = proptest::collection::vec(physical_formats(), 0..8);
    let near = proptest::option::weighted(0.8, (physical_formats(), 0..3u32));
    (files(), rates, formats, near).prop_map(|(file, mut rates, mut physical_formats, near)| {
        if let Some((format, spare_channels)) = near {
            rates.push(SampleRateRange {
                minimum: file.sample_rate,
                maximum: file.sample_rate,
            });
            physical_formats.push(PhysicalFormatDesc {
                sample_rate: file.sample_rate,
                sample_rate_minimum: file.sample_rate,
                sample_rate_maximum: file.sample_rate,
                channels: file.channels + spare_channels,
                ..format
            });
        }
        for (position, format) in physical_formats.iter_mut().rev().enumerate() {
            format.index = 100 + i32::try_from(position).expect("são poucos formatos");
        }
        let caps = DeviceCaps {
            rates,
            physical_formats,
        };
        (file, caps)
    })
}

fn routes() -> impl Strategy<Value = Route> {
    select(vec![Route::Direct, Route::ThroughFloat32])
}

/// O que o callback recebe quando o device está neste formato físico.
fn callback_of(format: &PhysicalFormatDesc) -> Stored {
    if format.mixable {
        (SampleType::Float, 32)
    } else {
        (format.sample_type, format.bits_per_channel)
    }
}

/// A amostra inteira de `bits` bits depois de guardada em `stored` e lida de volta.
fn stored_and_read(sample: i64, bits: u32, stored: Stored) -> i64 {
    match stored {
        (SampleType::Integer, room) => {
            let lost = bits.saturating_sub(room);
            sample >> lost << lost
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            reason = "é a conta que o teste quer ver: o que sobra da amostra depois do float"
        )]
        (SampleType::Float, room) => {
            let full_scale = (1i64 << (bits - 1)) as f64;
            let value = sample as f64 / full_scale;
            let value = if room == 32 {
                f64::from(value as f32)
            } else {
                value
            };
            (value * full_scale) as i64
        }
    }
}

/// Se a faixa atravessa `stored` sem mudar um bit. A amostra com todos os bits ligados é a que mais pede.
fn keeps(file: &FileFormat, stored: Stored) -> bool {
    match file.resolution {
        Resolution::Lossless {
            sample_type: SampleType::Integer,
            bits,
        } => {
            let largest = (1i64 << (bits - 1)) - 1;
            for sample in [largest, -largest, -largest - 1, 1, -1] {
                if stored_and_read(sample, bits, stored) != sample {
                    return false;
                }
            }
            true
        }
        // Num inteiro, o float seria arredondado, e os picos acima de 0 dB, cortados (ADR 0004).
        Resolution::Lossy { bitrate_kbps: _ }
        | Resolution::Lossless {
            sample_type: SampleType::Float,
            bits: 32,
        } => stored == (SampleType::Float, 32),
        Resolution::Lossless {
            sample_type: SampleType::Float,
            bits: _,
        } => false,
    }
}

fn covers(minimum: f64, maximum: f64, rate: f64) -> bool {
    (minimum..=maximum).contains(&rate)
}

/// A faixa como chega ao callback: pelo mixer ou pelo filtro, só com o que o float32 guarda.
fn delivered(file: &FileFormat, route: Route) -> FileFormat {
    match route {
        Route::Direct => *file,
        Route::ThroughFloat32 => file.through_float32(),
    }
}

fn serves(file: &FileFormat, route: Route, format: &PhysicalFormatDesc) -> bool {
    let callback = callback_of(format);
    covers(
        format.sample_rate_minimum,
        format.sample_rate_maximum,
        file.sample_rate,
    ) && format.channels >= file.channels
        && keeps(file, (format.sample_type, format.bits_per_channel))
        && callback.1.is_multiple_of(8)
        && keeps(&delivered(file, route), callback)
}

/// A preferência: menos canais mudos, inteiro antes de float e o menor número de bits.
fn preference(file: &FileFormat, format: &PhysicalFormatDesc) -> (u32, bool, u32) {
    (
        format.channels.saturating_sub(file.channels.max(2)),
        format.sample_type == SampleType::Float,
        format.bits_per_channel,
    )
}

fn offers_rate(caps: &DeviceCaps, rate: f64) -> bool {
    let mut offers = false;
    for range in &caps.rates {
        offers |= covers(range.minimum, range.maximum, rate);
    }
    offers
}

fn family_of(format: &PhysicalFormatDesc) -> FormatFamily {
    FormatFamily {
        sample_type: format.sample_type,
        bits_per_channel: format.bits_per_channel,
        channels: format.channels,
    }
}

/// O que um device pode ter assumido no lugar do que se pediu para `file`. Cada parte costuma estar certa, para o
/// erro de uma não esconder o das outras.
fn assumed_for(file: FileFormat) -> impl Strategy<Value = Assumed> {
    let rates = move || prop_oneof![9 => Just(file.sample_rate), 1 => select(&RATES)];
    let formats = move || {
        let channels = prop_oneof![9 => file.channels..=8, 1 => 1..=8u32];
        let format = (rates(), sample_types(), channels).prop_map(
            |(sample_rate, (sample_type, bits_per_channel), channels)| PcmFormat {
                sample_rate,
                family: FormatFamily {
                    sample_type,
                    bits_per_channel,
                    channels,
                },
            },
        );
        proptest::option::weighted(0.9, format)
    };
    (rates(), formats(), formats()).prop_map(|(nominal_rate, physical, callback)| Assumed {
        nominal_rate,
        physical,
        callback,
    })
}

fn chosen<'a>(decision: &Decision, caps: &'a DeviceCaps) -> &'a PhysicalFormatDesc {
    let index = decision.physical_format_index;
    let format = caps.physical_formats.iter().find(|f| f.index == index);
    format.expect("o índice escolhido é de um formato do device")
}

proptest! {
    #[test]
    fn a_faixa_toca_se_e_so_se_algum_formato_a_guarda_inteira(
        (file, caps) in files_and_devices(), route in routes(),
    ) {
        let decision = negotiate(&file, route, &caps);

        let rate_offered = offers_rate(&caps, file.sample_rate);
        let best = caps
            .physical_formats
            .iter()
            .filter(|format| serves(&file, route, format))
            .map(|format| preference(&file, format))
            .min();
        prop_assert_eq!(decision.play, rate_offered && best.is_some(), "{}", decision.reason);
        prop_assert!(!decision.reason.is_empty());
        if decision.play {
            let format = chosen(&decision, &caps);
            prop_assert!(serves(&file, route, format));
            prop_assert_eq!(Some(preference(&file, format)), best);
            prop_assert!(same_rate(decision.sample_rate, file.sample_rate));
            prop_assert_eq!(
                decision.duplicate_mono_to_stereo,
                file.channels == 1 && format.channels == 2
            );
        }
    }

    /// Com um device que obedece, a partida nunca recusa o que a negociação aceitou.
    #[test]
    fn o_que_a_negociacao_aceita_passa_nas_conferencias_da_partida(
        (file, caps) in files_and_devices(), route in routes(),
    ) {
        let decision = negotiate(&file, route, &caps);
        if !decision.play {
            return Ok(());
        }
        let format = chosen(&decision, &caps);
        let (sample_type, bits) = callback_of(format);
        let in_use = |sample_type, bits_per_channel| Some(PcmFormat {
            sample_rate: decision.sample_rate,
            family: FormatFamily { sample_type, bits_per_channel, channels: format.channels },
        });

        let assumed = Assumed {
            nominal_rate: decision.sample_rate,
            physical: in_use(format.sample_type, format.bits_per_channel),
            callback: in_use(sample_type, bits),
        };
        prop_assert_eq!(check_assumed(&delivered(&file, route), &assumed), Ok(()));
        let frame = format.channels * bits / 8;
        prop_assert!(validate_interleaved_format(bits, frame, format.channels).ok);
    }

    /// O device que não obedece: a partida só segue se nada da faixa se perde no que ele assumiu.
    #[test]
    fn a_conferencia_so_aceita_o_que_guarda_a_faixa(
        (file, assumed) in files().prop_flat_map(|file| (Just(file), assumed_for(file))),
    ) {
        let Assumed { nominal_rate, physical, callback } = assumed;
        let holds = |format: Option<PcmFormat>| format.is_some_and(|format| {
            let FormatFamily { sample_type, bits_per_channel, channels } = format.family;
            same_rate(format.sample_rate, file.sample_rate)
                && channels >= file.channels
                && keeps(&file, (sample_type, bits_per_channel))
        });

        let on_rate = same_rate(nominal_rate, file.sample_rate);
        let whole = on_rate && holds(physical) && holds(callback);
        prop_assert_eq!(check_assumed(&file, &assumed).is_ok(), whole);
    }

    /// O compartilhado não troca o formato físico: quem está usando o device continua como estava.
    #[test]
    fn o_compartilhado_so_escolhe_na_familia_em_uso(
        (file, caps) in files_and_devices(), route in routes(),
        in_use in any::<prop::sample::Index>(),
    ) {
        prop_assume!(!caps.physical_formats.is_empty());
        let family = family_of(in_use.get(&caps.physical_formats));

        let decision = negotiate_shared(&file, route, &caps, family);

        let fits = |format: &PhysicalFormatDesc| {
            family_of(format) == family && serves(&file, Route::ThroughFloat32, format)
        };
        let some_fits = caps.physical_formats.iter().any(fits);
        let rate_offered = offers_rate(&caps, file.sample_rate);
        prop_assert_eq!(decision.play, rate_offered && some_fits, "{}", decision.reason);
        prop_assert!(!decision.play || fits(chosen(&decision, &caps)));
        prop_assert!(!decision.reason.is_empty());
        // O conselho de trocar de modo só aparece se lá a faixa toca.
        if decision.reason.contains("no modo exclusivo ela toca") {
            prop_assert!(!decision.play && negotiate(&file, route, &caps).play);
        }
    }
}
