//! O volume que o ouvinte pediu e o device de agora: quando o pedido vale, espera ou é esquecido (ADR 0008).

use audio_domain::output_mode::OutputMode;
use audio_domain::transitions::PlayerState;

use crate::device::{Device, Fault, Settings};
use crate::hal;
use crate::mac::Rig;
use crate::track::{Spec, Track};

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

/// O volume que o player só leu do device também espera a próxima partida, mas ninguém o pediu: se ele não serve,
/// não há o que avisar.
#[test]
fn sem_ninguem_mexer_no_slider_nao_ha_aviso_de_volume() {
    let track = track_44_16();
    let turned = Rig::with(Device::dac().with_faults(&[Fault::VolumeFixed]));
    turned.play(&track);
    hal::turn_volume(0.6, false);
    turned.engine.poll_finished();
    turned.play(&track);
    assert_eq!(turned.engine.status().problem(), None, "o botão do DAC");
    drop(turned);

    let switched = Rig::with(Device::dac().with_faults(&[Fault::VolumeFixed]));
    switched.play(&track);
    switched
        .engine
        .set_output_mode(OutputMode::Shared)
        .expect("deveria trocar de modo");
    assert_eq!(switched.engine.status().problem(), None, "a troca de modo");
    drop(switched);

    let moved = Rig::with(Device::headphones().with_volume(Some(0.3)));
    moved.play(&track);
    hal::turn_volume(0.2, false);
    moved.engine.poll_finished();
    moved.engine.shutdown().expect("deveria soltar");
    hal::switch_output_to(Device::dac().with_volume(Some(0.9)));
    moved.play(&track);
    assert_eq!(moved.engine.status().problem(), None, "a troca de saída");
    assert_eq!(hal::settings().volume, Some(0.5), "o teto continua valendo");
}

/// Quem pediu o volume noutra saída fica sabendo que ele não vale nesta.
#[test]
fn o_volume_pedido_noutra_saida_volta_ao_teto_com_aviso() {
    let track = track_44_16();
    let rig = Rig::with(Device::headphones().with_volume(Some(0.3)));
    rig.play(&track);
    rig.engine.set_volume(0.8).expect("deveria subir");
    rig.engine.shutdown().expect("deveria soltar");
    hal::switch_output_to(Device::dac().with_volume(Some(0.9)));

    rig.play(&track);

    assert_eq!(hal::settings().volume, Some(0.5));
    assert_eq!(rig.engine.status().volume(), Some(0.5));
    let warning = rig.engine.status().problem().expect("deveria avisar");
    assert!(warning.contains("voltou ao teto de 50%"), "{warning}");
}

/// O DAC sem volume não põe nada no lugar do que o slider mostrava. De volta ao fone, a faixa parte no que foi pedido
/// nele. O DAC que só se ajusta no aparelho mostra o volume dele, e o pedido do fone subiria escondido.
#[test]
fn depois_de_uma_faixa_num_dac_o_fone_parte_no_que_a_tela_mostrou_por_ultimo() {
    let track = track_44_16();
    let without_volume = Device::dac().with_volume(None);
    let fixed = Device::dac()
        .with_volume(Some(0.4))
        .with_faults(&[Fault::VolumeFixed]);
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        for (dac, requested, starts_at) in [
            (&without_volume, 0.1, 0.1),
            (&without_volume, 0.9, 0.9),
            (&fixed, 0.9, 0.3),
        ] {
            let rig = Rig::with(Device::headphones().with_volume(Some(0.3)));
            rig.play(&track);
            rig.engine
                .set_volume(requested)
                .expect("deveria mudar o volume");
            rig.engine.shutdown().expect("deveria soltar");

            rig.engine
                .set_output_mode(mode)
                .expect("parado, a troca só escolhe");
            hal::switch_output_to(dac.clone());
            for _ in 0..2 {
                rig.play(&track);
                assert_eq!(rig.engine.status().problem(), None, "ninguém pediu aqui");
            }
            rig.engine.shutdown().expect("deveria soltar");
            hal::switch_output_back();
            rig.play(&track);

            let case = format!("{mode:?}, {requested} no fone");
            assert_eq!(hal::settings().volume, Some(starts_at), "{case}");
            assert_eq!(rig.engine.status().volume(), Some(starts_at), "{case}");
        }
    }
}

/// O pedido que não serve a esta saída só é esquecido quando uma faixa toca nela. Recusada no último passo antes do
/// som, a partida não tocou nada, e o ouvinte volta à saída em que pediu 10%.
#[test]
fn a_partida_recusada_noutra_saida_nao_apaga_o_pedido() {
    let track = track_44_16();
    let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
    rig.play(&track);
    rig.engine.set_volume(0.1).expect("deveria baixar");
    rig.engine.shutdown().expect("deveria soltar");

    hal::switch_output_to(Device::dac().with_volume(Some(0.9)));
    rig.engine.load(track.path()).expect("deveria carregar");
    hal::when_volume_is_checked(hal::lose_hog);
    let error = rig.engine.play().expect_err("o hog se perdeu");
    assert!(error.contains("o device saiu do modo exclusivo"), "{error}");
    let shown = rig.engine.status().volume();

    hal::switch_output_back();
    rig.play(&track);

    assert_eq!(hal::settings().volume, shown, "não é o da tela");
    assert_eq!(shown, Some(0.1));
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

/// Entre o device sumir e o player ver, o slider ainda mexe. O que ele pediu ali vale na volta, e por isso tem de
/// aparecer: com a tela de volta aos 30%, a faixa partiria em 90% sem ninguém esperar.
#[test]
fn o_volume_pedido_no_instante_em_que_o_device_some_aparece_e_vale_na_volta() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        for requested in [0.1, 0.9] {
            let rig = Rig::with(Device::headphones().with_volume(Some(0.3)));
            rig.engine
                .set_output_mode(mode)
                .expect("parado, a troca só escolhe");
            rig.play(&track);
            hal::unplug();
            rig.engine
                .set_volume(requested)
                .expect_err("o device sumiu");
            let shown = rig.engine.status().volume();
            assert!(rig.engine.recover().is_some());
            assert_eq!(rig.engine.status().volume(), shown, "a perda não o muda");

            hal::plug_back();
            rig.play(&track);

            assert_eq!(hal::settings().volume, shown, "{mode:?}: não é o da tela");
            assert_eq!(shown, Some(requested));
        }
    }
}

