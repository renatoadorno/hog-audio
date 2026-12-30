//! Os comandos do ouvinte no meio da música. O que sai do callback não pode perder nem repetir nada:
//! juntando os pedaços de antes e de depois do comando, tem de dar a faixa.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hog_audio::api::AudioPlayer;
use hog_audio::output_mode::OutputMode;
use hog_audio::transitions::PlayerState;
use hog_audio::tuning::curve::{Curve, CurvePoint};
use hog_audio::tuning::design::DEFAULT_TAPS;

use crate::device::{CallbackFormat, Device, Fault, Sample};
use crate::hal;
use crate::mac::{
    BLOCK, Pace, Rig, SimulatedMac, assert_only_silence_after, assert_same, assert_whole,
    request_late, wait_for_full_ring, without_silence,
};
use crate::track::{Container, Spec, Track};

const FLOAT_FRAME: usize = 8;

#[test]
fn pausar_e_retomar_nao_perde_nem_repete_nada() {
    // 12 s, bem mais do que o teste ouve: enquanto a thread da pausa espera um núcleo, o device continua
    // pedindo música, e tem de sobrar o bastante para encher o ring antes da última pausa.
    let track = Track::noise(Spec::stereo24(96_000, 120));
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
            rig.pause();
            assert_eq!(rig.engine.state(), PlayerState::Paused);
            assert!(hal::running_callback().is_none(), "o device para de pedir");
            assert_eq!(hal::settings().hogged, mode == OutputMode::Exclusive);
            assert_eq!(hal::registered_callbacks(), 1, "a pausa não solta nada");
            let delivered = without_silence(&rig.mac.heard(), Sample::Float32);
            let counted = rig.engine.status().frames_rendered();
            assert_eq!(
                delivered.len() as u64 / FLOAT_FRAME as u64,
                counted,
                "o silêncio da pausa não move o relógio da tela"
            );
            rig.engine.play().expect("deveria retomar");
        }
        rig.listen_to_end();

        let music = track.in_stereo(Sample::Float32);
        assert_same(&without_silence(&rig.mac.heard(), Sample::Float32), &music);
        assert_same(&without_silence(&rig.mac.played(), Sample::Float32), &music);
        assert_eq!(rig.engine.status().underruns(), 0);
    }
}

/// Pausar na última música do ring: o fim já não tem o que tocar, e a faixa acaba ao retomar.
#[test]
fn pausar_no_fim_da_faixa_nao_perde_o_ultimo_trecho() {
    let spec = Spec {
        frames: BLOCK * 3 + 100,
        ..Spec::stereo24(48_000, 0)
    };
    let track = Track::noise(spec);
    let rig = Rig::with(Device::headphones());
    rig.play(&track);
    rig.mac.listen(4);

    rig.pause();
    assert_eq!(rig.engine.state(), PlayerState::Paused);
    let music = track.in_stereo(Sample::Float32);
    assert_only_silence_after(&rig.mac.played(), &music);
    rig.engine.play().expect("deveria retomar");
    rig.listen_to_end();

    assert_same(&without_silence(&rig.mac.heard(), Sample::Float32), &music);
}

/// Um callback atrasado ainda corre com o player pausado. Se levasse música, ela faltaria ao retomar.
#[test]
fn o_callback_atrasado_na_pausa_nao_leva_musica() {
    let track = Track::noise(Spec::stereo24(96_000, 5));
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let rig = Rig::with(Device::headphones());
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.mac.listen(20);
        rig.pause();

        request_late();
        rig.engine.play().expect("deveria retomar");
        rig.listen_to_end();

        assert_same(
            &without_silence(&rig.mac.heard(), Sample::Float32),
            &track.in_stereo(Sample::Float32),
        );
    }
}

/// Os outros testes de pausa giram o device muito mais depressa do que o som, e um prazo curto demais
/// ainda bastaria.
#[test]
fn no_ritmo_de_verdade_a_pausa_espera_o_device_tocar_tudo() {
    const RATE: u32 = 48_000;
    let track = Track::noise(Spec::stereo24(RATE, 10));
    let rig = Rig::with(Device::headphones());
    rig.play(&track);
    rig.mac.listen(20);

    rig.mac
        .listen_in_real_time(RATE, || rig.engine.pause())
        .expect("deveria pausar");

    let delivered = without_silence(&rig.mac.heard(), Sample::Float32);
    assert_same(
        &without_silence(&rig.mac.played(), Sample::Float32),
        &delivered,
    );
}

