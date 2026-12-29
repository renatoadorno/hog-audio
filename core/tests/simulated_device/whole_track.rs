//! A faixa sem perda chega ao device byte a byte, do primeiro ao último frame.

use crate::device::{Device, Sample};
use crate::mac::{BLOCK, Pace, Rig, assert_same, assert_whole, wait_for_full_ring};
use crate::track::{Container, Spec, Track};

/// 16 e 24 bits, mono e estéreo, nos quatro rates do fone.
fn every_format_arrives_whole(container: Container) {
    for rate in [44_100, 48_000, 88_200, 96_000] {
        for bits in [16, 24] {
            for channels in [1, 2] {
                let spec = Spec {
                    bits,
                    channels,
                    ..Spec::stereo24(rate, 2)
                };
                let track = Track::noise(spec).stored_as(container);
                let rig = Rig::with(Device::headphones());

                rig.play(&track);
                rig.listen_to_end();

                eprintln!("{container:?} {spec:?}");
                assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
                assert_eq!(rig.engine.status().underruns(), 0);
            }
        }
    }
}

#[test]
fn todo_wav_chega_inteiro_ao_device() {
    every_format_arrives_whole(Container::Wav);
}

#[test]
fn todo_flac_chega_inteiro_ao_device() {
    every_format_arrives_whole(Container::Flac);
}

#[test]
fn todo_alac_chega_inteiro_ao_device() {
    every_format_arrives_whole(Container::Alac);
}

#[test]
fn todo_aiff_chega_inteiro_ao_device() {
    every_format_arrives_whole(Container::Aiff);
}

#[test]
fn todo_caf_chega_inteiro_ao_device() {
    every_format_arrives_whole(Container::Caf);
}

/// O ring guarda uns 3 s: em 5 s ele dá a volta, e a produtora acaba com música ainda por sair.
#[test]
fn faixa_maior_que_o_ring_chega_inteira() {
    for rate in [44_100, 96_000] {
        let track = Track::noise(Spec::stereo24(rate, 50));
        let rig = Rig::with(Device::headphones());

        rig.play(&track);
        let capacity = wait_for_full_ring();
        rig.listen_to_end();

        let music = track.in_stereo(Sample::Float32);
        assert!(capacity < music.len(), "a faixa coube inteira no ring");
        assert_whole(&rig.mac.heard(), &music);
        assert_eq!(rig.engine.status().underruns(), 0);
    }
}

/// O último bloco sai cheio, e o fim só aparece no pedido seguinte.
#[test]
fn faixa_que_acaba_no_fim_de_um_bloco_chega_inteira() {
    let spec = Spec {
        frames: BLOCK * 40,
        ..Spec::stereo24(48_000, 0)
    };
    let track = Track::noise(spec);
    let rig = Rig::with(Device::headphones());

    rig.play(&track);
    rig.listen_to_end();

    assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
}

/// A folga entre a produtora e o device: um segundo de música sai sem o device esperar ninguém.
///
/// É o único teste que depende do relógio, porque a partida também depende: ela espera o ring encher
/// até a metade por no máximo 1 s, e sobra tempo mesmo com os núcleos todos ocupados.
#[test]
fn a_partida_deixa_um_segundo_de_musica_pronto() {
    let track = Track::noise(Spec::stereo24(44_100, 40));
    let rig = Rig::with(Device::headphones());

    rig.play(&track);
    for _ in 0..44_100 / BLOCK {
        rig.mac.request(BLOCK, Pace::Now);
    }

    let heard = rig.mac.heard();
    assert_same(&heard, &track.in_stereo(Sample::Float32)[..heard.len()]);
    assert_eq!(rig.engine.status().underruns(), 0);
}
