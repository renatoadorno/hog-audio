//! O que o device assumiu depois de responder `noErr`. No modo exclusivo, um device que obrigaria alguém a
//! converter a faixa é recusado antes de tocar, com o que ela pede e o que ele assumiu.

use std::sync::Arc;

use audio_domain::output_mode::OutputMode;
use audio_domain::transitions::PlayerState;
use audio_domain::tuning::curve::{Curve, CurvePoint};
use hog_audio::api::{AudioPlayer, PlayerError};

use crate::device::{CallbackFormat, Device, Fault, Format, Layout, Sample};
use crate::failures::play_fails_and_gives_back;
use crate::hal::{self, Write};
use crate::mac::{Rig, SimulatedMac, assert_whole};
use crate::track::{Spec, Track};

/// Acima do teto de 50%, para a partida ter de escrever o volume.
const LOUD: f32 = 0.9;

const ASKED_96_24: &str = "ela pede 96000 Hz, inteiro de 24 bits, 2 canais";

fn track_96_24() -> Track {
    Track::noise(Spec::stereo24(96_000, 2))
}

/// O 24 bits de 96 kHz obriga este DAC a sair do rate e do formato em que está.
fn dac() -> Device {
    Device::dac().with_volume(Some(LOUD))
}

fn mono(sample: Sample, rate: f64) -> Format {
    Format {
        mChannelsPerFrame: 1,
        mBytesPerFrame: sample.bytes(),
        mBytesPerPacket: sample.bytes(),
        ..sample.format(rate)
    }
}

/// O Play de `rig` é recusado sem ligar o device. A causa traz `asked`, o que a faixa pede, e `assumed`, o
/// que o device assumiu.
fn play_is_refused(rig: &Rig, asked: &str, assumed: &str) {
    let reason = format!(
        "o device não assumiu o que a faixa pede, e tocar assim a alteraria: {asked}, e {assumed}"
    );
    play_fails_and_gives_back(rig, &reason);
    assert!(
        !hal::writes().contains(&Write::Start),
        "o device foi ligado"
    );
}

fn refused(device: Device, track: &Track, asked: &str, assumed: &str) {
    let rig = Rig::with(device);
    rig.engine.load(track.path()).expect("deveria carregar");
    play_is_refused(&rig, asked, assumed);
}

#[test]
fn o_device_que_continua_em_menos_bits_e_recusado() {
    refused(
        dac().with_faults(&[Fault::PhysicalFormatIgnored]),
        &track_96_24(),
        ASKED_96_24,
        "o formato físico ficou em 96000 Hz, inteiro de 16 bits, 2 canais",
    );
}

/// O rate já foi conferido uma vez, logo depois de escrito; o formato vem depois e o derruba.
#[test]
fn o_rate_que_volta_atras_depois_do_formato_e_recusado() {
    refused(
        dac().with_faults(&[Fault::RateFallsBack]),
        &track_96_24(),
        ASKED_96_24,
        "o sample rate ficou em 44100 Hz",
    );
}

#[test]
fn o_device_que_corta_canais_e_recusado() {
    refused(
        dac().with_physical_surprise(mono(Sample::Int24, 96_000.0)),
        &track_96_24(),
        ASKED_96_24,
        "o formato físico ficou em 96000 Hz, inteiro de 24 bits, 1 canal",
    );
}

/// O contêiner de AC-3 sobre S/PDIF tem 16 bits e 2 canais, como um PCM comum.
#[test]
fn o_device_que_sai_do_pcm_linear_e_recusado() {
    let spec = Spec {
        bits: 16,
        ..Spec::stereo24(96_000, 2)
    };
    let encoded = Format {
        mFormatID: coreaudio_sys::kAudioFormat60958AC3,
        ..Sample::Int16.format(96_000.0)
    };
    refused(
        dac().with_physical_surprise(encoded),
        &Track::noise(spec),
        "ela pede 96000 Hz, inteiro de 16 bits, 2 canais",
        "o formato físico não ficou em PCM linear",
    );
}

