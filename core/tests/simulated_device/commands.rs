//! Os comandos do ouvinte no meio da música. O que sai do callback não pode perder nem repetir nada:
//! juntando os pedaços de antes e de depois do comando, tem de dar a faixa.

use hog_audio::api::AudioPlayer;
use hog_audio::output_mode::OutputMode;
use hog_audio::transitions::PlayerState;
use hog_audio::tuning::curve::{Curve, CurvePoint};
use hog_audio::tuning::design::DEFAULT_TAPS;

use crate::device::{CallbackFormat, Device, Sample};
use crate::hal;
use crate::mac::{BLOCK, Pace, Rig, SimulatedMac, assert_same, assert_whole, wait_for_full_ring};
use crate::track::{Spec, Track};

const FLOAT_FRAME: usize = 8;

#[test]
fn pausar_e_retomar_nao_perde_nem_repete_nada() {
    let track = Track::noise(Spec::stereo24(96_000, 40));
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let rig = Rig::with(Device::headphones());
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);

        // Pausas seguidas, no primeiro bloco e com a produtora já parada no ring cheio.
        for blocks in [1, 1, 60, 150] {
            rig.mac.listen(blocks);
            wait_for_full_ring();
            rig.engine.pause().expect("deveria pausar");
            assert_eq!(rig.engine.state(), PlayerState::Paused);
            assert!(hal::running_callback().is_none(), "o device para de pedir");
            assert_eq!(hal::settings().hogged, mode == OutputMode::Exclusive);
            assert_eq!(hal::registered_callbacks(), 1, "a pausa não solta nada");
            rig.engine.play().expect("deveria retomar");
        }
        rig.listen_to_end();

        assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
        assert_eq!(rig.engine.status().underruns(), 0);
    }
}

#[test]
fn mudar_o_volume_mexe_no_device_e_nao_nas_amostras() {
    let track = Track::noise(Spec::stereo24(44_100, 10));
    let rig = Rig::with(Device::headphones());
    rig.play(&track);

    for scalar in [0.4, 0.05, 1.0, 0.0, 0.3] {
        rig.mac.listen(5);
        rig.engine
            .set_volume(scalar)
            .expect("deveria mudar o volume");
        assert_eq!(hal::settings().volume, Some(scalar));
        assert_eq!(rig.engine.status().volume(), Some(scalar));
    }
    rig.listen_to_end();

    assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
}

#[test]
fn trocar_de_modo_tocando_continua_do_frame_seguinte() {
    let track = Track::noise(Spec::stereo24(96_000, 40));
    let rig = Rig::with(Device::headphones());
    rig.play(&track);

    for mode in [
        OutputMode::Shared,
        OutputMode::Exclusive,
        OutputMode::Shared,
    ] {
        rig.mac.listen(20);
        rig.engine
            .set_output_mode(mode)
            .expect("deveria trocar de modo");
        assert_eq!(rig.engine.state(), PlayerState::Playing);
        let exclusive = mode == OutputMode::Exclusive;
        assert_eq!(hal::settings().hogged, exclusive);
        assert_eq!(rig.engine.status().hog_held(), exclusive);
        assert_eq!(hal::settings().volume, Some(0.25), "o volume não muda");
    }
    rig.listen_to_end();

    assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
    assert_eq!(rig.engine.status().underruns(), 0);
}

/// O volume começa acima do teto: soltar o device não pode devolver os 90% de antes do hog a quem
/// estava ouvindo em 50% (ADR 0005).
#[test]
fn trocar_de_modo_na_pausa_retoma_do_frame_seguinte_no_mesmo_volume() {
    let track = Track::noise(Spec::stereo24(48_000, 20));
    let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
    rig.play(&track);
    rig.mac.listen(30);
    rig.engine.pause().expect("deveria pausar");

    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("deveria trocar de modo");
    assert!(!hal::settings().hogged, "o hog sai na hora");
    assert_eq!(hal::settings().volume, Some(0.5));
    rig.engine.play().expect("deveria retomar");
    assert_eq!(hal::settings().volume, Some(0.5));
    rig.listen_to_end();

    assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
}

/// Com o hog tomado, a saída padrão do sistema já é outra: a faixa nova tem de continuar no mesmo
/// device, no rate dela, desde o primeiro frame.
#[test]
fn trocar_de_faixa_tocando_comeca_a_nova_do_primeiro_frame() {
    let first = Track::noise(Spec::stereo24(44_100, 40));
    let second = Track::noise(Spec::stereo24(96_000, 5));
    let rig = Rig::with(Device::headphones());
    rig.play(&first);
    rig.mac.listen(50);

    rig.play(&second);
    assert_eq!(hal::settings().rate, 96_000.0);
    rig.listen_to_end();

    let heard = rig.mac.heard();
    let (before, after) = heard.split_at(50 * BLOCK as usize * FLOAT_FRAME);
    assert_same(before, &first.in_stereo(Sample::Float32)[..before.len()]);
    assert_whole(after, &second.in_stereo(Sample::Float32));
}

