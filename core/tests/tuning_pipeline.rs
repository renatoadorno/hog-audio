//! A cadeia da afinação de ponta a ponta: curva, filtro, convolução em blocos e requantização
//! para o formato do device.
//!
//! Mede a resposta do jeito que se mede um equalizador de verdade — senoide entra, senoide
//! sai, compara-se a amplitude — em vez de reusar a FFT que desenhou o filtro. Um erro dentro
//! dela se esconderia atrás de si mesmo.

#![cfg(test)]
#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "os índices são pequenos, e a senoide sai em `f32` de propósito"
)]

use audio_domain::format::SampleType;
use audio_domain::tuning::curve::{Curve, parse};
use audio_domain::tuning::design::{DEFAULT_TAPS, design};
use audio_domain::tuning::process::Processor;
use audio_domain::tuning::quantize::{OutputFormat, Quantizer};

const SAMPLE_RATE: f64 = 48000.0;
const BLOCK: usize = 1024;
const AMPLITUDE: f32 = 0.5;

fn golden() -> Curve {
    let text =
        std::fs::read_to_string("../../../assets/curves/golden.curve").expect("curva versionada");
    parse(&text).expect("deveria parsear").normalized()
}

fn int24() -> OutputFormat {
    OutputFormat {
        sample_type: SampleType::Integer,
        bits_per_channel: 24,
        bytes_per_sample: 4,
    }
}

fn read_int24_in_32(bytes: &[u8]) -> f32 {
    let mut value = i32::from(bytes[0]) | (i32::from(bytes[1]) << 8) | (i32::from(bytes[2]) << 16);
    if value & 0x80_0000 != 0 {
        value -= 1 << 24;
    }
    value as f32 / 8_388_608.0
}

fn rms(samples: &[f32]) -> f64 {
    let sum: f64 = samples.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    (sum / samples.len() as f64).sqrt()
}

/// Passa uma senoide de `hz` pela cadeia inteira e devolve o ganho medido, em dB.
fn measured_gain(curve: &Curve, hz: f64) -> f64 {
    let fir = design(curve, SAMPLE_RATE, DEFAULT_TAPS).expect("desenho");
    let mut processor = Processor::new(&fir, 1, BLOCK).expect("processador");
    let mut quantizer = Quantizer::new(int24(), 42).expect("quantizador");

    // Longo o bastante para o filtro assentar antes da janela de medição: o começo carrega o
    // transiente da convolução, que não é a resposta em regime.
    let total = DEFAULT_TAPS * 4;
    let input: Vec<f32> = (0..total)
        .map(|n| {
            let phase = 2.0 * std::f64::consts::PI * hz * n as f64 / SAMPLE_RATE;
            AMPLITUDE * phase.sin() as f32
        })
        .collect();

    let mut output = Vec::with_capacity(total);
    let mut bytes = vec![0u8; BLOCK * 4];
    for block in input.chunks(BLOCK) {
        let mut samples = block.to_vec();
        processor.process(&mut samples).expect("deveria filtrar");
        let written = quantizer
            .write(&samples, &mut bytes)
            .expect("deveria escrever");
        for sample in bytes[..written].as_chunks::<4>().0 {
            output.push(read_int24_in_32(sample));
        }
    }

    let window = DEFAULT_TAPS * 2;
    let measured = rms(&output[total - window..]);
    let reference = rms(&input[total - window..]);
    20.0 * (measured / reference).log10()
}

/// O teste que fecha a afinação: o que sai no formato do DAC tem a resposta que a curva pede.
#[test]
fn a_cadeia_completa_realiza_a_curva_no_formato_do_device() {
    let curva = golden();

    for hz in [50.0, 120.0, 500.0, 1000.0, 2000.0, 3200.0, 8000.0, 15000.0] {
        let esperado = curva.gain_at(hz);
        let obtido = measured_gain(&curva, hz);

        assert!(
            (obtido - esperado).abs() < 0.5,
            "{hz} Hz: {obtido:.2} dB medido contra {esperado:.2} dB pedido"
        );
    }
}

/// O relevo entre as bandas é o que se ouve como timbre. Sobrevive à requantização inteira.
#[test]
fn o_relevo_sobrevive_a_cadeia_inteira() {
    let curva = golden();

    let grave = measured_gain(&curva, 50.0);
    let medio = measured_gain(&curva, 1000.0);
    let presenca = measured_gain(&curva, 3200.0);

    assert!(
        (grave - medio - 11.9).abs() < 0.5,
        "grave sobre o médio: {:.2} dB",
        grave - medio
    );
    assert!(
        (presenca - medio - 10.6).abs() < 0.5,
        "presença sobre o médio: {:.2} dB",
        presenca - medio
    );
}

/// Sem afinação nada disto acontece: é o contraste que dá sentido ao resto. Uma curva plana
/// atravessa a cadeia inteira e volta igual, dentro do erro de um LSB de 24 bits.
#[test]
fn curva_plana_atravessa_a_cadeia_sem_alterar_o_sinal() {
    let plana = Curve::from_points(vec![
        audio_domain::tuning::curve::CurvePoint { hz: 20.0, db: 0.0 },
        audio_domain::tuning::curve::CurvePoint {
            hz: 20000.0,
            db: 0.0,
        },
    ])
    .expect("curva plana");

    for hz in [100.0, 1000.0, 10000.0] {
        let ganho = measured_gain(&plana, hz);
        assert!(ganho.abs() < 0.01, "{hz} Hz: {ganho:.4} dB");
    }
}