/// O device deixou de responder por um instante e continua do player. Ninguém o ouviu subir, e a faixa seguinte não
/// pode partir acima do que a tela mostra.
#[test]
fn o_volume_pedido_ao_device_que_so_piscou_nao_sobe_escondido_na_proxima_faixa() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.3)));
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        hal::while_not_answering(|| {
            rig.engine
                .set_volume(0.9)
                .expect_err("o device não responde");
        });
        rig.engine.status().set_device_suspect(true);
        assert_eq!(rig.engine.recover(), None, "o device continua do player");
        let shown = rig.engine.status().volume();

        rig.play(&track);

        assert_eq!(hal::settings().volume, shown, "{mode:?}");
        assert_eq!(shown, Some(0.3), "a tela volta ao volume do device");
    }
}

/// O device deixou de responder por um instante, com a faixa tocando, e nada o pôs sob suspeita. A tela não pode ficar
/// nos 10% pedidos, com o som em 45%, até o fim da faixa.
#[test]
fn o_device_que_pisca_com_a_faixa_tocando_devolve_a_tela_ao_volume_dele() {
    let track = track_44_16();
    let poll_like_the_app = |rig: &Rig| {
        rig.engine.poll_finished();
        if rig.engine.status().device_suspect() {
            rig.engine.recover();
        }
    };
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        for requested in [0.1, 0.9] {
            let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
            rig.engine
                .set_output_mode(mode)
                .expect("parado, a troca só escolhe");
            rig.play(&track);
            poll_like_the_app(&rig);
            hal::while_not_answering(|| {
                rig.engine
                    .set_volume(requested)
                    .expect_err("o device não responde");
                poll_like_the_app(&rig);
            });

            poll_like_the_app(&rig);

            let case = format!("{mode:?}, slider em {requested}");
            assert_eq!(rig.engine.state(), PlayerState::Playing, "{case}");
            assert_eq!(rig.engine.status().volume(), Some(0.45), "{case}");
            rig.play(&track);
            assert_eq!(hal::settings().volume, Some(0.45), "{case}");
            assert_eq!(rig.engine.status().volume(), Some(0.45), "{case}");
        }
    }
}

/// O device continua do player, mas não diz o volume nem no fim da suspeita nem no poll seguinte. Quando ele volta a
/// dizer, não avisa, e o poll ainda tem de procurar.
#[test]
fn o_poll_nao_desiste_do_pedido_que_espera_depois_de_uma_leitura_que_falhou() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.engine.status().set_device_suspect(true);
        rig.engine.set_volume(0.1).expect("deveria guardar");
        hal::lose_volume(Fault::VolumeUnreadable);
        assert_eq!(rig.engine.recover(), None, "o device continua do player");
        rig.engine.poll_finished();
        assert_eq!(rig.engine.status().volume(), Some(0.1), "{mode:?}");
        hal::recover_volume(Fault::VolumeUnreadable);

        rig.engine.poll_finished();

        assert_eq!(rig.engine.status().volume(), Some(0.45), "{mode:?}");
    }
}

/// O pedido espera, e o device deixa de ser do player sem o aviso ter chegado ainda. O volume que está lá é de quem mexeu
/// nele: se o poll o adotasse, a faixa seguinte partiria em 90%, acima do teto e dos 10% pedidos.
#[test]
fn enquanto_o_pedido_espera_o_poll_nao_adota_o_volume_de_um_device_perdido() {
    let track = track_44_16();
    let rig = Rig::with(Device::headphones().with_volume(Some(0.3)));
    rig.play(&track);
    rig.engine.poll_finished();
    hal::while_not_answering(|| {
        rig.engine
            .set_volume(0.1)
            .expect_err("o device não responde");
    });
    hal::adjust_by_hand(Settings {
        hogged: false,
        volume: Some(0.9),
        ..hal::settings()
    });

    rig.engine.poll_finished();

    assert_eq!(rig.engine.status().volume(), Some(0.1), "o pedido espera");
    rig.engine.status().set_device_suspect(true);
    assert!(rig.engine.recover().is_some(), "o hog se perdeu");
    rig.play(&track);
    assert_eq!(hal::settings().volume, Some(0.1));
    assert_eq!(rig.engine.status().volume(), Some(0.1));
}