/// Um device que sumiu, ou que guarda música demais, não pode travar a pausa. E a tela lê o player dez
/// vezes por segundo na thread dela: enquanto a pausa espera, essa leitura não pode esperar junto.
#[test]
fn a_pausa_tem_teto_e_nao_segura_a_tela() {
    const LONGER_THAN_ANY_LIMIT: Duration = Duration::from_secs(10);
    let track = Track::noise(Spec::stereo24(96_000, 10));
    let mac = SimulatedMac::with(Device::headphones().with_faults(&[Fault::LatencyAbsurd]));
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);
    player.play().expect("deveria tocar");
    mac.listen(5);

    let started = Instant::now();
    let paused = AtomicBool::new(false);
    std::thread::scope(|threads| {
        // Daqui em diante ninguém chama o callback: é o device que parou de pedir.
        threads.spawn(|| {
            player.pause().expect("deveria pausar");
            paused.store(true, Ordering::Release);
        });
        while player.try_queue_items().is_some() && !paused.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        let shown = player.snapshot();
        assert!(!paused.load(Ordering::Acquire), "a leitura esperou a pausa");
        assert_eq!(shown.state, PlayerState::Playing);
        while !paused.load(Ordering::Acquire) && started.elapsed() < LONGER_THAN_ANY_LIMIT {
            std::thread::sleep(Duration::from_millis(1));
        }
        if !paused.load(Ordering::Acquire) {
            // Solta a pausa sem teto, para o teste reprovar em vez de travar.
            mac.listen_during(|| {
                while !paused.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
            });
        }
    });

    assert!(started.elapsed() < LONGER_THAN_ANY_LIMIT, "sem teto");
    assert_eq!(player.snapshot().state, PlayerState::Paused);
    assert!(
        hal::running_callback().is_none(),
        "o device para mesmo assim"
    );
}

/// O device parou de pedir, e a pausa desistiu no prazo. Quando ele volta, a música continua do frame
/// seguinte, e não em silêncio.
#[test]
fn a_pausa_que_desistiu_no_prazo_ainda_retoma() {
    let track = Track::noise(Spec::stereo24(96_000, 5));
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let rig = Rig::with(Device::headphones());
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.mac.listen(20);

        pause_with_a_silent_device(&rig);
        assert!(hal::running_callback().is_none(), "o device para");
        rig.engine.play().expect("deveria retomar");
        rig.listen_to_end();

        assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
    }
}

/// Pausa sem ninguém chamar o callback. Passado um limite folgado o device volta a pedir, para uma pausa
/// sem teto reprovar em vez de travar o teste.
fn pause_with_a_silent_device(rig: &Rig) {
    const LONGER_THAN_ANY_LIMIT: Duration = Duration::from_secs(10);
    let paused = AtomicBool::new(false);
    let started = Instant::now();
    let result = std::thread::scope(|threads| {
        threads.spawn(|| {
            while !paused.load(Ordering::Acquire) && started.elapsed() < LONGER_THAN_ANY_LIMIT {
                std::thread::sleep(Duration::from_millis(1));
            }
            rig.mac.listen_during(|| {
                while !paused.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
            });
        });
        let result = rig.engine.pause();
        paused.store(true, Ordering::Release);
        result
    });
    result.expect("deveria pausar");
    assert!(started.elapsed() < LONGER_THAN_ANY_LIMIT, "sem teto");
}

