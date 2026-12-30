//! A faixa que acaba antes da hora: o que saiu saiu certo, e o ouvinte fica sabendo do resto.

use std::sync::Arc;
use std::time::{Duration, Instant};

use audio_domain::bit_perfect::{Alteration, Verdict};
use audio_domain::output_mode::OutputMode;
use audio_domain::transitions::PlayerState;
use audio_domain::tuning::curve::{Curve, CurvePoint};
use audio_domain::tuning::design::DEFAULT_TAPS;
use hog_audio::api::AudioPlayer;

use crate::device::{Device, Sample};
use crate::hal;
use crate::mac::{
    Rig, SimulatedMac, assert_only_silence_after, assert_same, assert_whole, wait_for_full_ring,
    without_silence,
};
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

/// Um bloco de silêncio já nega o bit-perfect, e meia música faltando nega também. O FLAC aqui não tem
/// underrun nenhum: o que saiu saiu certo.
#[test]
fn a_faixa_que_acabou_antes_da_hora_nao_foi_bit_perfect() {
    let whole = Track::noise(Spec::stereo24(44_100, 5));
    let short = Track::noise(Spec::stereo24(44_100, 80)).stored_as(Container::Flac);
    short.damage_file(0.5, FLIP_A_BIT);
    let rig = Rig::with(Device::headphones().with_volume(Some(1.0)));
    rig.engine.set_requested_volume(None, 1.0);
    let status = rig.engine.status();

    rig.play(&short);
    rig.listen_to_end();
    let ended_early = Verdict::Altered {
        cause: Alteration::EndedEarly,
    };
    assert_eq!(status.verdict(), Some(ended_early));

    rig.play(&whole);
    assert_eq!(status.verdict(), Some(Verdict::BitPerfect), "é outra faixa");
    rig.listen_to_end();
    assert_eq!(status.verdict(), Some(Verdict::BitPerfect));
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
        let (_, problem) = play_until_the_decoder_fails(container, tuning);
        assert!(
            problem.contains("parou em") && problem.contains("o decodificador falhou"),
            "{container:?}: {problem}"
        );
    }
}

/// Os frames de som que saíram e o que o aviso diz depois do nome do arquivo, que vem sem a pasta.
fn play_until_the_decoder_fails(container: Container, tuning: Option<Curve>) -> (usize, String) {
    let spec = Spec::stereo24(44_100, LONGER_THAN_THE_RING);
    let track = Track::noise(spec).stored_as(container);
    let rig = Rig::with(Device::headphones());
    rig.engine.set_tuning(tuning);
    rig.play(&track);
    wait_for_full_ring();
    track.damage_file(0.5, CUT);
    rig.listen_to_end();

    let sound = without_silence(&rig.mac.heard(), Sample::Float32);
    let problem = rig.engine.status().problem().expect("deveria avisar");
    let Some(reason) = problem.strip_prefix(&format!("“{}”", track.file_name())) else {
        panic!("o aviso não começa pelo nome do arquivo: {problem}");
    };
    (sound.len() / 8, reason.to_string())
}

#[test]
fn o_erro_do_decodificador_diz_onde_a_faixa_parou() {
    let (frames, problem) = play_until_the_decoder_fails(Container::Alac, None);
    let frames = u32::try_from(frames).expect("são poucos segundos");
    let stopped = format!("parou em {:.2} s", f64::from(frames) / 44_100.0).replace('.', ",");
    assert!(
        problem.contains(&stopped),
        "esperava {stopped:?}: {problem}"
    );
}

/// O que o filtro ainda deve das últimas amostras lidas é música como as outras.
#[test]
fn no_erro_do_decodificador_a_cauda_do_filtro_ainda_sai() {
    let (direct, stopped) = play_until_the_decoder_fails(Container::Alac, None);
    let (tuned, tuned_stopped) = play_until_the_decoder_fails(Container::Alac, Some(flat_curve()));
    assert_eq!(tuned_stopped, stopped, "pararam em frames diferentes");
    assert_eq!(tuned - direct, DEFAULT_TAPS - 1, "a cauda foi cortada");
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

    let rig = play_from(&track, 10_001);

    assert_eq!(rig.engine.status().problem(), None);
    assert_eq!(rig.engine.early_end(), None);
}

