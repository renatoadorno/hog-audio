//! A faixa que acaba antes da hora: o que saiu saiu certo, e o ouvinte fica sabendo do resto.

use hog_audio::api::AudioPlayer;
use hog_audio::output_mode::OutputMode;
use hog_audio::transitions::PlayerState;
use hog_audio::tuning::curve::{Curve, CurvePoint};

use crate::device::{Device, Sample};
use crate::mac::{Rig, SimulatedMac, assert_same, wait_for_full_ring, without_silence};
use crate::track::{Container, Spec, Track};

/// Maior que o ring: o dano ainda está por ler quando a música começa.
const LONGER_THAN_THE_RING: u32 = 100;

const FLIP_A_BIT: fn(&mut Vec<u8>, usize) = |bytes, at| bytes[at] ^= 0x10;
const CUT: fn(&mut Vec<u8>, usize) = Vec::truncate;

/// O decodificador do FLAC não acusa erro nenhum: só diz que a faixa acabou.
#[test]
fn flac_danificado_avisa_quanto_faltou() {
    for damage in [FLIP_A_BIT, CUT] {
        let track = Track::noise(Spec::stereo24(44_100, 80)).stored_as(Container::Flac);
        track.damage_file(0.5, damage);
        let rig = Rig::with(Device::headphones());

        rig.play(&track);
        rig.listen_to_end();

        let music = track.in_stereo(Sample::Float32);
        let sound = without_silence(&rig.mac.heard(), Sample::Float32);
        assert!(sound.len() < music.len(), "o dano não chegou à música");
        assert_same(&sound, &music[..sound.len()]);
        let missing = u32::try_from((music.len() - sound.len()) / 8).expect("são 8 s de música");
        let missing = f64::from(missing) / 44_100.0;
        let problem = rig.engine.status().problem().expect("deveria avisar");
        let expected = format!("com {missing:.2} s a menos").replace('.', ",");
        assert!(
            problem.contains(track.file_name()) && problem.contains(&expected),
            "esperava {expected:?}: {problem}"
        );
        assert_eq!(rig.engine.early_end(), Some(problem));
    }
}

fn flat_curve() -> Curve {
    let flat = [20.0, 20_000.0].map(|hz| CurvePoint { hz, db: 0.0 });
    Curve::from_points(flat.to_vec()).expect("a curva é válida")
}

/// Encurtar o arquivo aberto é o que o decodificador do MP4 acusa com erro, como um disco que falha.
/// Na faixa com perda só o erro conta, porque a duração dela pode ser estimada.
#[test]
fn erro_do_decodificador_no_meio_da_faixa_vira_aviso() {
    for (container, tuning) in [
        (Container::Alac, None),
        (Container::Alac, Some(flat_curve())),
        (Container::Aac, None),
        (Container::Aac, Some(flat_curve())),
    ] {
        let spec = Spec::stereo24(44_100, LONGER_THAN_THE_RING);
        let track = Track::noise(spec).stored_as(container);
        let rig = Rig::with(Device::headphones());
        rig.engine.set_tuning(tuning);
        rig.play(&track);
        wait_for_full_ring();
        track.damage_file(0.5, CUT);
        rig.listen_to_end();

        let problem = rig.engine.status().problem().expect("deveria avisar");
        assert!(
            problem.contains(track.file_name())
                && problem.contains("parou em")
                && problem.contains("o decodificador falhou"),
            "{container:?}: {problem}"
        );
    }
}

#[test]
fn faixa_com_perda_mais_curta_do_que_declara_nao_avisa() {
    let track = Track::noise(Spec::stereo24(44_100, 80)).stored_as(Container::Aac);
    track.damage_file(0.5, |bytes, at| bytes[at..at + 64].fill(0x55));
    let rig = Rig::with(Device::headphones());

    rig.play(&track);
    rig.listen_to_end();

    let sound = without_silence(&rig.mac.heard(), Sample::Float32);
    assert!(
        sound.len() / 8 < track.spec.frames as usize,
        "o dano não encurtou a faixa"
    );
    assert_eq!(rig.engine.status().problem(), None);
}

/// Começar no meio não é faltar o começo.
#[test]
fn faixa_inteira_que_comecou_no_meio_nao_avisa() {
    let track = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Flac);
    let rig = Rig::with(Device::headphones());
    rig.engine.load(track.path()).expect("deveria carregar");
    rig.engine
        .set_start_frame(10_001)
        .expect("a posição cabe na faixa");
    rig.engine.play().expect("deveria tocar");
    rig.listen_to_end();

    assert_eq!(rig.engine.status().problem(), None);
    assert_eq!(rig.engine.early_end(), None);
}

/// Pular a faixa no meio também a deixa incompleta, e isso não é problema nenhum.
#[test]
fn faixa_interrompida_pelo_ouvinte_nao_avisa() {
    let long = Track::noise(Spec::stereo24(44_100, LONGER_THAN_THE_RING));
    let short = Track::noise(Spec::stereo24(44_100, 2));
    let rig = Rig::with(Device::headphones());
    rig.play(&long);
    rig.mac.listen(3);

    rig.play(&short);
    rig.listen_to_end();

    assert_eq!(rig.engine.status().problem(), None);
}