/// O device que tinha volume e deixa de responder no meio da aquisição não é um device sem volume: ninguém sabe em
/// quanto a faixa sairia. Com pedido, ele não seria cumprido; sem pedido, no exclusivo, o teto não agiria.
#[test]
fn o_volume_que_deixa_de_responder_na_aquisicao_recusa_a_partida() {
    let track = Track::noise(Spec::stereo24(96_000, 2));
    let losses = [
        Fault::VolumeFixed,
        Fault::VolumeGone,
        Fault::VolumeUnreadable,
    ];
    for (mode, requested, starts_at) in [
        (OutputMode::Exclusive, Some(0.1), 0.1),
        (OutputMode::Shared, Some(0.1), 0.1),
        (OutputMode::Exclusive, None, 0.5),
    ] {
        for loss in losses {
            let case = format!("{mode:?}, pedido {requested:?}, {loss:?}");
            let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
            rig.engine
                .set_output_mode(mode)
                .expect("parado, a troca só escolhe");
            rig.engine.load(track.path()).expect("deveria carregar");
            if let Some(requested) = requested {
                rig.engine.set_volume(requested).expect("deveria guardar");
            }
            hal::when_rate_is_changed(96_000.0, move || hal::lose_volume(loss));
            let shown = rig.engine.status().volume();

            let error = rig.engine.play().expect_err(&case);

            assert!(error.contains("volume"), "{case}: {error}");
            assert!(!hal::writes().contains(&hal::Write::Start), "{case}");
            assert_eq!(rig.engine.status().volume(), shown, "{case}");

            hal::recover_volume(loss);
            rig.engine.play().expect("o volume voltou a responder");
            assert_eq!(hal::settings().volume, Some(starts_at), "{case}");
            assert_eq!(rig.engine.status().volume(), Some(starts_at), "{case}");
        }
    }
}

/// Entre a carga e o Play, o volume do Mac pode subir. O teto age sobre o de agora, mesmo num device que não diz os
/// decibéis, e a tela mostra o volume em que a faixa parte.
#[test]
fn sem_decibeis_o_teto_e_a_tela_usam_o_volume_de_agora() {
    let track = track_44_16();
    for (mode, starts_at) in [(OutputMode::Exclusive, 0.5), (OutputMode::Shared, 0.9)] {
        let device = Device::headphones()
            .with_volume(Some(0.3))
            .with_faults(&[Fault::DecibelsUnreadable]);
        let rig = Rig::with(device);
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.engine.load(track.path()).expect("deveria carregar");
        hal::turn_volume(0.9, false);

        rig.engine.play().expect("deveria tocar");

        assert_eq!(hal::settings().volume, Some(starts_at), "{mode:?}");
        assert_eq!(rig.engine.status().volume(), Some(starts_at), "{mode:?}");
    }
}

/// Preparar o primeiro trecho leva tempo, e o volume pode subir no meio dele. O teto vale para o começo do som.
#[test]
fn o_volume_que_sobe_enquanto_a_faixa_se_prepara_ainda_encontra_o_teto() {
    let track = Track::noise(Spec::stereo24(96_000, 2));
    for (mode, starts_at) in [(OutputMode::Exclusive, 0.5), (OutputMode::Shared, 0.9)] {
        let device = Device::headphones()
            .with_volume(Some(0.3))
            .with_faults(&[Fault::ListenersRefused]);
        let rig = Rig::with(device);
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.engine.load(track.path()).expect("deveria carregar");
        hal::when_volume_is_settled(|| hal::turn_volume(0.9, false));

        rig.engine.play().expect("deveria tocar");

        assert_eq!(hal::settings().volume, Some(starts_at), "{mode:?}");
        assert_eq!(rig.engine.status().volume(), Some(starts_at), "{mode:?}");
    }
}

/// Soltar o device devolve o volume de antes do player, que o teto tinha baixado. A tela continua em 50%, e no
/// compartilhado não há teto: a faixa partiria em 90%.
#[test]
fn trocar_de_modo_entre_as_faixas_nao_desfaz_o_teto() {
    let track = track_44_16();
    let load: fn(&Rig, &Track) = |rig, track| {
        rig.engine.load(track.path()).expect("deveria carregar");
    };
    let close: fn(&Rig, &Track) = |rig, _| rig.engine.shutdown().expect("deveria soltar");
    for (case, release) in [("carga", load), ("fila limpa", close)] {
        for (before, now, starts_at) in [(0.9, 0.9, 0.5), (0.9, 0.2, 0.2), (0.3, 0.45, 0.45)] {
            let rig = Rig::with(Device::headphones().with_volume(Some(before)));
            rig.play(&track);
            release(&rig, &track);
            assert_eq!(hal::settings().volume, Some(before), "{case}: devolvido");
            // O ouvinte mexe, ou não, com nada tocando.
            hal::turn_volume(now, false);

            rig.engine
                .set_output_mode(OutputMode::Shared)
                .expect("parado, a troca só escolhe");
            rig.play(&track);

            let case = format!("{case}: {before} antes do player, {now} agora");
            assert_eq!(hal::settings().volume, Some(starts_at), "{case}");
            assert_eq!(rig.engine.status().volume(), Some(starts_at), "{case}");
        }
    }
}

/// Os outros caminhos em que soltar o device desfaz o teto: o formato trocado por fora, a volta atrasada de quem não
/// disse o dono, e uma faixa noutra saída no meio.
#[test]
fn o_volume_que_o_teto_segurava_vale_por_qualquer_caminho_ate_o_compartilhado() {
    let track = track_44_16();
    let format_changed: fn(&Rig, &Track) = |rig, _| {
        hal::change_rate_by_other_app(48_000.0);
        rig.engine.status().set_device_suspect(true);
        assert!(rig.engine.recover().is_some(), "o formato mudou");
    };
    let returned_late: fn(&Rig, &Track) = |rig, _| {
        hal::hide_hog_owner();
        rig.engine
            .shutdown()
            .expect_err("o device continua com o player");
        hal::show_hog_owner();
    };
    let elsewhere: fn(&Rig, &Track) = |rig, track| {
        rig.engine.shutdown().expect("deveria soltar");
        hal::switch_output_to(Device::dac().with_volume(None));
        rig.play(track);
        rig.engine.shutdown().expect("deveria soltar");
        hal::switch_output_back();
    };
    for (case, release) in [
        ("formato trocado", format_changed),
        ("volta atrasada", returned_late),
        ("outra saída", elsewhere),
    ] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
        rig.play(&track);
        assert_eq!(hal::settings().volume, Some(0.5), "{case}: o teto");
        release(&rig, &track);

        rig.engine
            .set_output_mode(OutputMode::Shared)
            .expect("parado, a troca só escolhe");
        rig.play(&track);

        assert_eq!(hal::settings().volume, Some(0.5), "{case}");
        assert_eq!(rig.engine.status().volume(), Some(0.5), "{case}");
    }
}