/// O caminho do app: a fila avança sozinha quando a faixa acaba.
#[test]
fn a_fila_toca_cada_faixa_inteira_no_rate_dela() {
    let tracks = [
        Track::noise(Spec::stereo24(44_100, 5)),
        Track::noise(Spec {
            bits: 16,
            ..Spec::stereo24(96_000, 5)
        }),
        Track::noise(Spec::stereo24(96_000, 5)),
    ];
    let mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    let mut paths = Vec::new();
    for track in &tracks {
        paths.push(track.path().to_string());
    }
    player.append_tracks(paths);
    player.play().expect("deveria tocar");

    let mut start = 0;
    for track in &tracks {
        assert_eq!(hal::settings().rate, f64::from(track.spec.rate));
        mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
        let heard = mac.heard();
        assert_whole(&heard[start..], &track.in_stereo(Sample::Float32));
        start = heard.len();
        player.advance().expect("deveria avançar");
    }

    assert_eq!(player.snapshot().state, PlayerState::Finished);
    assert_eq!(player.snapshot().underruns, 0);
    player.shutdown().expect("deveria soltar o device");
}

#[test]
fn comecar_no_meio_sai_do_frame_pedido() {
    const START: u32 = 10_001;
    let track = Track::noise(Spec::stereo24(88_200, 5));
    let rig = Rig::with(Device::headphones());
    rig.engine.load(track.path()).expect("deveria carregar");

    rig.engine
        .set_start_frame(u64::from(START))
        .expect("a posição cabe na faixa");
    rig.engine.play().expect("deveria tocar");
    let shown = rig.engine.status().elapsed_seconds();
    rig.listen_to_end();

    let missed = f64::from(track.spec.rate) * shown - f64::from(START);
    assert!(missed.abs() < 0.5, "a tela mostra {shown} s");
    let music = track.in_stereo(Sample::Float32);
    assert_whole(&rig.mac.heard(), &music[START as usize * FLOAT_FRAME..]);
}

#[test]
fn no_fim_o_device_para_e_tocar_de_novo_recomeca_do_inicio() {
    let track = Track::noise(Spec::stereo24(44_100, 5));
    let rig = Rig::with(Device::headphones());
    rig.play(&track);
    rig.listen_to_end();
    let first = rig.mac.heard();
    assert!(hal::running_callback().is_none(), "o device para de pedir");

    rig.engine.play().expect("deveria tocar de novo");
    rig.listen_to_end();

    let music = track.in_stereo(Sample::Float32);
    assert_whole(&first, &music);
    assert_whole(&rig.mac.heard()[first.len()..], &music);
}

/// Um pedido maior que o ring nunca é atendido inteiro. O DAC de 24 bits deixa um pedaço de frame no
/// fim do ring cheio, porque 6 não divide a capacidade: lê-lo antes da hora trocaria os canais.
#[test]
fn depois_de_um_underrun_a_musica_continua_do_frame_seguinte() {
    const FRAME: usize = 6;
    let track = Track::noise(Spec::stereo24(44_100, 60));
    let mac = SimulatedMac::with(
        Device::new("DAC simulado", &[44_100.0], &[Sample::Int24])
            .with_callback_format(CallbackFormat::SameAsPhysical),
    );
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);
    player.play().expect("deveria tocar");

    let capacity = wait_for_full_ring();
    let whole_frames = capacity / FRAME;
    let asked = u32::try_from(whole_frames).expect("o ring tem poucos MB") + 100;
    mac.request(asked, Pace::Now);
    assert_eq!(player.snapshot().underruns, 1, "a tela conta a falha");
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);

    let heard = mac.heard();
    let music = track.in_stereo(Sample::Int24);
    let (before, rest) = heard.split_at(whole_frames * FRAME);
    let (gap, after) = rest.split_at(100 * FRAME);
    assert_ne!(capacity % FRAME, 0, "sem frame pela metade, nada se prova");
    assert_same(before, &music[..before.len()]);
    assert!(gap.iter().all(|&byte| byte == 0), "a falha sai em silêncio");
    assert_whole(after, &music[before.len()..]);
}

/// O filtro ainda responde às últimas amostras depois que o arquivo acaba.
#[test]
fn no_modo_afinado_a_cauda_do_filtro_sai_depois_da_faixa() {
    let spec = Spec::stereo24(44_100, 5);
    let mut samples = vec![0; spec.frames as usize * 2];
    for sample in samples.iter_mut().rev().take(2) {
        *sample = 1 << 22;
    }
    let track = Track::with_samples(spec, samples);
    let rig = Rig::with(Device::headphones());
    let curve = Curve::from_points(vec![
        CurvePoint { hz: 20.0, db: 0.0 },
        CurvePoint { hz: 200.0, db: 6.0 },
        CurvePoint {
            hz: 20_000.0,
            db: 0.0,
        },
    ]);
    rig.engine
        .set_tuning(Some(curve.expect("a curva é válida")));

    rig.play(&track);
    rig.listen_to_end();

    let heard = rig.mac.heard();
    let tail = &heard[spec.frames as usize * FLOAT_FRAME..];
    assert!(
        tail.iter().any(|&byte| byte != 0),
        "o fim da faixa foi cortado"
    );
    assert!(
        tail.len() / FLOAT_FRAME >= DEFAULT_TAPS - 1,
        "a cauda saiu com {} frames",
        tail.len() / FLOAT_FRAME
    );
}