/// Sem a duração, ninguém recusa a posição antes de tocar, e a faixa acaba muda. O decodificador aceita
/// qualquer frame e só diz que não há o que ler.
#[test]
fn sem_duracao_declarada_comecar_depois_do_fim_avisa() {
    let track = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Flac);
    track.hide_duration();
    for start in [track.spec.frames + 1, track.spec.frames * 10] {
        let rig = play_from(&track, start);

        assert_only_silence_after(&rig.mac.heard(), &[]);
        let problem = rig.engine.status().problem().expect("deveria avisar");
        let asked = format!("{:.2} s", f64::from(start) / 44_100.0).replace('.', ",");
        assert!(
            problem.contains(track.file_name()) && problem.contains(&asked),
            "esperava {asked:?}: {problem}"
        );
        assert_eq!(rig.engine.early_end(), Some(problem));
    }
}

/// É de onde parte quem troca de modo enquanto o device toca os últimos blocos: a música já saiu inteira.
#[test]
fn sem_duracao_declarada_comecar_no_fim_exato_nao_avisa() {
    let track = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Flac);
    track.hide_duration();

    let rig = play_from(&track, track.spec.frames);

    assert_eq!(rig.engine.status().problem(), None);
    assert_eq!(rig.engine.early_end(), None);
}

/// Sem música nenhuma, o começo e o fim são o mesmo lugar: nada faltou. Os 0 frames que ela declara se confundem
/// com a duração não declarada.
#[test]
fn a_faixa_vazia_nao_avisa() {
    let track = Track::noise(Spec {
        frames: 0,
        ..Spec::stereo24(44_100, 0)
    });

    let rig = play_from(&track, 0);

    assert_eq!(rig.engine.status().problem(), None);
    assert_eq!(rig.engine.early_end(), None);
}

/// Toca de `start` até o fim.
fn play_from(track: &Track, start: u32) -> Rig {
    let rig = Rig::with(Device::headphones());
    rig.engine.load(track.path()).expect("deveria carregar");
    rig.engine
        .set_start_frame(u64::from(start))
        .expect("a posição cabe na faixa, ou ela não diz quanto dura");
    rig.engine.play().expect("deveria tocar");
    rig.listen_to_end();
    rig
}

/// Pular a faixa no meio também a deixa incompleta, e isso não é problema nenhum. O texto do aviso some na
/// partida seguinte; quem mostra que ele nunca saiu é a sequência.
#[test]
fn faixa_interrompida_pelo_ouvinte_nao_avisa() {
    let long = Track::noise(Spec::stereo24(44_100, LONGER_THAN_THE_RING));
    let short = Track::noise(Spec::stereo24(44_100, 2));
    let mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![long.path().to_string(), short.path().to_string()]);
    player.play().expect("deveria tocar");
    mac.listen(3);

    player.next_track().expect("deveria pular");
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);

    assert_eq!(player.last_problem(), None);
    assert_eq!(player.snapshot().problem_seq, 0);
    assert_eq!(marks(&player), [None, None]);
}

/// O primeiro byte de áudio de um FLAC, depois dos blocos de metadados.
fn first_flac_frame(bytes: &[u8]) -> usize {
    const MAGIC: usize = 4;
    const BLOCK_HEADER: usize = 4;
    const LAST_BLOCK: u8 = 0x80;
    let mut at = MAGIC;
    loop {
        let size = u32::from_be_bytes([0, bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        let last = bytes[at] & LAST_BLOCK != 0;
        at += BLOCK_HEADER + size as usize;
        if last {
            return at;
        }
    }
}

/// Dentro do primeiro ou do último bloco, e não no cabeçalho nem no enchimento dele.
const INSIDE_A_BLOCK: usize = 50;

/// As pontas são os casos extremos: no começo não sai música nenhuma, e no fim falta um bloco só. O
/// decodificador do FLAC diz apenas que a faixa acabou.
#[test]
fn flac_danificado_no_primeiro_bloco_ou_no_ultimo_avisa_e_a_fila_segue() {
    let first: fn(&mut Vec<u8>, usize) = |bytes, _| {
        let at = first_flac_frame(bytes) + INSIDE_A_BLOCK;
        bytes[at] ^= 0x10;
    };
    let last: fn(&mut Vec<u8>, usize) = |bytes, _| {
        let at = bytes.len() - INSIDE_A_BLOCK;
        bytes[at] ^= 0x10;
    };
    for (damage, sounds) in [(first, false), (last, true)] {
        let damaged = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Flac);
        damaged.damage_file(0.0, damage);
        let mac = SimulatedMac::with(Device::headphones());
        warns_and_moves_on(&mac, &damaged, sounds, "a menos");
    }
}

/// O mesmo, com a leitura que falha: o arquivo encolhe depois de aberto, como num disco que se solta.
#[test]
fn leitura_que_falha_na_primeira_vez_ou_na_ultima_avisa_e_a_fila_segue() {
    let first: fn(&mut Vec<u8>, usize) = |bytes, _| {
        let audio = bytes.windows(4).position(|name| name == b"mdat");
        bytes.truncate(audio.expect("o M4A tem um mdat") + INSIDE_A_BLOCK);
    };
    let last: fn(&mut Vec<u8>, usize) = |bytes, _| {
        bytes.truncate(bytes.len() - INSIDE_A_BLOCK);
    };
    for (damage, sounds) in [(first, false), (last, true)] {
        let damaged = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Alac);
        let damaged = Arc::new(damaged);
        let mac = SimulatedMac::with(Device::headphones());
        let opened = Arc::clone(&damaged);
        hal::when_hog_is_taken(move || opened.damage_file(0.0, damage));
        warns_and_moves_on(&mac, &damaged, sounds, "o decodificador falhou");
    }
}

