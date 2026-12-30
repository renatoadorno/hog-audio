//! O que o arquivo guarda decide onde ele toca: as recusas e os casos em que só uma saída serve.

use audio_domain::output_mode::OutputMode;
use hog_audio::api::probe_track;

use crate::device::{CallbackFormat, Device, Sample};
use crate::hal;
use crate::mac::{Rig, assert_whole};
use crate::track::{Container, Spec, Track};

/// Um DAC que publica `samples` e entrega ao callback o próprio formato físico.
fn dac_with(samples: &[Sample]) -> Device {
    Device::new("DAC simulado", &[44_100.0, 96_000.0], samples)
        .with_callback_format(CallbackFormat::SameAsPhysical)
}

fn float_arrives_whole(device: Device, mode: OutputMode, track: &Track) {
    let rig = Rig::with(device);
    rig.engine
        .set_output_mode(mode)
        .expect("parado, a troca só escolhe");

    rig.play(track);
    assert_eq!(hal::settings().physical.sample, Sample::Float32);
    rig.listen_to_end();

    assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
    assert_eq!(rig.engine.status().problem(), None);
}

#[test]
fn todo_float32_chega_ao_float32_sem_mudar_nenhum_bit() {
    for rate in [44_100, 96_000] {
        let wav = Track::float_noise(Spec::float32(rate, 5));
        let aiff = wav.stored_as(Container::Float32Aifc);
        let caf = wav.stored_as(Container::Float32Caf);
        for track in [&wav, &aiff, &caf] {
            eprintln!("{}", track.file_name());
            float_arrives_whole(Device::headphones(), OutputMode::Exclusive, track);
        }
    }
}

#[test]
fn no_compartilhado_o_float32_tambem_chega_sem_mudar_nenhum_bit() {
    for rate in [44_100, 96_000] {
        let track = Track::float_noise(Spec::float32(rate, 5));
        float_arrives_whole(Device::headphones(), OutputMode::Shared, &track);
    }
}

/// Como o mono de inteiros, ele sai igual nos dois canais.
#[test]
fn o_float32_mono_chega_sem_mudar_nenhum_bit() {
    let spec = Spec {
        channels: 1,
        ..Spec::float32(96_000, 5)
    };
    let track = Track::float_noise(spec);
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        float_arrives_whole(Device::headphones(), mode, &track);
    }
}

/// O inteiro de 32 bits tem a mesma largura e viria antes na escolha, mas arredonda e corta o float.
#[test]
fn o_dac_com_inteiro_e_float_toca_o_float32_em_float() {
    let track = Track::float_noise(Spec::float32(96_000, 5));
    let dac = dac_with(&[Sample::Int32, Sample::Float32]);
    float_arrives_whole(dac, OutputMode::Exclusive, &track);
}

/// No compartilhado o player não troca o formato físico: ter o float32 na lista não basta, se o device está
/// noutro.
#[test]
fn no_compartilhado_o_float32_so_toca_se_o_device_ja_esta_em_float() {
    let track = Track::float_noise(Spec::float32(96_000, 2));
    for sample in [Sample::Int24, Sample::Int32] {
        let rig = Rig::with(dac_with(&[sample, Sample::Float32]));
        rig.engine
            .set_output_mode(OutputMode::Shared)
            .expect("parado, a troca só escolhe");

        let error = rig
            .engine
            .load(track.path())
            .expect_err("o device está num formato inteiro");

        let in_use = format!("com o device em inteiro de {} bits", sample.bits());
        assert!(error.contains(&in_use), "{sample:?}: {error}");
    }
}

/// A resolução é a do arquivo, na carga, na fila e na partida.
#[test]
fn a_faixa_float32_mostra_32_bits() {
    let track = Track::float_noise(Spec::float32(96_000, 2));
    let rig = Rig::with(Device::headphones());

    let loaded = rig.engine.load(track.path()).expect("deveria carregar");
    let probed = probe_track(track.path().to_string()).expect("deveria abrir");

    assert_eq!(loaded.bit_depth, Some(32));
    assert_eq!(probed.bit_depth, Some(32));
}

#[test]
fn float32_em_dac_inteiro_e_recusado_nos_dois_modos() {
    let track = Track::float_noise(Spec::float32(96_000, 2));
    for sample in [Sample::Int24, Sample::Int32] {
        for mode in [OutputMode::Exclusive, OutputMode::Shared] {
            let rig = Rig::with(dac_with(&[sample]));
            rig.engine
                .set_output_mode(mode)
                .expect("parado, a troca só escolhe");

            let error = rig
                .engine
                .load(track.path())
                .expect_err("um inteiro não guarda o float");

            assert!(
                error.contains("é float32") && error.contains("0 dB"),
                "{sample:?}: {error}"
            );
            assert_eq!(hal::writes(), []);
        }
    }
}

#[test]
fn float_de_64_bits_continua_recusado() {
    let track = Track::float_noise(Spec::float32(96_000, 2)).stored_as(Container::Float64Wav);
    for device in [
        Device::headphones(),
        dac_with(&[Sample::Int32, Sample::Float32]),
    ] {
        let rig = Rig::with(device);

        let error = rig
            .engine
            .load(track.path())
            .expect_err("o float32 não guarda o float de 64");

        assert!(error.contains("comporta 64 bits sem perda"), "{error}");
    }
}

/// Uma pasta cheia deles na fila gastaria os arquivos que o processo pode abrir.
#[test]
fn a_recusa_fecha_o_arquivo() {
    const REFUSALS: usize = 100;
    let track = Track::noise(Spec::stereo24(44_100, 2)).stored_as(Container::MuLawWav);
    let before = open_files();

    for _ in 0..REFUSALS {
        probe_track(track.path().to_string()).expect_err("o codec tem perda");
    }

    // No `cargo test`, os testes vizinhos também abrem arquivos neste processo.
    let left_open = open_files().saturating_sub(before);
    assert!(left_open < REFUSALS / 2, "{left_open} ficaram abertos");
}

fn open_files() -> usize {
    let listed = std::fs::read_dir("/dev/fd").expect("listar os arquivos abertos");
    listed.count()
}

#[test]
fn mu_law_e_a_law_sao_recusados_como_os_outros_codecs_com_perda() {
    let track = Track::noise(Spec::stereo24(44_100, 2));
    for (container, codec) in [(Container::MuLawWav, "ulaw"), (Container::ALawCaf, "alaw")] {
        let rig = Rig::with(Device::headphones());

        let error = rig
            .engine
            .load(track.stored_as(container).path())
            .expect_err("o codec tem perda");

        assert!(
            error.starts_with(codec) && error.contains("fora dos codecs com perda suportados"),
            "{container:?}: {error}"
        );
        assert_eq!(hal::writes(), []);
    }
}