/// Cada saída tem o seu: o teto que segurou o DAC, ou o que o slider pediu nele, não apaga o que segurou o fone.
#[test]
fn o_volume_que_o_teto_segurava_no_fone_sobrevive_a_um_dac_com_volume() {
    let track = track_44_16();
    for slider_on_dac in [None, Some(0.2)] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
        rig.play(&track);
        rig.engine.shutdown().expect("deveria soltar");
        hal::switch_output_to(Device::dac().with_volume(Some(0.9)));
        rig.play(&track);
        if let Some(slider) = slider_on_dac {
            rig.engine.set_volume(slider).expect("deveria baixar");
        }
        rig.engine.shutdown().expect("deveria soltar");
        hal::switch_output_back();

        rig.engine
            .set_output_mode(OutputMode::Shared)
            .expect("parado, a troca só escolhe");
        rig.play(&track);

        assert_eq!(hal::settings().volume, Some(0.5), "{slider_on_dac:?}");
    }
}

/// O volume que o teto segurava também é uma promessa: sem ler o do device, a faixa poderia partir em 90%.
#[test]
fn sem_ler_o_volume_o_compartilhado_nao_parte_acima_do_que_o_teto_segurava() {
    let track = track_44_16();
    let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
    rig.play(&track);
    rig.engine.load(track.path()).expect("deveria carregar");
    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("parado, a troca só escolhe");
    hal::lose_volume(Fault::VolumeUnreadable);

    rig.engine.play().expect_err("não se sabe o volume");
    hal::recover_volume(Fault::VolumeUnreadable);
    rig.engine.play().expect("o volume voltou");

    assert_eq!(hal::settings().volume, Some(0.5));
}

/// O volume mudou na pausa sem o device avisar. A troca de modo o leva, e a tela passa a mostrá-lo antes do Play.
#[test]
fn a_troca_de_modo_na_pausa_mostra_o_volume_que_leva() {
    let track = track_44_16();
    for (from, to) in [
        (OutputMode::Exclusive, OutputMode::Shared),
        (OutputMode::Shared, OutputMode::Exclusive),
    ] {
        let device = Device::headphones()
            .with_volume(Some(0.3))
            .with_faults(&[Fault::ListenersRefused]);
        let rig = Rig::with(device);
        rig.engine
            .set_output_mode(from)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.pause();
        hal::turn_volume(0.9, false);

        rig.engine
            .set_output_mode(to)
            .expect("pausado, a troca só solta");
        let shown = rig.engine.status().volume();
        rig.engine.play().expect("deveria tocar");

        assert_eq!(hal::settings().volume, shown, "de {from:?} para {to:?}");
        assert_eq!(shown, Some(0.9));
    }
}

/// O slider pediu o volume em que o device já estava. Não falta chegar nada, e o que mudar depois vale.
#[test]
fn o_pedido_igual_ao_volume_do_device_nao_fica_a_espera() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let device = Device::headphones()
            .with_volume(Some(0.3))
            .with_faults(&[Fault::ListenersRefused]);
        let rig = Rig::with(device);
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.engine.status().set_device_suspect(true);
        rig.engine.set_volume(0.3).expect("deveria guardar");
        assert_eq!(rig.engine.recover(), None, "o device continua do player");
        hal::turn_volume(0.6, false);

        rig.play(&track);

        assert_eq!(hal::settings().volume, Some(0.6), "{mode:?}");
        assert_eq!(rig.engine.status().volume(), Some(0.6), "{mode:?}");
    }
}

/// O que o teto segurava vale para a primeira faixa. Se o ouvinte sobe o volume nela, a seguinte não desce de novo.
#[test]
fn no_compartilhado_o_volume_que_o_teto_segurava_nao_volta_depois_do_slider() {
    let track = track_44_16();
    let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
    rig.play(&track);
    rig.engine.shutdown().expect("deveria soltar");
    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("parado, a troca só escolhe");
    rig.play(&track);
    rig.engine.set_volume(0.8).expect("deveria subir");

    rig.play(&track);

    assert_eq!(hal::settings().volume, Some(0.8));
}

/// O teto segurou 50% na faixa anterior, e o ouvinte mexeu no slider com a seguinte só carregada. Vale o slider, para
/// baixo e para cima.
#[test]
fn no_compartilhado_o_slider_vence_o_volume_que_o_teto_segurava() {
    let track = track_44_16();
    for requested in [0.2, 0.8] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
        rig.play(&track);
        rig.engine.load(track.path()).expect("deveria carregar");
        rig.engine.set_volume(requested).expect("deveria guardar");
        rig.engine
            .set_output_mode(OutputMode::Shared)
            .expect("parado, a troca só escolhe");

        rig.engine.play().expect("deveria tocar");

        assert_eq!(hal::settings().volume, Some(requested));
        assert_eq!(rig.engine.status().volume(), Some(requested));
    }
}

