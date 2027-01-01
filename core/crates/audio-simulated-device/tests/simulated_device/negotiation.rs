//! O formato que a negociação escolhe num device que publica vários. O que ela escolhe, a partida aceita: a
//! faixa carregada toca inteira.

use audio_domain::output_mode::OutputMode;
use audio_domain::transitions::PlayerState;

use crate::assumed::track_44_32;
use crate::device::{Device, Layout, Sample};
use crate::hal;
use crate::mac::{Rig, assert_only_silence_after, assert_whole};
use crate::track::{Container, Spec, Track};

fn dac_with(layouts: &[Layout]) -> Device {
    Device::publishing("DAC simulado", &[44_100.0, 48_000.0], layouts)
}

/// `track` toca em `chosen`, e o device volta a ser como era.
fn plays_in(device: Device, track: &Track, chosen: Layout) -> Rig {
    let rig = Rig::with(device);
    let before = hal::settings();

    rig.play(track);
    assert_eq!(hal::settings().physical, chosen);
    rig.listen_to_end();
    rig.engine.shutdown().expect("deveria devolver o device");

    assert_eq!(hal::settings(), before);
    rig
}

/// A recusa vem na carga, antes de alguém mexer no device.
fn load_is_refused(device: Device, track: &Track, reason: &str) {
    let rig = Rig::with(device);

    let refused = rig.engine.load(track.path());

    assert_eq!(refused.expect_err("nenhum formato serve"), reason);
    assert_eq!(hal::writes(), []);
}

fn track_16() -> Track {
    Track::noise(Spec {
        bits: 16,
        ..Spec::stereo24(48_000, 2)
    })
}

#[test]
fn formato_que_nao_e_pcm_nunca_e_escolhido() {
    let pcm = Layout::mixable(Sample::Int16);

    plays_in(dac_with(&[pcm]).with_passthrough(), &track_16(), pcm);
}

/// O DAC que aceita qualquer rate entre dois publica a faixa, e não uma lista.
#[test]
fn device_de_faixa_continua_toca_um_rate_do_meio_dela() {
    let pcm = Layout::mixable(Sample::Int16);
    let rates = [44_100.0, 48_000.0, 96_000.0];
    let device = Device::publishing("DAC simulado", &rates, &[pcm]).with_continuous_rates();

    plays_in(device, &track_16(), pcm);
}

fn surround() -> Track {
    Track::noise(Spec {
        bits: 16,
        channels: 6,
        ..Spec::stereo24(48_000, 2)
    })
}

#[test]
fn seis_canais_num_device_de_oito_saem_na_ordem_e_os_outros_dois_ficam_mudos() {
    let track = surround();
    let eight = Layout::mixable(Sample::Int16).with_channels(8);

    let rig = plays_in(dac_with(&[eight]), &track, eight);

    let music = track.in_channels(Sample::Float32, 8);
    assert_only_silence_after(&rig.mac.heard(), &music);
}

/// Um HDMI que está em estéreo também recebe a faixa: no exclusivo quem escolhe o formato é o player.
#[test]
fn seis_canais_vao_para_o_formato_de_oito_em_qualquer_ordem_e_estado_do_device() {
    let track = surround();
    let two = Layout::mixable(Sample::Int16);
    let eight = two.with_channels(8);
    for layouts in [[two, eight], [eight, two]] {
        for in_use in layouts {
            eprintln!("{layouts:?}, em {in_use:?}");
            let device = dac_with(&layouts).starting_in(in_use);

            let rig = plays_in(device, &track, eight);

            let music = track.in_channels(Sample::Float32, 8);
            assert_only_silence_after(&rig.mac.heard(), &music);
        }
    }
}

/// Num formato de oito, o estéreo sairia com seis canais mudos, e o mono, só no primeiro.
#[test]
fn mono_e_estereo_preferem_o_formato_de_dois_canais() {
    let two = Layout::mixable(Sample::Int16);
    let eight = two.with_channels(8);
    for channels in [1, 2] {
        let track = Track::noise(Spec {
            channels,
            ..track_16().spec
        });

        let rig = plays_in(dac_with(&[eight, two]), &track, two);

        assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
    }
}

/// O HAL converte: o callback recebe float32, que guarda os 16 bits, e os 20 do device também.
#[test]
fn os_20_bits_de_um_formato_misturavel_servem_a_uma_faixa_de_16() {
    let track = track_16();
    let twenty = Layout::mixable(Sample::Int20In32);

    let rig = plays_in(dac_with(&[twenty]), &track, twenty);

    assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
}