/// O físico está certo, e mesmo assim o decodificador teria de converter para o que o callback recebe.
#[test]
fn o_callback_que_nao_guarda_a_faixa_e_recusado() {
    for (format, assumed) in [
        (
            Sample::Int16.format(96_000.0),
            "o formato do callback ficou em 96000 Hz, inteiro de 16 bits, 2 canais",
        ),
        (
            mono(Sample::Int24, 96_000.0),
            "o formato do callback ficou em 96000 Hz, inteiro de 24 bits, 1 canal",
        ),
        (
            Sample::Int24.format(48_000.0),
            "o formato do callback ficou em 48000 Hz, inteiro de 24 bits, 2 canais",
        ),
    ] {
        let device = dac().with_surprise_format(format);
        refused(device, &track_96_24(), ASKED_96_24, assumed);
    }
}

/// Sem a conferência, o decodificador arredondaria o float e cortaria os picos acima de 0 dB; com o
/// callback em float32, quem faria isso é o macOS.
#[test]
fn o_float32_num_device_que_continua_em_inteiro_e_recusado() {
    for callback_format in [CallbackFormat::SameAsPhysical, CallbackFormat::Float32] {
        let device = Device::new(
            "DAC simulado",
            &[44_100.0],
            &[Sample::Int24, Sample::Float32],
        )
        .with_callback_format(callback_format)
        .with_faults(&[Fault::PhysicalFormatIgnored]);
        refused(
            device,
            &Track::float_noise(Spec::float32(44_100, 2)),
            "ela pede 44100 Hz, float de 32 bits, 2 canais",
            "o formato físico ficou em 44100 Hz, inteiro de 24 bits, 2 canais",
        );
    }
}

pub(crate) fn track_44_32() -> Track {
    let spec = Spec {
        bits: 32,
        ..Spec::stereo24(44_100, 2)
    };
    let mut samples = vec![i32::MAX, i32::MIN];
    for number in 2..spec.frames.cast_signed() * 2 {
        samples.push(number.wrapping_mul(1_640_531_527));
    }
    Track::with_samples(spec, samples)
}

/// O float32 guarda 24 bits exatos. A negociação conta com os 32 do formato não misturável, e aqui o device
/// não os entrega ao callback.
#[test]
fn o_inteiro_de_32_bits_so_toca_se_o_callback_receber_os_32() {
    let track = track_44_32();
    let device = Device::new("DAC simulado", &[44_100.0], &[Sample::Int32])
        .with_callback_format(CallbackFormat::SameAsPhysical);
    refused(
        device
            .clone()
            .with_surprise_format(Sample::Float32.format(44_100.0)),
        &track,
        "ela pede 44100 Hz, inteiro de 32 bits, 2 canais",
        "o formato do callback ficou em 44100 Hz, float de 32 bits, 2 canais",
    );

    let rig = Rig::with(device);
    rig.play(&track);
    rig.listen_to_end();
    assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Int32));
}

pub(crate) fn flat_curve() -> Curve {
    let flat = [20.0, 20_000.0].map(|hz| CurvePoint { hz, db: 0.0 });
    Curve::from_points(flat.to_vec()).expect("a curva é válida")
}

#[test]
fn no_modo_afinado_a_conferencia_e_a_mesma() {
    let track = track_96_24();
    let rig = Rig::with(dac().with_faults(&[Fault::PhysicalFormatIgnored]));
    rig.engine.set_tuning(Some(flat_curve()));
    rig.engine.load(track.path()).expect("deveria carregar");

    play_is_refused(
        &rig,
        ASKED_96_24,
        "o formato físico ficou em 96000 Hz, inteiro de 16 bits, 2 canais",
    );
}

/// O filtro trabalha em float32: dos 32 bits do arquivo, 24 saem dele, e o callback em float32 guarda todos.
#[test]
fn a_afinacao_de_um_inteiro_de_32_bits_toca_num_callback_float32() {
    let track = track_44_32();
    let rig = Rig::with(Device::new("DAC simulado", &[44_100.0], &[Sample::Int32]));
    rig.engine.set_tuning(Some(flat_curve()));

    rig.play(&track);
    rig.listen_to_end();

    assert_eq!(rig.engine.state(), PlayerState::Finished);
}

/// A faixa pode tocar noutro device: marcada, a fila a pularia.
#[test]
fn a_faixa_recusada_pelo_que_o_device_assumiu_nao_fica_marcada() {
    let track = track_96_24();
    let _mac = SimulatedMac::with(dac().with_faults(&[Fault::PhysicalFormatIgnored]));
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);

    let error = player.play().expect_err("o device ficou em 16 bits");

    let PlayerError::Device { message } = error else {
        panic!("a recusa é do device: {error:?}");
    };
    assert!(message.contains("inteiro de 16 bits"), "{message}");
    assert_eq!(player.queue_items()[0].failure, None);
}

