//! A faixa sem perda chega ao device byte a byte, do primeiro ao último frame.

use std::sync::mpsc;
use std::time::Duration;

use crate::assumed::flat_curve;
use crate::device::{CallbackFormat, Device, Fault, Sample};
use crate::hal;
use crate::mac::{
    BLOCK, Pace, Rig, assert_only_silence_after, assert_same, assert_whole, producer_is_done,
    ring_level, wait_for_full_ring,
};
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

/// Com o ring cheio, o último bloco ainda está na mão da produtora: avisar o fim agora o perderia. A
/// espera dá a ela tempo de avisar cedo demais.
#[test]
fn a_produtora_nao_avisa_o_fim_com_musica_por_gravar() {
    const RING_BYTES: u32 = 1 << 20;
    const LONG_ENOUGH_TO_FAIL: Duration = Duration::from_millis(20);
    let spec = Spec {
        frames: RING_BYTES / 8 + 1_000,
        ..Spec::stereo24(44_100, 0)
    };
    let track = Track::noise(spec);
    let rig = Rig::with(Device::headphones());

    rig.play(&track);
    assert_eq!(wait_for_full_ring(), RING_BYTES as usize);
    std::thread::sleep(LONG_ENOUGH_TO_FAIL);

    assert!(!producer_is_done());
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

/// Quando o callback entrega o último frame, o device ainda guarda uns blocos. Ele só pode parar depois
/// de tocá-los, caia o fim da faixa onde cair no bloco.
#[test]
fn no_fim_o_device_so_para_depois_de_tocar_tudo() {
    for (device, sample) in [
        (Device::headphones(), Sample::Float32),
        (
            Device::headphones().with_callback_format(CallbackFormat::Float32PerChannel),
            Sample::Float32,
        ),
        (
            Device::dac().with_callback_format(CallbackFormat::SameAsPhysical),
            Sample::Int24,
        ),
    ] {
        for extra in [0, 1, 37, BLOCK / 2, BLOCK - 1] {
            let spec = Spec {
                frames: BLOCK * 10 + extra,
                ..Spec::stereo24(96_000, 0)
            };
            let track = Track::noise(spec);
            let rig = Rig::with(device.clone());

            rig.play(&track);
            rig.listen_to_end();

            assert!(hal::running_callback().is_none(), "o device para no fim");
            assert_whole(&rig.mac.played(), &track.in_stereo(sample));
        }
    }
}

/// Uma caixa sem fio pode guardar segundos de música.
#[test]
fn device_que_guarda_dois_segundos_toca_tudo_antes_de_parar() {
    let track = Track::noise(Spec::stereo24(44_100, 5));
    let rig = Rig::with(Device::headphones().with_latency(2 * 44_100));

    rig.play(&track);
    rig.listen_to_end();

    assert_only_silence_after(&rig.mac.played(), &track.in_stereo(Sample::Float32));
}

/// Nesse device, o tamanho de bloco de sempre é o menor. O que ele pode guardar sem tocar é o maior.
#[test]
fn no_device_de_bloco_variavel_o_fim_conta_o_maior_bloco() {
    let track = Track::noise(Spec::stereo24(96_000, 3));
    let rig = Rig::with(Device::headphones().with_largest_block(BLOCK * 2));

    rig.play(&track);
    rig.listen_to_end();

    assert_only_silence_after(&rig.mac.played(), &track.in_stereo(Sample::Float32));
}

/// Um dado que falta não apaga o que o device já disse: a folga fixa é menor do que o meio segundo que
/// ele declara guardar. E sem saber o maior bloco, o menor não basta.
#[test]
fn uma_leitura_que_falha_nao_encurta_a_espera_do_fim() {
    const HALF_A_SECOND: u32 = 44_100 / 2;
    let track = Track::noise(Spec::stereo24(44_100, 5));
    let slow = Device::headphones().with_latency(HALF_A_SECOND);
    let variable = Device::headphones().with_largest_block(BLOCK * 2);
    for device in [
        slow.clone().with_faults(&[Fault::NoSafetyOffset]),
        slow.with_largest_block(BLOCK * 2)
            .with_faults(&[Fault::BlockUnreadable]),
        variable.with_faults(&[Fault::LargestBlockUnreadable]),
    ] {
        eprintln!("{device:?}");
        let rig = Rig::with(device);

        rig.play(&track);
        rig.listen_to_end();

        assert_only_silence_after(&rig.mac.played(), &track.in_stereo(Sample::Float32));
    }
}

/// Um device que diz guardar horas de música não segura a faixa seguinte: o ouvinte espera no máximo 5 s
/// (ADR 0007).
#[test]
fn latencia_absurda_nao_impede_o_fim_da_faixa() {
    /// O último bloco da música, que sai incompleto, e o que passa do limite.
    const PARTIAL_BLOCKS: u32 = 2;
    const FLOAT_FRAME: usize = 8;
    const MOST_SILENCE: usize = (5 * 44_100 + PARTIAL_BLOCKS * BLOCK) as usize * FLOAT_FRAME;
    let track = Track::noise(Spec::stereo24(44_100, 2));
    for faults in [
        &[Fault::LatencyAbsurd][..],
        &[Fault::LatencyAbsurd, Fault::NoSafetyOffset],
    ] {
        let rig = Rig::with(Device::headphones().with_faults(faults));

        rig.play(&track);
        rig.listen_to_end();

        let music = track.in_stereo(Sample::Float32);
        let silence = assert_only_silence_after(&rig.mac.heard(), &music);
        assert!(silence <= MOST_SILENCE, "{silence} bytes de silêncio");
    }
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

/// Ler um WAV é tão rápido que o ring enche mesmo sem a partida esperar. O filtro da afinação é mais lento: ligado
/// antes da hora, o device acharia o ring quase vazio, e o começo sairia picotado.
#[test]
fn o_device_so_liga_com_meio_ring_de_musica() {
    let rig = Rig::with(Device::headphones());
    rig.engine.set_tuning(Some(flat_curve()));
    let (tell, told) = mpsc::channel();
    hal::when_device_starts(move || tell.send(ring_level()).expect("o teste espera a resposta"));

    rig.play(&Track::noise(Spec::stereo24(44_100, 40)));

    let level = told.try_recv().expect("o device deveria ter ligado");
    assert!(level >= 0.5, "o device ligou com o ring em {level}");
}