/// O volume se lia na carga e sumiu antes do Play. Não é um DAC sem volume: ninguém sabe em quanto a faixa sairia.
#[test]
fn o_volume_que_some_entre_a_carga_e_o_play_recusa_a_partida() {
    let track = track_44_16();
    for requested in [None, Some(0.1)] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
        rig.engine.load(track.path()).expect("deveria carregar");
        if let Some(requested) = requested {
            rig.engine.set_volume(requested).expect("deveria guardar");
        }
        hal::lose_volume(Fault::VolumeGone);

        let error = rig.engine.play().expect_err("o volume sumiu");

        assert!(error.contains("deixou de responder"), "{error}");
        hal::recover_volume(Fault::VolumeGone);
        rig.engine.play().expect("o volume voltou");
        let starts_at = Some(requested.unwrap_or(0.5));
        assert_eq!(hal::settings().volume, starts_at);
        assert_eq!(rig.engine.status().volume(), starts_at);
    }
}

/// Na carga o volume se ajustava, e no Play ele só se ajusta no aparelho. A faixa sairia nos 90% dele, acima dos 10% da
/// tela ou do teto.
#[test]
fn o_volume_que_vira_so_leitura_entre_a_carga_e_o_play_recusa_a_partida() {
    let track = track_44_16();
    for (mode, requested, starts_at) in [
        (OutputMode::Exclusive, Some(0.1), 0.1),
        (OutputMode::Shared, Some(0.1), 0.1),
        (OutputMode::Exclusive, None, 0.5),
    ] {
        let case = format!("{mode:?}, pedido {requested:?}");
        let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.engine.load(track.path()).expect("deveria carregar");
        if let Some(requested) = requested {
            rig.engine.set_volume(requested).expect("deveria guardar");
        }
        hal::lose_volume(Fault::VolumeFixed);

        let error = rig.engine.play().expect_err(&case);

        assert!(error.contains("deixou de responder"), "{case}: {error}");
        assert!(!hal::writes().contains(&hal::Write::Start), "{case}");
        hal::recover_volume(Fault::VolumeFixed);
        rig.engine.play().expect("o volume voltou a obedecer");
        assert_eq!(hal::settings().volume, Some(starts_at), "{case}");
        assert_eq!(rig.engine.status().volume(), Some(starts_at), "{case}");
    }
}

/// Insistir no Play não prova que o volume voltou: a faixa sairia nos 90% do device, acima do teto e do pedido. Só a
/// escolha da faixa consulta o device de novo, e a recusa diz isso.
#[test]
fn insistir_no_play_sem_o_volume_que_respondia_nao_fura_o_teto() {
    let track = track_44_16();
    for loss in [Fault::VolumeUnreadable, Fault::VolumeGone] {
        for requested in [None, Some(0.1)] {
            let case = format!("{loss:?}, pedido {requested:?}");
            let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
            rig.engine.load(track.path()).expect("deveria carregar");
            if let Some(requested) = requested {
                rig.engine.set_volume(requested).expect("deveria guardar");
            }
            hal::lose_volume(loss);

            for _ in 0..3 {
                let error = rig.engine.play().expect_err(&case);
                assert!(error.contains("escolhida de novo na fila"), "{error}");
            }
            assert!(!hal::writes().contains(&hal::Write::Start), "{case}");

            hal::recover_volume(loss);
            rig.engine.play().expect("o volume voltou");
            let starts_at = Some(requested.unwrap_or(0.5));
            assert_eq!(hal::settings().volume, starts_at, "{case}");
        }
    }
}

/// Escolher a faixa de novo consulta o device outra vez, e o volume que se perdeu passa a ser o de um device que nunca
/// teve um. A recusa cita esse caminho, e por isso diz em que volume a faixa sai por ele.
#[test]
fn a_recusa_avisa_que_escolhida_de_novo_a_faixa_sai_no_volume_do_device() {
    let track = track_44_16();
    for loss in [
        Fault::VolumeFixed,
        Fault::VolumeGone,
        Fault::VolumeUnreadable,
    ] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
        rig.play(&track);
        rig.engine.load(track.path()).expect("deveria carregar");
        hal::lose_volume(loss);

        let error = rig.engine.play().expect_err("o volume se perdeu");

        let warning = "a faixa pode sair no volume do device, sem teto";
        assert!(error.contains(warning), "{loss:?}: {error}");
        rig.play(&track);
        assert_eq!(hal::settings().volume, Some(0.9), "{loss:?}");
    }
}

/// Na carga o volume não se lia, e o device parecia não ter nenhum. No Play ele se lê, e o teto vale.
#[test]
fn o_volume_que_so_se_le_depois_da_carga_tambem_respeita_o_teto() {
    let track = track_44_16();
    let device = Device::headphones()
        .with_volume(Some(0.9))
        .with_faults(&[Fault::VolumeUnreadable]);
    let rig = Rig::with(device);
    rig.engine.load(track.path()).expect("deveria carregar");
    hal::recover_volume(Fault::VolumeUnreadable);

    rig.engine.play().expect("deveria tocar");

    assert_eq!(hal::settings().volume, Some(0.5));
    assert_eq!(rig.engine.status().volume(), Some(0.5));
}