/// Num formato não misturável o callback recebe os próprios 20 bits, que o player não sabe entregar.
#[test]
fn os_20_bits_que_a_partida_recusaria_nao_sao_escolhidos() {
    let track = track_16();
    let twenty = Layout::non_mixable(Sample::Int20In32);
    for other in [
        Layout::non_mixable(Sample::Int24),
        Layout::mixable(Sample::Int20In32),
    ] {
        let rig = plays_in(dac_with(&[twenty, other]), &track, other);

        let delivered = if other.sample == Sample::Int24 {
            Sample::Int24
        } else {
            Sample::Float32
        };
        assert_whole(&rig.mac.heard(), &track.in_stereo(delivered));
    }

    load_is_refused(
        dac_with(&[twenty]),
        &track,
        "o formato físico do device em 48000 Hz que serviria à faixa não tem bits múltiplos de 8, e o \
         player não sabe entregar nele",
    );
}

/// O float32 do formato misturável guarda 24 bits: 96% das amostras sairiam arredondadas.
#[test]
fn o_inteiro_de_32_bits_vai_para_a_variante_que_entrega_os_32_ao_callback() {
    let track = track_44_32();
    let mixable = Layout::mixable(Sample::Int32);
    let non_mixable = Layout::non_mixable(Sample::Int32);
    for layouts in [[mixable, non_mixable], [non_mixable, mixable]] {
        let rig = plays_in(dac_with(&layouts), &track, non_mixable);

        assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Int32));
    }

    load_is_refused(
        dac_with(&[mixable]),
        &track,
        "o device tem formato físico para a faixa em 44100 Hz, mas o macOS só chega a ele por float32, \
         que guarda 24 bits de um inteiro; tocar assim arredondaria o arquivo",
    );
}

/// O mixer já trabalha em float32, e a tela não promete bit-perfect (ADR 0005).
#[test]
fn no_compartilhado_o_inteiro_de_32_bits_continua_tocando() {
    let rig = Rig::with(dac_with(&[Layout::mixable(Sample::Int32)]));
    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("parado, a troca só escolhe");

    rig.play(&track_44_32());
    rig.listen_to_end();

    assert_eq!(rig.engine.state(), PlayerState::Finished);
}

/// O compartilhado não troca o formato físico. A recusa diz isso, e a promessa que ela faz é cumprida.
#[test]
fn no_compartilhado_a_recusa_fala_do_formato_em_uso_e_a_faixa_toca_no_exclusivo() {
    let samples = [Sample::Int16, Sample::Int24, Sample::Float32];
    let device = Device::new("DAC simulado", &[48_000.0], &samples);
    let of_24 = Track::noise(Spec::stereo24(48_000, 2));
    for track in [
        of_24.stored_as(Container::Aac),
        Track::float_noise(Spec::float32(48_000, 2)),
        of_24,
    ] {
        eprintln!("{}", track.file_name());
        let rig = Rig::with(device.clone());
        rig.engine
            .set_output_mode(OutputMode::Shared)
            .expect("parado, a troca só escolhe");

        let refused = rig.engine.load(track.path());

        assert_eq!(
            refused.expect_err("o formato em uso tem 16 bits"),
            "esta faixa não toca com o device em inteiro de 16 bits, 2 canais, e o modo compartilhado \
             não troca o formato físico; no modo exclusivo ela toca"
        );
        assert_eq!(hal::writes(), []);

        rig.engine
            .set_output_mode(OutputMode::Exclusive)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.listen_to_end();
        assert_eq!(rig.engine.state(), PlayerState::Finished);
    }
}

/// As duas variantes guardam os 24 bits. Entre iguais vale a ordem do device.
#[test]
fn com_24_bits_a_variante_que_o_device_publica_primeiro_e_a_escolhida() {
    let track = Track::noise(Spec::stereo24(48_000, 2));
    let mixable = Layout::mixable(Sample::Int24);
    let non_mixable = Layout::non_mixable(Sample::Int24);
    for (layouts, delivered) in [
        ([mixable, non_mixable], Sample::Float32),
        ([non_mixable, mixable], Sample::Int24),
    ] {
        let rig = plays_in(dac_with(&layouts), &track, layouts[0]);

        assert_whole(&rig.mac.heard(), &track.in_stereo(delivered));
    }
}