/// No compartilhado a conversão é aceita, e a tela não promete bit-perfect (ADR 0005).
#[test]
fn no_compartilhado_o_callback_com_menos_bits_continua_tocando() {
    let track = track_96_24();
    let device = Device::headphones().with_surprise_format(Sample::Int16.format(96_000.0));
    let rig = Rig::with(device);
    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("parado, a troca só escolhe");

    rig.play(&track);
    rig.listen_to_end();

    assert_eq!(rig.engine.state(), PlayerState::Finished);
}

/// O HAL pode devolver 96 kHz com ruído nas casas decimais. Com esse rate, o decodificador veria dois rates
/// diferentes e reamostraria a faixa inteira.
#[test]
fn o_ruido_no_rate_do_callback_nao_reamostra_a_faixa() {
    let track = track_96_24();
    for (device, sample) in [
        (Device::headphones(), Sample::Float32),
        (dac(), Sample::Int24),
    ] {
        for noise in [-0.1, 0.000_001, 0.1] {
            let format = sample.format(96_000.0 + noise);
            let rig = Rig::with(device.clone().with_surprise_format(format));

            rig.play(&track);
            rig.listen_to_end();

            assert_whole(&rig.mac.heard(), &track.in_stereo(sample));
        }
    }
}

/// O device passou do prazo da aquisição, mas chegou ao formato antes do som. O que vale é a última
/// leitura: com a da aquisição, o player veria uma mudança por fora e pararia a faixa.
#[test]
fn o_formato_que_assenta_depois_da_aquisicao_toca_a_faixa_inteira() {
    let track = track_96_24();
    let rig = Rig::with(dac().with_faults(&[Fault::PhysicalFormatSettlesOnVolume]));

    rig.play(&track);
    assert_eq!(hal::settings().physical.sample, Sample::Int24);
    rig.engine.poll_finished();
    assert!(
        !rig.engine.status().device_suspect(),
        "o player viu no próprio formato uma mudança por fora"
    );
    rig.listen_to_end();

    assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
}

/// Preparar o primeiro trecho leva tempo, e um device lento pode mudar no meio disso. Uma conferência feita
/// antes, logo depois do volume, deixaria a faixa sair como ruído.
#[test]
fn o_callback_que_muda_durante_o_pre_buffer_e_recusado() {
    let track = track_96_24();
    let _mac = SimulatedMac::with(dac());
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);
    let before = hal::settings();
    let during_the_start = Arc::clone(&player);
    hal::when_volume_is_checked(move || {
        // O tempo do pré-buffer só é anotado quando ele acaba. Se o player conferir antes, o device não muda, e
        // a partida que dá certo reprova o teste.
        if during_the_start.last_timings().prefill_ms > 0.0 {
            hal::change_callback_format(Sample::Int24.format(96_000.0));
        }
    });

    let error = player
        .play()
        .expect_err("o som preparado sairia como ruído");

    let PlayerError::Device { message } = error else {
        panic!("a recusa é do device: {error:?}");
    };
    assert!(
        message.contains("o device mudou o formato do callback durante a partida"),
        "{message}"
    );
    assert!(!hal::writes().contains(&Write::Start));
    assert_eq!(hal::settings(), before);
}

/// Sem o hog, outro som pode entrar no meio da faixa, e o veredito só saberia disso no primeiro poll.
#[test]
fn o_device_que_deixa_de_ser_do_player_durante_a_partida_e_recusado() {
    let track = track_96_24();
    let cases: [(fn(), &str); 3] = [
        (
            hal::hide_hog_owner,
            "não consegui ler quem usa o device em modo exclusivo",
        ),
        (hal::take_by_other_app, "em uso exclusivo por"),
        (hal::lose_hog, "o device saiu do modo exclusivo"),
    ];
    for (lose, reason) in cases {
        let rig = Rig::with(dac());
        rig.engine.load(track.path()).expect("deveria carregar");
        hal::when_volume_is_checked(lose);

        let error = rig.engine.play().expect_err("o device não é mais nosso");

        assert!(error.contains(reason), "{error}");
        assert!(!hal::writes().contains(&Write::Start));
        assert_eq!(rig.engine.status().verdict(), None);
        assert!(!rig.engine.status().hog_held());
    }
}