/// O device que não diz quanto guarda recebe uma folga fixa.
#[test]
fn sem_ler_a_latencia_o_player_espera_com_folga() {
    let track = Track::noise(Spec::stereo24(96_000, 3));
    let rig = Rig::with(Device::headphones().with_faults(&[Fault::LatencyUnreadable]));
    rig.play(&track);
    rig.mac.listen(20);
    rig.pause();
    rig.engine.play().expect("deveria retomar");
    rig.listen_to_end();

    let music = track.in_stereo(Sample::Float32);
    assert_same(&without_silence(&rig.mac.played(), Sample::Float32), &music);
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

/// A CLI imprime o relatório depois da partida, com o device já noutro rate e noutro volume.
#[test]
fn o_relatorio_diz_o_rate_e_o_volume_que_o_device_tem_agora() {
    let track = Track::noise(Spec::stereo24(96_000, 2));
    let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
    let now = || {
        let report = rig.engine.device_report().expect("a faixa está carregada");
        (report.nominal_rate, report.volume)
    };

    rig.engine.load(track.path()).expect("deveria carregar");
    assert_eq!(now(), (44_100.0, 0.9));

    rig.engine.play().expect("deveria tocar");
    assert_eq!(now(), (96_000.0, 0.5), "o teto baixou a 50%");
}

/// O formato em que o DAC já está, para ele servir nos dois modos.
fn track_44_16() -> Track {
    Track::noise(Spec {
        bits: 16,
        ..Spec::stereo24(44_100, 2)
    })
}

/// Um DAC sem volume, e um cujo volume só se ajusta no aparelho.
fn dacs_without_a_volume_to_adjust() -> [Device; 2] {
    [
        Device::dac().with_volume(None),
        Device::dac().with_faults(&[Fault::VolumeFixed]),
    ]
}

/// O volume que o device não tem como receber não pode virar condição para a faixa seguinte tocar.
#[test]
fn o_slider_num_device_sem_volume_ajustavel_nao_impede_a_proxima_faixa() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        for device in dacs_without_a_volume_to_adjust() {
            let rig = Rig::with(device);
            rig.engine
                .set_output_mode(mode)
                .expect("parado, a troca só escolhe");
            rig.play(&track);
            let volume = rig.engine.status().volume();

            rig.engine
                .set_volume(0.3)
                .expect_err("o device não tem como obedecer");
            assert_eq!(rig.engine.status().volume(), volume);

            rig.play(&track);
            assert_eq!(rig.engine.state(), PlayerState::Playing);
        }
    }
}

/// Sem o device na mão, o player ainda não sabe que ele não obedece, e guarda o pedido.
#[test]
fn o_slider_mexido_antes_do_play_num_device_sem_volume_ajustavel_e_descartado() {
    let track = track_44_16();
    for loaded_before in [false, true] {
        for device in dacs_without_a_volume_to_adjust() {
            let volume = device.settled().volume;
            let rig = Rig::with(device);
            if loaded_before {
                rig.engine.load(track.path()).expect("deveria carregar");
            }
            rig.engine.set_volume(0.3).expect("deveria guardar");

            rig.play(&track);

            assert_eq!(rig.engine.status().volume(), volume);
            let warning = rig.engine.status().problem().expect("deveria avisar");
            assert!(warning.contains("DAC simulado"), "{warning}");
        }
    }
}

/// Um device que sumiu não responde nada, nem se tem volume. O pedido é do ouvinte, e vale quando ele voltar: sem
/// ele, a faixa sairia mais alta do que o slider mostra.
#[test]
fn o_volume_pedido_sobrevive_ao_device_que_sumiu_antes_do_play() {
    let track = track_44_16();
    let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
    rig.engine.load(track.path()).expect("deveria carregar");
    rig.engine.set_volume(0.1).expect("deveria guardar");
    hal::unplug();
    rig.engine.play().expect_err("o device sumiu");

    hal::plug_back();
    rig.play(&track);

    assert_eq!(hal::settings().volume, Some(0.1));
}

#[test]
fn o_volume_pedido_no_instante_em_que_o_device_some_vale_na_volta() {
    let track = track_44_16();
    let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
    rig.play(&track);
    hal::unplug();
    rig.engine.set_volume(0.1).expect_err("o device sumiu");
    assert!(rig.engine.recover().is_some());

    hal::plug_back();
    rig.play(&track);

    assert_eq!(hal::settings().volume, Some(0.1));
}

/// Aqui a suspeita se confirma, e o device continua com o player. O pedido feito durante ela não chegou a ele.
#[test]
fn o_volume_pedido_sob_suspeita_nao_espera_o_play_depois_do_rate_trocado() {
    let track = track_44_16();
    let rig = Rig::with(Device::headphones().with_volume(Some(0.3)));
    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("parado, a troca só escolhe");
    rig.play(&track);
    hal::change_rate_by_other_app(48_000.0);
    rig.engine.status().set_device_suspect(true);
    rig.engine.set_volume(0.8).expect("deveria guardar");

    assert!(rig.engine.recover().is_some(), "o rate trocado pausa");
    assert_eq!(rig.engine.status().volume(), Some(0.3));

    rig.engine.play().expect("deveria retomar");
    assert_eq!(hal::settings().volume, Some(0.3));
}