/// A troca de modo leva junto o volume que se ouve. Sem avisos do device, a tela ainda mostra o antigo.
#[test]
fn sem_decibeis_a_troca_de_modo_leva_o_volume_de_agora() {
    let track = track_44_16();
    let device = Device::headphones()
        .with_volume(Some(0.4))
        .with_faults(&[Fault::DecibelsUnreadable, Fault::ListenersRefused]);
    let rig = Rig::with(device);
    rig.play(&track);
    hal::turn_volume(0.1, false);

    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("deveria trocar de modo");

    assert_eq!(
        hal::settings().volume,
        Some(0.1),
        "ninguém pediu para subir"
    );
    assert_eq!(rig.engine.status().volume(), Some(0.1));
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

/// A suspeita não se confirmou, e o device some logo depois. O que o ouvinte pediu durante ela não pode se
/// perder ali: ele baixou para 10%, e a faixa voltaria nos 45% do device.
#[test]
fn o_device_que_some_no_fim_da_suspeita_nao_apaga_o_pedido() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.engine.status().set_device_suspect(true);
        rig.engine.set_volume(0.1).expect("deveria guardar");
        hal::when_device_was_checked(hal::unplug);

        assert_eq!(rig.engine.recover(), None, "{mode:?}: ainda estava lá");
        assert_eq!(rig.engine.status().volume(), Some(0.1), "{mode:?}");
        assert!(rig.engine.recover().is_some(), "{mode:?}: agora ele sumiu");
        assert_eq!(rig.engine.status().volume(), Some(0.1), "{mode:?}");

        hal::plug_back();
        rig.play(&track);
        assert_eq!(hal::settings().volume, Some(0.1), "{mode:?}");
    }
}

/// Outro app tomou o device no fim da faixa e o pôs em 100%. O volume é dele: se virasse pedido, a
/// faixa seguinte partiria em 100%, sem teto e sem o ouvinte pedir.
#[test]
fn o_volume_de_quem_tomou_o_device_nao_vira_pedido() {
    let track = track_44_16();
    for polled in [false, true] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.3)));
        rig.play(&track);
        rig.listen_to_end();
        hal::take_by_other_app();
        hal::turn_volume(1.0, false);
        if polled {
            rig.engine.poll_finished();
        }
        assert_eq!(rig.engine.status().volume(), Some(0.3), "visto: {polled}");

        rig.engine.play().expect_err("o device é de outro app");
        hal::give_back_by_other_app();
        rig.play(&track);

        assert_eq!(hal::settings().volume, Some(0.5), "visto: {polled}");
        assert_eq!(rig.engine.status().volume(), Some(0.5), "visto: {polled}");
    }
}

/// O ouvinte baixou o volume pelo teclado, e outro app trocou o rate antes de o player olhar de novo. O player para, e
/// a faixa não pode recomeçar nos 50% do teto.
#[test]
fn o_volume_baixado_por_fora_nao_se_perde_se_o_formato_mudar_junto() {
    let track = track_44_16();
    let rig = Rig::with(Device::headphones().with_volume(Some(0.9)));
    rig.play(&track);
    assert_eq!(hal::settings().volume, Some(0.5), "o teto");
    hal::turn_volume(0.1, false);
    hal::change_rate_by_other_app(48_000.0);
    rig.engine.status().set_device_suspect(true);

    assert!(rig.engine.recover().is_some(), "o formato mudou");
    assert_eq!(rig.engine.status().volume(), Some(0.1));
    rig.engine.play().expect("deveria recomeçar");

    assert_eq!(hal::settings().volume, Some(0.1));
    assert_eq!(rig.engine.status().volume(), Some(0.1));
}

#[test]
fn a_troca_de_modo_nao_leva_o_volume_de_quem_tomou_o_device() {
    let track = track_44_16();
    let rig = Rig::with(Device::headphones().with_volume(Some(0.3)));
    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("parado, a troca só escolhe");
    rig.play(&track);
    rig.listen_to_end();
    hal::take_by_other_app();
    hal::turn_volume(1.0, false);

    rig.engine
        .set_output_mode(OutputMode::Exclusive)
        .expect("no fim da faixa, a troca só solta");
    let shown = rig.engine.status().volume();
    hal::give_back_by_other_app();
    rig.play(&track);

    assert_eq!(hal::settings().volume, shown, "não é o da tela");
    assert_eq!(shown, Some(0.3));
}

/// Sob suspeita, o pedido do slider não chega ao device. Se a próxima partida vier antes do `recover`, ela tem de
/// usar os 10% que a tela mostra, e não os 45% que o device ainda tem.
#[test]
fn a_partida_ainda_sob_suspeita_usa_o_volume_pedido_nela() {
    let track = track_44_16();
    let pause_with_another_rate: fn(&Rig) = |rig| {
        rig.pause();
        hal::change_rate_by_other_app(48_000.0);
    };
    for (case, before, loads_another) in [
        ("Play com o rate trocado", pause_with_another_rate, false),
        ("Play no fim da faixa", Rig::listen_to_end, false),
        ("outra faixa", Rig::pause, true),
    ] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
        rig.play(&track);
        before(&rig);
        rig.engine.status().set_device_suspect(true);
        rig.engine.set_volume(0.1).expect("deveria guardar");

        if loads_another {
            rig.engine.load(track.path()).expect("deveria carregar");
        }
        rig.engine.play().expect("deveria tocar");

        assert_eq!(hal::settings().volume, Some(0.1), "{case}");
        assert_eq!(rig.engine.status().volume(), Some(0.1), "{case}");
    }
}

/// O device pode ter mudado por fora no mesmo instante, e ninguém sabe qual dos dois volumes é o último. Vale o mais
/// baixo.
#[test]
fn sob_suspeita_a_partida_usa_o_mais_baixo_entre_o_slider_e_o_device() {
    let track = track_44_16();
    let switch_mode: fn(&Rig) = |rig| {
        rig.engine
            .set_output_mode(OutputMode::Shared)
            .expect("deveria trocar de modo");
    };
    let start_over: fn(&Rig) = |rig| {
        rig.listen_to_end();
        rig.engine.play().expect("deveria tocar");
    };
    for (command, start) in [("troca", switch_mode), ("Play", start_over)] {
        for (slider, device) in [(0.1, 0.45), (0.8, 0.45), (0.45, 0.1)] {
            let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
            rig.play(&track);
            rig.engine.status().set_device_suspect(true);
            rig.engine.set_volume(slider).expect("deveria guardar");
            hal::turn_volume(device, false);

            start(&rig);

            let case = format!("{command}: slider em {slider}, device em {device}");
            let lowest = Some(slider.min(device));
            assert_eq!(hal::settings().volume, lowest, "{case}");
            assert_eq!(rig.engine.status().volume(), lowest, "{case}");
        }
    }
}