fn warns_and_moves_on(mac: &SimulatedMac, damaged: &Track, sounds: bool, reason: &str) {
    let good = Track::noise(Spec::stereo24(44_100, 2));
    let player = AudioPlayer::new();
    player.append_tracks(vec![damaged.path().to_string(), good.path().to_string()]);
    player.play().expect("a partida não vê o dano");
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);

    let music = damaged.in_stereo(Sample::Float32);
    let sound = without_silence(&mac.heard(), Sample::Float32);
    assert_eq!(!sound.is_empty(), sounds);
    assert!(sound.len() < music.len(), "o dano não chegou à música");
    assert_same(&sound, &music[..sound.len()]);
    let problem = player.last_problem().expect("deveria avisar");
    assert!(problem.contains(reason), "{problem}");
    assert_eq!(marks(&player), [Some(problem), None]);

    let start = mac.heard().len();
    player.advance().expect("deveria seguir para a próxima");
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
    assert_whole(&mac.heard()[start..], &good.in_stereo(Sample::Float32));
}

/// Quem vê o fim da produtora já tem de ver o aviso: é assim que o `--dump` escolhe o código de saída. O
/// intervalo entre os dois é curto, e por isso são várias rodadas.
#[test]
fn quando_a_produtora_acaba_o_aviso_ja_existe() {
    const ROUNDS: usize = 10;
    /// Só para um defeito virar falha em vez de teste travado.
    const PATIENCE: Duration = Duration::from_secs(60);
    let track = Track::noise(Spec::stereo24(44_100, 80)).stored_as(Container::Flac);
    track.damage_file(0.9, FLIP_A_BIT);
    for round in 0..ROUNDS {
        let rig = Rig::with(Device::headphones());
        rig.engine.load(track.path()).expect("deveria carregar");
        let (mut reader, _) = rig.engine.start_offline().expect("deveria partir");
        assert!(!reader.playback().producer_is_done(), "acabou já");

        let mut discarded = vec![0; 1 << 16];
        let started = Instant::now();
        while !reader.playback().producer_is_done() {
            assert!(started.elapsed() < PATIENCE, "a produtora não acabou");
            reader.read(&mut discarded);
        }

        assert!(reader.playback().early_end().is_some(), "rodada {round}");
    }
}

fn marks(player: &AudioPlayer) -> Vec<Option<String>> {
    let mut marks = Vec::new();
    for item in player.queue_items() {
        marks.push(item.failure);
    }
    marks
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

/// Já a que não carregou continua pulada, mesmo que o arquivo volte: quem a tenta de novo é o ouvinte.
#[test]
fn na_volta_seguinte_da_fila_a_faixa_que_nao_carregou_e_pulada() {
    let first = Track::noise(Spec::stereo24(44_100, 2));
    let broken = Track::noise(Spec::stereo24(44_100, 2));
    let whole = broken.stored_as(Container::Wav);
    broken.damage_file(0.0, CUT);
    let last = Track::noise(Spec::stereo24(44_100, 2));
    let mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![
        first.path().to_string(),
        broken.path().to_string(),
        last.path().to_string(),
    ]);
    player.play().expect("deveria tocar");

    for round in 1..=2 {
        mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
        player.advance().expect("deveria avançar");
        assert_eq!(player.snapshot().current_index, Some(2), "volta {round}");
        assert!(player.queue_items()[1].failure.is_some(), "volta {round}");
        broken.overwrite_file_with(&whole);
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

/// Outro app tomou o device: a faixa nem partiu, e nada de novo se sabe dela.
#[test]
fn a_partida_que_o_device_recusa_nao_apaga_a_marca() {
    let track = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Flac);
    track.damage_file(0.5, FLIP_A_BIT);
    let mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);
    player.play().expect("deveria tocar");
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
    let marked = marks(&player);
    assert!(marked[0].is_some());

    hal::take_by_other_app();
    player.play().expect_err("o device é de outro app");

    assert_eq!(marks(&player), marked);
}