/// O fone no compartilhado, com a faixa carregada.
fn shared_headphones_with(track: &Track) -> Rig {
    let rig = Rig::with(Device::headphones());
    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("parado, a troca só escolhe");
    rig.engine.load(track.path()).expect("deveria carregar");
    rig
}

/// No compartilhado ninguém confere o rate depois do pré-buffer: quem o vê é o primeiro poll, pelo aviso. Se a
/// partida o desse por visto, a faixa inteira sairia noutra velocidade.
#[test]
fn no_compartilhado_o_rate_trocado_enquanto_a_faixa_se_prepara_pausa_no_primeiro_poll() {
    let track = track_96_24();
    let rig = shared_headphones_with(&track);
    hal::when_volume_is_settled(|| hal::announce_rate_by_other_app(48_000.0));

    rig.engine.play().expect("deveria tocar");
    rig.engine.poll_finished();

    assert!(rig.engine.status().device_suspect(), "o aviso se perdeu");
    let warning = rig.engine.recover().expect("o rate não é o da faixa");
    assert!(warning.contains("rate"), "{warning}");
    assert_eq!(rig.engine.state(), PlayerState::Paused);
    assert!(
        hal::running_callback().is_none(),
        "a tela diz pausado, e a faixa continua saindo na velocidade errada"
    );
}

/// Sem isto, a faixa continuaria na saída que o ouvinte deixou.
#[test]
fn no_compartilhado_a_saida_que_muda_durante_a_partida_e_seguida() {
    let track = track_96_24();
    let rig = shared_headphones_with(&track);
    hal::when_volume_is_settled(|| {
        let rates = [44_100.0, 96_000.0];
        hal::plug_in(Device::new("Outra saída", &rates, &[Sample::Float32]));
    });

    rig.engine.play().expect("deveria tocar");
    rig.engine.poll_finished();

    assert_eq!(rig.engine.recover(), None);
    let output = rig.engine.output_device_name();
    assert_eq!(output.as_deref(), Some("Outra saída"));
    assert_eq!(rig.engine.state(), PlayerState::Playing);
}

/// Um DAC de 16 bits que o player leva a 24 bits não misturáveis: o callback tem de ir junto com o físico.
fn dac_with_direct_24_bits() -> Device {
    let layouts = [
        Layout::mixable(Sample::Int16),
        Layout::non_mixable(Sample::Int24),
    ];
    Device::publishing("DAC simulado", &[44_100.0, 96_000.0], &layouts)
}

/// O som preparado para o formato antigo seria recusado na conferência, em todo Play.
#[test]
fn o_callback_que_assenta_depois_do_fisico_toca_a_faixa_inteira() {
    let track = track_96_24();
    let rig = Rig::with(dac_with_direct_24_bits().with_faults(&[Fault::CallbackSettlesLate]));

    rig.play(&track);
    rig.listen_to_end();

    assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Int24));
}

/// O float32 também guarda os 24 bits: a espera acaba no prazo, e a faixa toca.
#[test]
fn o_callback_que_nunca_deixa_o_float32_toca_assim_mesmo() {
    let track = track_96_24();
    let float32 = Sample::Float32.format(96_000.0);
    let rig = Rig::with(dac_with_direct_24_bits().with_surprise_format(float32));

    rig.play(&track);
    rig.listen_to_end();

    assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
}

/// Num formato misturável o callback fica em float32, e esperar por ele custaria um quarto de segundo em
/// toda partida.
#[test]
fn o_formato_misturavel_nao_espera_o_callback() {
    /// O de antes do player, o da aquisição e o da conferência.
    const READS: u32 = 3;
    for device in [Device::headphones(), dac()] {
        let rig = Rig::with(device);
        rig.play(&track_96_24());
        assert_eq!(hal::callback_format_reads(), READS);
    }
}

/// O decodificador já entrega no formato antigo. O novo também guarda a faixa, mas lido com o tamanho de
/// amostra do outro vira ruído em volume total.
#[test]
fn o_callback_que_muda_de_formato_durante_a_partida_e_recusado() {
    let track = track_96_24();
    let device = dac()
        .with_callback_format(CallbackFormat::SameAsPhysical)
        .with_faults(&[Fault::PhysicalFormatSettlesOnVolume]);
    let rig = Rig::with(device);
    rig.engine.load(track.path()).expect("deveria carregar");

    play_fails_and_gives_back(
        &rig,
        "o device mudou o formato do callback durante a partida",
    );
    assert!(!hal::writes().contains(&Write::Start));
}