/// Na pausa o device continua com o player, e retomar não passa pela partida. O pedido que não chegou a ele tem de
/// chegar antes do som.
#[test]
fn retomar_da_pausa_leva_ao_device_o_pedido_que_nao_chegou() {
    let track = track_44_16();
    let while_blinking: fn(&Rig, f32) = |rig, slider| {
        hal::while_not_answering(|| {
            rig.engine
                .set_volume(slider)
                .expect_err("o device não responde");
        });
    };
    let under_suspicion: fn(&Rig, f32) = |rig, slider| {
        rig.engine.status().set_device_suspect(true);
        rig.engine.set_volume(slider).expect("deveria guardar");
    };
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        for (how, ask) in [("piscando", while_blinking), ("suspeito", under_suspicion)] {
            for slider in [0.1, 0.8] {
                let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
                rig.engine
                    .set_output_mode(mode)
                    .expect("parado, a troca só escolhe");
                rig.play(&track);
                rig.pause();
                ask(&rig, slider);

                rig.engine.play().expect("deveria retomar");

                let case = format!("{mode:?}, {how}, slider em {slider}");
                let lowest = Some(slider.min(0.45));
                assert_eq!(hal::settings().volume, lowest, "{case}");
                assert_eq!(rig.engine.status().volume(), lowest, "{case}");
            }
        }
    }
}

/// Levado depois de o device religar, o pedido também chegaria, mas o começo do som sairia nos 45% dele.
#[test]
fn ao_retomar_o_pedido_chega_ao_device_antes_do_som() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.pause();
        rig.engine.status().set_device_suspect(true);
        rig.engine.set_volume(0.1).expect("deveria guardar");

        rig.engine.play().expect("deveria retomar");

        let writes = hal::writes();
        let last = [hal::Write::Volume(0.1), hal::Write::Start];
        assert!(writes.ends_with(&last), "{mode:?}: {writes:?}");
    }
}

/// O pedido espera, e o device não diz em que volume está. Retomar sairia nos 45% dele com a tela em 10%, então o
/// Play é recusado, e o pedido continua à espera para o seguinte.
#[test]
fn retomar_sem_ler_o_volume_nao_perde_o_pedido_que_espera() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        for recovers in [false, true] {
            let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
            rig.engine
                .set_output_mode(mode)
                .expect("parado, a troca só escolhe");
            rig.play(&track);
            rig.pause();
            rig.engine.status().set_device_suspect(true);
            rig.engine.set_volume(0.1).expect("deveria guardar");
            hal::lose_volume(Fault::VolumeUnreadable);
            rig.engine.play().expect_err("não se sabe o volume");
            if recovers {
                rig.engine.recover();
            }
            assert_eq!(rig.engine.state(), PlayerState::Paused);
            hal::recover_volume(Fault::VolumeUnreadable);

            rig.engine.play().expect("deveria retomar");

            let case = format!("{mode:?}, com `recover`: {recovers}");
            assert_eq!(hal::settings().volume, Some(0.1), "{case}");
            assert_eq!(rig.engine.status().volume(), Some(0.1), "{case}");
        }
    }
}

/// O device continua em 45%, acima dos 10% pedidos. O Play é recusado uma vez, e a tela mostra onde ele está antes de
/// a faixa retomar ali.
#[test]
fn retomar_com_o_device_acima_do_pedido_recusa_e_mostra_onde_ele_esta() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.pause();
        rig.engine.status().set_device_suspect(true);
        rig.engine.set_volume(0.1).expect("deveria guardar");

        hal::while_ignoring_volume(|| {
            rig.engine.play().expect_err("o device não baixou");
        });

        assert_eq!(rig.engine.state(), PlayerState::Paused, "{mode:?}");
        assert_eq!(rig.engine.status().volume(), Some(0.45), "{mode:?}");
        rig.engine.play().expect("a tela já mostra os 45%");
    }
}

/// O device que anda de 10 em 10% recusa os 13% e para em 10%. Já não está acima da tela, e a faixa retoma.
#[test]
fn retomar_num_device_de_passo_grosso_aceita_o_volume_mais_baixo() {
    let track = track_44_16();
    let device = Device::headphones()
        .with_volume(Some(0.4))
        .with_faults(&[Fault::CoarseVolume]);
    let rig = Rig::with(device);
    rig.play(&track);
    rig.pause();
    rig.engine.status().set_device_suspect(true);
    rig.engine.set_volume(0.13).expect("deveria guardar");

    rig.engine.play().expect("deveria retomar");

    assert_eq!(hal::settings().volume, Some(0.1));
    assert_eq!(rig.engine.status().volume(), Some(0.1));
}

/// Sem os avisos do device, ninguém viu o volume subir na pausa. A tela o mostra antes do som.
#[test]
fn retomar_sem_os_avisos_do_device_mostra_o_volume_de_agora() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let device = Device::headphones()
            .with_volume(Some(0.3))
            .with_faults(&[Fault::ListenersRefused]);
        let rig = Rig::with(device);
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.pause();
        hal::turn_volume(0.9, false);

        rig.engine.play().expect("deveria retomar");

        assert_eq!(rig.engine.status().volume(), Some(0.9), "{mode:?}");
    }
}