/// Escolher a faixa na fila só a carrega: ela ainda não tocou de novo, e o ouvinte precisa saber por que
/// acabou antes. Quem apaga a marca é a partida.
#[test]
fn carregar_a_faixa_curta_nao_apaga_a_marca() {
    let track = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Flac);
    track.damage_file(0.5, FLIP_A_BIT);
    let mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);
    player.play().expect("deveria tocar");
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
    let marked = marks(&player);
    assert!(marked[0].is_some());

    player.select_track(0).expect("deveria carregar");
    assert_eq!(player.snapshot().state, PlayerState::Loaded);
    assert_eq!(marks(&player), marked);

    player.play().expect("deveria tocar de novo");
    assert_eq!(marks(&player), [None]);
}

/// Carregar uma faixa só diz algo sobre ela.
#[test]
fn carregar_uma_faixa_so_mexe_na_marca_dela() {
    let broken = Track::noise(Spec::stereo24(44_100, 2));
    let fixed = Track::noise(Spec::stereo24(44_100, 2));
    let whole = fixed.stored_as(Container::Wav);
    broken.damage_file(0.0, CUT);
    fixed.damage_file(0.0, CUT);
    let _mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![broken.path().to_string(), fixed.path().to_string()]);
    player.select_track(1).expect_err("o arquivo está vazio");
    let marked = marks(&player);
    assert!(marked[0].is_some() && marked[1].is_some());

    fixed.overwrite_file_with(&whole);
    player.select_track(1).expect("deveria carregar");

    assert_eq!(marks(&player), [marked[0].clone(), None]);
}

/// Já a que não toca volta a servir assim que carrega: a fila não pode pulá-la depois.
#[test]
fn carregar_a_faixa_que_nao_tocava_apaga_a_marca() {
    let track = Track::noise(Spec::stereo24(44_100, 2));
    let whole = track.stored_as(Container::Wav);
    track.damage_file(0.0, CUT);
    let _mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);
    assert!(player.queue_items()[0].failure.is_some());
    let version = player.snapshot().queue_version;

    track.overwrite_file_with(&whole);
    player.select_track(0).expect("deveria carregar");

    assert_eq!(player.snapshot().state, PlayerState::Loaded);
    assert_eq!(marks(&player), [None]);
    assert_ne!(player.snapshot().queue_version, version, "a tela relê");
}

/// Sem saída de áudio, a carga nem chega a dizer se a faixa toca.
#[test]
fn a_carga_que_o_device_recusa_nao_apaga_a_marca() {
    let track = Track::noise(Spec::stereo24(44_100, 2));
    let whole = track.stored_as(Container::Wav);
    track.damage_file(0.0, CUT);
    let _mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);
    let marked = marks(&player);
    assert!(marked[0].is_some());

    track.overwrite_file_with(&whole);
    hal::uninstall();
    player.select_track(0).expect_err("não há saída de áudio");

    assert_eq!(marks(&player), marked);
}

/// O arquivo sumiu durante a pausa e voltou. A faixa que retomou toca, e a fila não pode pulá-la depois.
#[test]
fn retomar_da_pausa_apaga_a_marca_de_que_nao_toca() {
    let first = Track::noise(Spec::stereo24(44_100, 2));
    let track = Track::noise(Spec::stereo24(44_100, 40));
    let whole = track.stored_as(Container::Wav);
    let mac = SimulatedMac::with(Device::headphones());
    let player = AudioPlayer::new();
    player.append_tracks(vec![first.path().to_string(), track.path().to_string()]);
    player.select_track(1).expect("deveria carregar");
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
    assert!(player.queue_items()[1].failure.is_some());
    let version = player.snapshot().queue_version;

    track.overwrite_file_with(&whole);
    player.play().expect("deveria retomar");

    assert!(player.snapshot().elapsed_seconds > 0.0, "veio do meio");
    assert_eq!(marks(&player), [None, None]);
    assert_ne!(player.snapshot().queue_version, version, "a tela relê");
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
    player.select_track(0).expect("deveria voltar à primeira");
    player.play().expect("deveria tocar a primeira");
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
    player.advance().expect("deveria avançar");
    assert_eq!(player.snapshot().current_index, Some(1));
    assert_eq!(player.snapshot().state, PlayerState::Playing);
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
