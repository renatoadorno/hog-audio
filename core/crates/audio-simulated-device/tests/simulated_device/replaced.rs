//! O arquivo que muda no disco com a faixa já carregada: quem manda é o que a partida reabre.

use std::sync::Arc;

use audio_domain::output_mode::OutputMode;
use audio_domain::transitions::PlayerState;
use hog_audio::api::{AudioPlayer, PlayerError};

use crate::device::{BLOCK, CallbackFormat, Device, Sample};
use crate::hal;
use crate::mac::{Rig, SimulatedMac, assert_whole};
use crate::track::{Container, Spec, Track};

const FLOAT_FRAME: usize = 8;

fn cd_track() -> Track {
    Track::noise(Spec {
        bits: 16,
        ..Spec::stereo24(44_100, 5)
    })
}

fn player_with(track: &Track) -> Arc<AudioPlayer> {
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);
    player
}

/// O que a linha técnica mostra da faixa.
fn shown(player: &AudioPlayer) -> (f64, Option<u32>) {
    let track = player.loaded_track().expect("há uma faixa carregada");
    (track.sample_rate, track.bit_depth)
}

fn listen_to_end(mac: &SimulatedMac, player: &AudioPlayer) {
    mac.listen_until(|| player.snapshot().state == PlayerState::Finished);
}

/// Com a negociação da carga, o decodificador converteria o rate da faixa nova sem avisar ninguém.
#[test]
fn o_arquivo_trocado_antes_do_play_toca_no_formato_novo() {
    let track = cd_track();
    let new = Track::noise(Spec::stereo24(96_000, 5));
    let mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&track);

    track.overwrite_file_with(&new);
    assert_eq!(shown(&player), (44_100.0, Some(16)));
    player.play().expect("deveria tocar");

    assert_eq!(hal::settings().rate, 96_000.0);
    assert_eq!(shown(&player), (96_000.0, Some(24)));
    listen_to_end(&mac, &player);
    assert_whole(&mac.heard(), &new.in_stereo(Sample::Float32));
}

/// Com a duração ou o rate do arquivo da carga, o relógio andaria noutro passo e pararia antes da música.
#[test]
fn o_relogio_da_tela_e_o_do_arquivo_novo() {
    const PLAYED: u32 = 10;
    let track = cd_track();
    let new = Track::noise(Spec::stereo24(96_000, 10));
    let mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&track);

    track.overwrite_file_with(&new);
    player.play().expect("deveria tocar");
    mac.listen(PLAYED);

    let clock = player.snapshot();
    let elapsed = f64::from(PLAYED * BLOCK) / 96_000.0;
    let total = f64::from(new.spec.frames) / 96_000.0;
    assert!(
        (clock.elapsed_seconds - elapsed).abs() < 1e-6,
        "a tela mostra {} s",
        clock.elapsed_seconds
    );
    assert!(
        (clock.total_seconds - total).abs() < 1e-6,
        "a tela mostra {} s de duração",
        clock.total_seconds
    );
}

/// O fone só tem float32, e nele não se vê qual formato físico a partida escolheu. Aqui o rate é o mesmo, e o
/// formato da carga cortaria a faixa nova para 16 bits.
#[test]
fn num_dac_inteiro_o_arquivo_trocado_toca_na_resolucao_nova() {
    let track = cd_track();
    let new = Track::noise(Spec::stereo24(44_100, 5));
    let dac = Device::dac().with_callback_format(CallbackFormat::SameAsPhysical);
    let mac = SimulatedMac::with(dac);
    let player = player_with(&track);

    track.overwrite_file_with(&new);
    player.play().expect("deveria tocar");

    assert_eq!(hal::settings().physical.sample, Sample::Int24);
    assert_eq!(shown(&player), (44_100.0, Some(24)));
    listen_to_end(&mac, &player);
    assert_whole(&mac.heard(), &new.in_stereo(Sample::Int24));
}

#[test]
fn o_arquivo_trocado_depois_do_fim_toca_de_novo_no_formato_novo() {
    let track = cd_track();
    let new = Track::noise(Spec::stereo24(96_000, 5));
    let mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&track);
    player.play().expect("deveria tocar");
    listen_to_end(&mac, &player);
    let start = mac.heard().len();

    track.overwrite_file_with(&new);
    player.play().expect("deveria tocar de novo");

    assert_eq!(hal::settings().rate, 96_000.0);
    assert_eq!(shown(&player), (96_000.0, Some(24)));
    listen_to_end(&mac, &player);
    assert_whole(&mac.heard()[start..], &new.in_stereo(Sample::Float32));
}