/// O DAC sem volume não tem como receber o pedido, e a pausa não pode ficar presa a ele.
#[test]
fn retomar_da_pausa_num_dac_sem_volume_ajustavel_nao_depende_do_slider() {
    let track = track_44_16();
    for dac in dacs_without_a_volume_to_adjust() {
        let volume = dac.settled().volume;
        let rig = Rig::with(dac);
        rig.play(&track);
        rig.pause();
        rig.engine.status().set_device_suspect(true);
        rig.engine.set_volume(0.1).expect("deveria guardar");

        rig.engine.play().expect("deveria retomar");

        assert_eq!(rig.engine.status().volume(), volume);
    }
}

/// O pedido de antes do Play chegou ao device na partida. Dali em diante, o volume que mudar por fora vale, mesmo que
/// o device não avise.
#[test]
fn o_pedido_que_a_partida_cumpriu_nao_vence_o_volume_mexido_depois() {
    let track = track_44_16();
    let device = Device::headphones()
        .with_volume(Some(0.45))
        .with_faults(&[Fault::ListenersRefused]);
    let rig = Rig::with(device);
    rig.engine.load(track.path()).expect("deveria carregar");
    rig.engine.set_volume(0.2).expect("deveria guardar");
    rig.engine.play().expect("deveria tocar");
    hal::turn_volume(0.4, false);

    rig.play(&track);

    assert_eq!(hal::settings().volume, Some(0.4));
    assert_eq!(rig.engine.status().volume(), Some(0.4));
}

/// O pedido não chegou ao device, e depois alguém mexeu no volume por fora: vale o último, que é o da tela.
#[test]
fn o_volume_mexido_por_fora_vence_o_pedido_que_nao_chegou() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.3)));
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        hal::while_not_answering(|| {
            rig.engine
                .set_volume(0.9)
                .expect_err("o device não responde");
        });
        hal::turn_volume(0.2, false);
        rig.engine.poll_finished();
        assert_eq!(rig.engine.status().volume(), Some(0.2), "{mode:?}");

        rig.play(&track);

        assert_eq!(hal::settings().volume, Some(0.2), "{mode:?}");
    }
}

/// Resolvida a suspeita, a tela volta ao volume do device. Se ele não o diz naquela hora, a tela continua no pedido, e
/// a faixa seguinte também.
#[test]
fn sem_ler_o_volume_no_fim_da_suspeita_o_pedido_continua_valendo() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.engine.status().set_device_suspect(true);
        rig.engine.set_volume(0.1).expect("deveria guardar");
        hal::lose_volume(Fault::VolumeUnreadable);
        assert_eq!(rig.engine.recover(), None, "o device continua do player");
        assert_eq!(rig.engine.status().volume(), Some(0.1), "{mode:?}");
        hal::recover_volume(Fault::VolumeUnreadable);

        rig.play(&track);

        assert_eq!(hal::settings().volume, Some(0.1), "{mode:?}");
        assert_eq!(rig.engine.status().volume(), Some(0.1), "{mode:?}");
    }
}

/// O player ainda não viu que o device é de outro app, e o slider se mexe. A recusa relê o volume, que é o dele.
#[test]
fn a_escrita_recusada_num_device_de_outro_app_nao_adota_o_volume_dele() {
    let track = track_44_16();
    let rig = Rig::with(Device::headphones().with_volume(Some(0.3)));
    rig.play(&track);
    hal::take_by_other_app();
    hal::turn_volume(1.0, false);
    hal::while_ignoring_volume(|| {
        rig.engine
            .set_volume(0.4)
            .expect_err("o device não assumiu o pedido");
    });
    assert_eq!(rig.engine.status().volume(), Some(0.3));
    assert!(rig.engine.recover().is_some(), "o device é de outro app");
    hal::give_back_by_other_app();

    rig.play(&track);

    assert_eq!(hal::settings().volume, Some(0.5), "o teto vale");
    assert_eq!(rig.engine.status().volume(), Some(0.5));
}

/// O device que anda de 10 em 10% responde erro aos 87% e vai a 90%. A tela mostra onde ele ficou, com ou sem os
/// avisos dele, e a faixa seguinte parte dali.
#[test]
fn no_device_de_passo_grosso_a_tela_mostra_onde_o_volume_ficou() {
    let track = track_44_16();
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        for faults in [
            &[Fault::CoarseVolume][..],
            &[Fault::CoarseVolume, Fault::ListenersRefused][..],
        ] {
            let device = Device::headphones()
                .with_volume(Some(0.2))
                .with_faults(faults);
            let rig = Rig::with(device);
            rig.engine
                .set_output_mode(mode)
                .expect("parado, a troca só escolhe");
            rig.play(&track);

            rig.engine
                .set_volume(0.87)
                .expect_err("o device parou noutro volume");

            let case = format!("{mode:?}, {faults:?}");
            assert_eq!(hal::settings().volume, Some(0.9), "{case}");
            assert_eq!(rig.engine.status().volume(), Some(0.9), "{case}");

            rig.play(&track);
            assert_eq!(hal::settings().volume, Some(0.9), "{case}");
            assert_eq!(rig.engine.status().volume(), Some(0.9), "{case}");
        }
    }
}

/// O teto de 56% leva este device a 60%. Sem os avisos dele, a tela ficaria na faixa inteira com o que a partida leu.
#[test]
fn no_device_de_passo_grosso_a_tela_mostra_onde_o_teto_o_deixou() {
    let device = Device::headphones()
        .with_volume(Some(0.9))
        .with_faults(&[Fault::CoarseVolume, Fault::ListenersRefused]);
    let rig = Rig::with(device);
    rig.engine.set_requested_volume(None, 0.56);

    rig.play(&track_44_16());

    assert_eq!(hal::settings().volume, Some(0.6));
    assert_eq!(rig.engine.status().volume(), Some(0.6));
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