#[test]
fn o_volume_que_o_device_recusou_nao_vira_o_pedido_da_proxima_faixa() {
    let track = track_44_16();
    let rig = Rig::with(Device::dac().with_volume(Some(0.4)));
    rig.play(&track);
    rig.engine.set_volume(0.2).expect("deveria baixar");
    hal::while_ignoring_volume(|| {
        rig.engine
            .set_volume(0.9)
            .expect_err("o device não assumiu o pedido");
    });

    rig.play(&track);

    // Os 40% de antes do player voltam entre uma faixa e outra.
    assert_eq!(hal::settings().volume, Some(0.2), "vale o pedido anterior");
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

/// Um FLAC pode não dizer quanto dura. A posição é a do que tocou, e não depende disso.
#[test]
fn sem_duracao_declarada_a_troca_de_modo_continua_do_frame_seguinte() {
    let track = Track::noise(Spec::stereo24(44_100, 40)).stored_as(Container::Flac);
    track.hide_duration();
    let music = track.in_stereo(Sample::Float32);

    let playing = Rig::with(Device::headphones());
    playing.play(&track);
    assert_eq!(playing.engine.status().total_frames(), 0);
    // Duas trocas: a segunda parte de quem já não começou do início.
    for (blocks, mode) in [(20, OutputMode::Shared), (40, OutputMode::Exclusive)] {
        playing.mac.listen(20);
        playing
            .engine
            .set_output_mode(mode)
            .expect("deveria trocar de modo");
        let shown = playing.engine.status().elapsed_seconds();
        let played = f64::from(blocks * BLOCK) / 44_100.0;
        assert!((shown - played).abs() < 1e-6, "a tela mostra {shown} s");
    }
    playing.listen_to_end();
    assert_whole(&playing.mac.heard(), &music);
    drop(playing);

    let paused = Rig::with(Device::headphones());
    paused.play(&track);
    paused.mac.listen(20);
    paused.pause();
    paused
        .engine
        .set_output_mode(OutputMode::Shared)
        .expect("deveria trocar de modo");
    let delivered = without_silence(&paused.mac.heard(), Sample::Float32).len() / FLOAT_FRAME;
    let shown = paused.engine.status().elapsed_seconds() * 44_100.0;
    let delivered = u32::try_from(delivered).expect("são poucos segundos");
    assert!(
        (shown - f64::from(delivered)).abs() < 0.5,
        "saíram {delivered} frames, e a tela mostra o {shown}"
    );
    paused.engine.play().expect("deveria retomar");
    paused.listen_to_end();
    assert_same(
        &without_silence(&paused.mac.heard(), Sample::Float32),
        &music,
    );
}

/// No compartilhado, o Play leva o device de volta ao rate da faixa. A posição é a do que tocou, com ou sem a
/// duração declarada.
#[test]
fn com_o_rate_trocado_na_pausa_o_play_continua_do_frame_seguinte() {
    let declared = Track::noise(Spec::stereo24(44_100, 40)).stored_as(Container::Flac);
    let undeclared = Track::noise(Spec::stereo24(44_100, 40)).stored_as(Container::Flac);
    undeclared.hide_duration();
    for track in [&declared, &undeclared] {
        let rig = Rig::with(Device::headphones());
        rig.engine
            .set_output_mode(OutputMode::Shared)
            .expect("parado, a troca só escolhe");
        rig.play(track);
        rig.mac.listen(20);
        rig.pause();

        hal::change_rate_by_other_app(48_000.0);
        rig.engine.play().expect("deveria retomar");
        assert_eq!(hal::settings().rate, 44_100.0);
        rig.listen_to_end();

        assert_same(
            &without_silence(&rig.mac.heard(), Sample::Float32),
            &track.in_stereo(Sample::Float32),
        );
    }
}

/// O volume começa acima do teto: soltar o device não pode devolver os 90% de antes do hog a quem
/// estava ouvindo em 50% (ADR 0005).
#[test]
fn trocar_de_modo_na_pausa_retoma_do_frame_seguinte_no_mesmo_volume() {
    let track = Track::noise(Spec::stereo24(48_000, 20));
    let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
    rig.play(&track);
    rig.mac.listen(30);
    rig.pause();

    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("deveria trocar de modo");
    assert!(!hal::settings().hogged, "o hog sai na hora");
    assert_eq!(hal::settings().volume, Some(0.5));
    rig.engine.play().expect("deveria retomar");
    assert_eq!(hal::settings().volume, Some(0.5));
    rig.listen_to_end();

    let music = track.in_stereo(Sample::Float32);
    assert_same(&without_silence(&rig.mac.heard(), Sample::Float32), &music);
    assert_same(&without_silence(&rig.mac.played(), Sample::Float32), &music);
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

/// Pausar, escolher outra faixa e apertar Play: nada do que restou da primeira pode sair.
#[test]
fn trocar_de_faixa_na_pausa_toca_a_nova_inteira() {
    let first = Track::noise(Spec::stereo24(44_100, 40));
    let second = Track::noise(Spec::stereo24(96_000, 5));
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let rig = Rig::with(Device::headphones());
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&first);
        rig.mac.listen(20);
        rig.pause();
        // Só vale o que sai daqui em diante: quanto da primeira tocou depende de quando a thread da pausa
        // ganhou um núcleo.
        let heard_before = rig.mac.heard().len();
        let played_before = rig.mac.played().len();

        rig.play(&second);
        assert_eq!(hal::settings().rate, 96_000.0);
        rig.listen_to_end();

        let new = second.in_stereo(Sample::Float32);
        assert_whole(&rig.mac.heard()[heard_before..], &new);
        assert_whole(&rig.mac.played()[played_before..], &new);
    }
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

/// A cauda do filtro sai depois do último frame do arquivo: a posição para nele, senão o decodificador
/// recusaria a partida no modo novo.
#[test]
fn trocar_de_modo_na_cauda_do_filtro_nao_passa_do_fim_da_faixa() {
    let track = Track::noise(Spec::stereo24(44_100, 5));
    let rig = Rig::with(Device::headphones());
    let flat = [20.0, 20_000.0].map(|hz| CurvePoint { hz, db: 0.0 });
    rig.engine
        .set_tuning(Some(Curve::from_points(flat.to_vec()).expect("curva")));
    rig.play(&track);
    rig.mac.listen(track.spec.frames / BLOCK + 3);

    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("deveria trocar de modo");

    let status = rig.engine.status();
    assert_eq!(status.elapsed_seconds(), status.total_seconds());
    rig.listen_to_end();
}

#[test]
fn sem_duracao_declarada_tambem_se_comeca_no_meio() {
    const START: u32 = 10_001;
    let track = Track::noise(Spec::stereo24(44_100, 5)).stored_as(Container::Flac);
    track.hide_duration();
    let rig = Rig::with(Device::headphones());
    rig.engine.load(track.path()).expect("deveria carregar");

    rig.engine
        .set_start_frame(u64::from(START))
        .expect("não há fim para passar dele");
    rig.engine.play().expect("deveria tocar");
    rig.listen_to_end();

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

/// O silêncio da falha não é música: contá-lo na posição pularia, na troca de modo, um pedaço da faixa.
#[test]
fn sem_duracao_declarada_o_silencio_do_underrun_nao_conta_na_posicao() {
    let track = Track::noise(Spec::stereo24(44_100, 40)).stored_as(Container::Flac);
    track.hide_duration();
    let rig = Rig::with(Device::headphones());
    rig.play(&track);

    let whole_frames = u32::try_from(wait_for_full_ring() / FLOAT_FRAME).expect("são poucos MB");
    rig.mac.request(whole_frames + 100, Pace::Now);
    assert_eq!(rig.engine.status().underruns(), 1);
    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("deveria trocar de modo");
    rig.listen_to_end();

    assert_same(
        &without_silence(&rig.mac.heard(), Sample::Float32),
        &track.in_stereo(Sample::Float32),
    );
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
    let mut sounding = 0;
    for (at, frame) in tail.chunks(FLOAT_FRAME).enumerate() {
        if frame.iter().any(|&byte| byte != 0) {
            sounding = at + 1;
        }
    }
    // Depois da cauda vem o silêncio que a empurra para fora do device, e ele não conta.
    assert_eq!(sounding, DEFAULT_TAPS - 1, "a cauda foi cortada");
}