#[test]
fn no_modo_afinado_a_faixa_danificada_tambem_avisa() {
    let track = Track::noise(Spec::stereo24(44_100, 80)).stored_as(Container::Flac);
    track.damage_file(0.5, FLIP_A_BIT);
    let rig = Rig::with(Device::headphones());
    rig.engine.set_tuning(Some(flat_curve()));

    rig.play(&track);
    rig.listen_to_end();

    let problem = rig.engine.status().problem().expect("deveria avisar");
    assert!(problem.contains("a menos"), "{problem}");
}

/// Acabar antes da hora não é deixar de tocar: o arquivo pode ter a música toda, ou o disco só ter
/// falhado daquela vez.
#[test]
fn na_volta_seguinte_da_fila_a_faixa_curta_toca_de_novo() {
    let first = Track::noise(Spec::stereo24(44_100, 2));
    let short = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Flac);
    short.damage_file(0.5, FLIP_A_BIT);
    let last = Track::noise(Spec::stereo24(44_100, 2));
    let mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![
        first.path().to_string(),
        short.path().to_string(),
        last.path().to_string(),
    ]);
    player.play().expect("deveria tocar");

    for round in 1..=2 {
        for next in [1, 2] {
            mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
            player.advance().expect("deveria avançar");
            assert_eq!(player.snapshot().current_index, Some(next), "volta {round}");
        }
        assert!(player.queue_items()[1].failure.is_some(), "volta {round}");
        player.select_track(0).expect("deveria voltar à primeira");
    }
}

/// O disco falhou uma vez só: tocada de novo, a faixa vai até o fim e não carrega a marca de antes.
#[test]
fn tocar_de_novo_do_inicio_apaga_a_marca() {
    let track = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Flac);
    let whole = track.stored_as(Container::Flac);
    track.damage_file(0.5, FLIP_A_BIT);
    let mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);
    player.play().expect("deveria tocar");
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
    assert!(player.queue_items()[0].failure.is_some());
    let version = player.snapshot().queue_version;

    track.overwrite_file_with(&whole);
    player.play().expect("deveria tocar de novo");

    assert_eq!(player.queue_items()[0].failure, None);
    assert_ne!(player.snapshot().queue_version, version, "a tela relê");
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
    assert_eq!(player.queue_items()[0].failure, None);
    assert_eq!(player.last_problem(), None);
}

/// Retomar não toca o começo de novo, e a marca que a faixa ganhou durante a pausa fica.
#[test]
fn retomar_da_pausa_nao_apaga_a_marca() {
    let track = Track::noise(Spec::stereo24(44_100, 5));
    let whole = track.stored_as(Container::Wav);
    let mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);
    player.play().expect("deveria tocar");
    mac.listen(5);
    mac.listen_during(|| player.pause())
        .expect("deveria pausar");
    // Sem o device, retomar abre o arquivo outra vez.
    player
        .set_output_mode(OutputMode::Shared)
        .expect("deveria trocar de modo");
    track.damage_file(0.0, CUT);
    player.play().expect_err("o arquivo está vazio");
    let mark = player.queue_items()[0].failure.clone();
    assert!(mark.is_some());

    track.overwrite_file_with(&whole);
    player.play().expect("deveria retomar");

    assert!(player.snapshot().elapsed_seconds > 0.0, "veio do meio");
    assert_eq!(player.queue_items()[0].failure, mark);
}

/// O caminho do app. O aviso tem de sobreviver ao começo da faixa seguinte, que apaga os anteriores: o
/// ouvinte só tem alguns décimos de segundo entre as duas.
#[test]
fn na_fila_a_faixa_danificada_fica_marcada_e_a_proxima_comeca() {
    let damaged = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Flac);
    damaged.damage_file(0.5, FLIP_A_BIT);
    let good = Track::noise(Spec::stereo24(44_100, 5));
    let mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![damaged.path().to_string(), good.path().to_string()]);
    player.play().expect("deveria tocar");
    assert_eq!(player.last_problem(), None, "ainda não acabou");

    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
    let ended = player.snapshot();
    let problem = player.last_problem().expect("deveria avisar");
    let marks = |player: &AudioPlayer| {
        let mut marks = Vec::new();
        for item in player.queue_items() {
            marks.push(item.failure);
        }
        marks
    };
    assert_eq!(marks(&player), [Some(problem.clone()), None]);
    assert!(problem.contains(damaged.file_name()), "{problem}");

    player.advance().expect("deveria seguir para a próxima");
    let next = player.snapshot();
    assert_eq!(next.state, PlayerState::Playing);
    assert_eq!(next.current_index, Some(1));
    assert_eq!(player.last_problem(), Some(problem.clone()));
    assert!(
        next.problem_seq > ended.problem_seq,
        "a tela mostra de novo"
    );
    assert_eq!(marks(&player), [Some(problem), None]);

    // Uma vez só: a faixa boa acaba sem aviso novo.
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
    assert_eq!(player.snapshot().problem_seq, next.problem_seq);
    assert_eq!(player.queue_items()[1].failure, None);
}