#[test]
fn o_arquivo_trocado_antes_da_troca_de_modo_continua_no_formato_novo() {
    const PLAYED: u32 = 10;
    let track = cd_track();
    let new = Track::noise(Spec::stereo24(96_000, 5));
    let mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&track);
    player.play().expect("deveria tocar");
    mac.listen(PLAYED);
    let start = mac.heard().len();

    track.overwrite_file_with(&new);
    player
        .set_output_mode(OutputMode::Shared)
        .expect("deveria trocar de modo");

    assert_eq!(hal::settings().rate, 96_000.0);
    assert_eq!(shown(&player), (96_000.0, Some(24)));
    listen_to_end(&mac, &player);
    let from = (PLAYED * BLOCK) as usize * FLOAT_FRAME;
    assert_whole(
        &mac.heard()[start..],
        &new.in_stereo(Sample::Float32)[from..],
    );
}

/// A posição guardada não existe no arquivo novo. O texto diz o que fazer, e fazê-lo resolve.
#[test]
fn a_faixa_pausada_que_encurtou_no_disco_toca_depois_de_escolhida_de_novo() {
    let track = Track::noise(Spec::stereo24(44_100, 10));
    let short = Track::noise(Spec::stereo24(44_100, 2));
    let mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&track);
    player.play().expect("deveria tocar");
    mac.listen(short.spec.frames / BLOCK + 2);
    mac.listen_during(|| player.pause())
        .expect("deveria pausar");
    player
        .set_output_mode(OutputMode::Shared)
        .expect("pausado, a troca só solta o device");

    track.overwrite_file_with(&short);
    let writes = hal::writes();
    let error = player.play().expect_err("a posição passou do fim");

    let PlayerError::Load { message } = error else {
        panic!("a recusa é da faixa: {error:?}");
    };
    assert!(message.contains("escolha a faixa de novo"), "{message}");
    assert_eq!(player.queue_items()[0].failure, Some(message));
    assert_eq!(hal::writes(), writes, "o device nem foi tocado");

    let start = mac.heard().len();
    player.select_track(0).expect("deveria carregar");
    player.play().expect("deveria tocar do início");
    listen_to_end(&mac, &player);
    assert_whole(&mac.heard()[start..], &short.in_stereo(Sample::Float32));
    assert_eq!(player.queue_items()[0].failure, None);
}

/// Sem a duração do arquivo novo, a partida não tem como saber que ele acaba antes da posição. O ouvinte fica
/// sabendo quando não sai nada.
#[test]
fn o_arquivo_trocado_por_um_curto_e_sem_duracao_avisa_na_troca_de_modo() {
    let track = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Flac);
    let short = Track::noise(Spec::stereo24(44_100, 2)).stored_as(Container::Flac);
    short.hide_duration();
    let mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&track);
    player.play().expect("deveria tocar");
    mac.listen(short.spec.frames / BLOCK + 2);

    track.overwrite_file_with(&short);
    player
        .set_output_mode(OutputMode::Shared)
        .expect("deveria trocar de modo");
    listen_to_end(&mac, &player);

    let problem = player.last_problem().expect("deveria avisar");
    assert!(problem.contains(track.file_name()), "{problem}");
    assert_eq!(player.queue_items()[0].failure, Some(problem));
}

/// O device não mudou, e por isso a recusa é da faixa: ela fica marcada, como a que não carregou.
#[test]
fn o_arquivo_trocado_por_um_que_o_device_recusa_nao_toca_e_fica_marcado() {
    let track = cd_track();
    let new = Track::noise(Spec::stereo24(192_000, 5));
    let _mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&track);

    track.overwrite_file_with(&new);
    let error = player.play().expect_err("o fone não toca 192 kHz");

    let PlayerError::Load { message } = error else {
        panic!("a recusa é da faixa: {error:?}");
    };
    assert!(message.contains("192000 Hz"), "{message}");
    assert_eq!(player.queue_items()[0].failure, Some(message));
    assert_eq!(hal::writes(), [], "o device nem foi tocado");
}

