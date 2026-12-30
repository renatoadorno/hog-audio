//! O volume que o ouvinte pediu e o device de agora: quando o pedido vale, espera ou é esquecido (ADR 0008).

use hog_audio::output_mode::OutputMode;
use hog_audio::transitions::PlayerState;

use crate::device::{Device, Fault};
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