/// O contrário: o arquivo é o mesmo, e quem mudou foi a saída. A faixa toca noutro device, e a fila não pode
/// pulá-la.
#[test]
fn a_saida_nova_que_recusa_a_faixa_nao_a_marca() {
    let track = cd_track();
    let mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&track);
    player.play().expect("deveria tocar");
    mac.listen(1);

    hal::take_by_other_app();
    assert!(
        player.recover().expect("deveria responder"),
        "o fone se foi"
    );
    let error = player.play().expect_err("as caixas só tocam 48 kHz");

    let PlayerError::Device { message } = error else {
        panic!("a recusa é do device: {error:?}");
    };
    assert!(message.contains("44100 Hz"), "{message}");
    assert_eq!(player.queue_items()[0].failure, None);
}

/// A recusa é daquela saída. Se o player a guardasse, o Play seguinte insistiria nela com o fone de volta, e
/// ainda marcaria a faixa.
#[test]
fn a_saida_que_recusou_a_faixa_nao_e_a_do_play_seguinte() {
    let track = cd_track();
    let mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&track);
    player.play().expect("deveria tocar");
    mac.listen(1);
    hal::take_by_other_app();
    player.recover().expect("deveria responder");
    player.play().expect_err("as caixas só tocam 48 kHz");
    let start = mac.heard().len();

    hal::give_back_by_other_app();
    player.play().expect("o fone voltou");

    assert!(hal::settings().hogged, "tocou noutro device");
    listen_to_end(&mac, &player);
    assert_whole(&mac.heard()[start..], &track.in_stereo(Sample::Float32));
    assert_eq!(player.queue_items()[0].failure, None);
}

/// É o que a CLI imprime depois da partida: o arquivo que ela abriu e o formato que negociou, e não os da
/// carga.
#[test]
fn o_relatorio_diz_o_que_a_partida_abriu_e_negociou() {
    let track = cd_track();
    let new = Track::noise(Spec::stereo24(96_000, 5));
    let rig = Rig::with(Device::dac());
    let report = || {
        let track = rig.engine.loaded_track().expect("há uma faixa carregada");
        let device = rig.engine.device_report().expect("houve negociação");
        let file = (track.sample_rate, track.bit_depth);
        let negotiated = device.negotiated;
        (file, (negotiated.mSampleRate, negotiated.mBitsPerChannel))
    };
    rig.engine.load(track.path()).expect("deveria carregar");
    assert_eq!(report(), ((44_100.0, Some(16)), (44_100.0, 16)));

    track.overwrite_file_with(&new);
    rig.engine.play().expect("deveria tocar");

    assert_eq!(report(), ((96_000.0, Some(24)), (96_000.0, 24)));
}

/// Pular para outra faixa abre o arquivo dela, solta o device e só então o reabre para tocar.
#[test]
fn o_arquivo_trocado_no_meio_da_navegacao_volta_com_o_formato_novo() {
    let first = cd_track();
    let second = Arc::new(cd_track());
    let new = Track::noise(Spec::stereo24(96_000, 5));
    let mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&first);
    player.append_tracks(vec![second.path().to_string()]);
    player.play().expect("deveria tocar");
    mac.listen(1);

    let replaced = Arc::clone(&second);
    hal::when_hog_is_released(move || replaced.overwrite_file_with(&new));
    let track = player.next_track().expect("deveria pular");

    assert_eq!(hal::settings().rate, 96_000.0);
    assert_eq!((track.sample_rate, track.bit_depth), (96_000.0, Some(24)));
}

/// Outro app tomou o device na hora de pular: a faixa nova já está na tela, e o formato da anterior não é o
/// dela.
#[test]
fn a_faixa_que_perdeu_o_device_na_carga_nao_mostra_o_formato_da_anterior() {
    let first = cd_track();
    let second = Track::noise(Spec::stereo24(96_000, 5));
    let mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&first);
    player.append_tracks(vec![second.path().to_string()]);
    player.play().expect("deveria tocar");
    mac.listen(1);

    hal::take_by_other_app();
    player.next_track().expect_err("o device é de outro app");

    assert_eq!(player.snapshot().current_index, Some(1));
    assert!(player.loaded_track().is_none());
}

#[test]
fn sem_faixa_carregada_nao_ha_formato() {
    let track = cd_track();
    let _mac = SimulatedMac::with(Device::headphones());
    let player = player_with(&track);
    assert!(player.loaded_track().is_some());

    player.clear_queue().expect("deveria limpar a fila");

    assert!(player.loaded_track().is_none());
}
