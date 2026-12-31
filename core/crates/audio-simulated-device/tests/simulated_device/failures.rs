//! Os pontos em que a partida pode falhar depois de mexer no device. Ele volta a ser como era, e o
//! erro chega a quem apertou o Play.
//!
//! Fora do alcance daqui ficam as falhas do decodificador de verdade: ele não aceita um formato para
//! entregar outro, nem posiciona no frame errado.

use audio_domain::output_mode::OutputMode;
use audio_domain::transitions::PlayerState;
use audio_domain::tuning::curve::{Curve, CurvePoint};
use audio_domain::volume::{VolumeRequest, VolumeUnit};
use audio_engine::engine::Engine;

use crate::device::{Device, Fault, Format, Sample, Settings};
use crate::hal::{self, Write};
use crate::mac::{Rig, playback_leftovers};
use crate::track::{Spec, Track};

const BOTH_MODES: [OutputMode; 2] = [OutputMode::Exclusive, OutputMode::Shared];

const NOT_GIVEN_BACK: &str = "não consegui devolver o formato físico original";
const RATE_NOT_GIVEN_BACK: &str = "não consegui devolver o sample rate original";

/// Um device que a faixa de 96 kHz e 24 bits obriga a mudar. O exclusivo mexe em tudo: rate, formato
/// e volume, que começa acima do teto. O compartilhado só negocia o formato em uso, e por isso fica
/// com o fone, em que muda só o rate.
fn device_for(mode: OutputMode) -> Device {
    let device = match mode {
        OutputMode::Exclusive => Device::dac(),
        OutputMode::Shared => Device::headphones(),
    };
    device.with_volume(Some(0.9))
}

/// Maior que o ring: a produtora ainda está trabalhando quando a partida falha.
fn track_96_24() -> Track {
    Track::noise(Spec::stereo24(96_000, 35))
}

/// O Play falha com `reason`, e o device fica como se ninguém o tivesse tocado. `prepare` corre com a
/// faixa já carregada.
fn start_fails(mode: OutputMode, device: Device, prepare: impl Fn(&Engine), reason: &str) {
    let track = track_96_24();
    let rig = Rig::with(device);
    rig.engine
        .set_output_mode(mode)
        .expect("parado, a troca só escolhe");
    rig.engine.load(track.path()).expect("deveria carregar");
    prepare(&rig.engine);
    play_fails_and_gives_back(&rig, reason);
}

pub(crate) fn play_fails_and_gives_back(rig: &Rig, reason: &str) {
    let before = hal::settings();

    let error = rig.engine.play().expect_err("a partida deveria falhar");

    assert!(error.contains(reason), "o motivo se perdeu: {error}");
    assert_eq!(hal::settings(), before, "{reason}: device alterado");
    assert_eq!(hal::registered_callbacks(), 0, "{reason}");
    assert!(!rig.engine.status().hog_held(), "{reason}");
    assert_ne!(rig.engine.state(), PlayerState::Playing, "{reason}");
    assert_eq!(playback_leftovers(&rig.engine), 0, "{reason}");
}

fn fault_stops_the_start(mode: OutputMode, fault: Fault, reason: &str) {
    let device = device_for(mode).with_faults(&[fault]);
    start_fails(mode, device, |_| {}, reason);
}

fn request(value: f64, unit: VolumeUnit) -> VolumeRequest {
    VolumeRequest {
        valid: true,
        unit,
        value,
        reason: String::new(),
    }
}

fn half_volume() -> VolumeRequest {
    request(0.5, VolumeUnit::Percent)
}

/// Escrever num device que é de outro app mexeria no áudio dele.
#[test]
fn device_em_uso_por_outro_app_nao_recebe_nenhuma_escrita() {
    for mode in BOTH_MODES {
        let track = track_96_24();
        let rig = Rig::with(device_for(mode));
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.engine.load(track.path()).expect("deveria carregar");
        // Depois da carga: antes dela, a saída padrão já seria outra, e o player nem chegaria aqui.
        hal::take_by_other_app();

        let error = rig.engine.play().expect_err("a partida deveria falhar");

        assert!(error.contains("em uso exclusivo por"), "{error}");
        assert_eq!(hal::writes(), [], "{mode:?}");
    }
}

#[test]
fn hog_que_o_device_nao_da_ao_player_impede_a_partida() {
    for (fault, reason) in [
        (
            Fault::HogRefused,
            "não consegui tomar o device em modo exclusivo",
        ),
        (Fault::HogIgnored, "o device não confirmou o modo exclusivo"),
        (Fault::HogWonByOtherApp, "em uso exclusivo por"),
    ] {
        fault_stops_the_start(OutputMode::Exclusive, fault, reason);
    }
}

#[test]
fn device_que_recusa_o_rate_e_devolvido() {
    for mode in BOTH_MODES {
        fault_stops_the_start(mode, Fault::RateRefused, "o device recusou o sample rate");
    }
}

/// `noErr` não prova que a troca valeu: sem a conferência, a música sairia no rate errado. Espera os
/// 2 s que a partida dá ao device.
#[test]
fn device_que_aceita_o_rate_e_nao_o_assume_e_recusado() {
    let reason = "o device não assumiu o sample rate pedido";
    fault_stops_the_start(OutputMode::Exclusive, Fault::RateIgnored, reason);
}

/// À parte do exclusivo, para as duas esperas de 2 s correrem juntas.
#[test]
fn no_compartilhado_o_rate_que_nao_pega_tambem_e_recusado() {
    let reason = "o device não assumiu o sample rate pedido";
    fault_stops_the_start(OutputMode::Shared, Fault::RateIgnored, reason);
}

#[test]
fn device_que_recusa_ou_esconde_o_formato_e_devolvido() {
    for (mode, fault, reason) in [
        (
            OutputMode::Exclusive,
            Fault::PhysicalFormatRefused,
            "o device recusou o formato físico",
        ),
        (
            OutputMode::Exclusive,
            Fault::PhysicalFormatUnreadable,
            "não consegui ler o estado final do device",
        ),
        (
            OutputMode::Shared,
            Fault::PhysicalFormatUnreadable,
            "o formato físico do device não é o que a negociação escolheu",
        ),
        (
            OutputMode::Exclusive,
            Fault::CallbackFormatUnreadable,
            "não consegui ler o formato que o device vai entregar ao callback",
        ),
        (
            OutputMode::Shared,
            Fault::CallbackFormatUnreadable,
            "não consegui ler o formato que o device vai entregar ao callback",
        ),
    ] {
        fault_stops_the_start(mode, fault, reason);
    }
}

/// O que alimentaria o device com ruído: cada formato aqui passa pela aquisição e é barrado depois.
#[test]
fn formato_de_callback_que_nao_da_para_alimentar_e_recusado() {
    let compressed = Format {
        mFormatID: coreaudio_sys::kAudioFormatAC3,
        ..Sample::Float32.format(96_000.0)
    };
    let ambiguous = Format {
        mBitsPerChannel: 20,
        ..Sample::Int24.format(96_000.0)
    };
    for mode in BOTH_MODES {
        for (format, reason) in [
            (compressed, "o device não está em PCM linear"),
            (ambiguous, "formato de entrega inconsistente"),
            (
                Sample::Float32.format(-1.0),
                "o decodificador recusou o formato de entrega",
            ),
        ] {
            let device = device_for(mode).with_surprise_format(format);
            start_fails(mode, device, |_| {}, reason);
        }
    }
}

/// O pedido explícito de volume é garantia: sem cumpri-lo, não toca.
#[test]
fn volume_pedido_que_o_device_nao_cumpre_impede_a_partida() {
    for mode in BOTH_MODES {
        for (fault, reason) in [
            (
                Fault::VolumeFixed,
                "o volume deste device não é ajustável por software",
            ),
            (
                Fault::VolumeUnreadable,
                "não consegui ler o volume atual para poder restaurá-lo",
            ),
            (Fault::VolumeIgnored, "o device não assumiu o volume pedido"),
        ] {
            let device = device_for(mode).with_faults(&[fault]);
            let ask = |engine: &Engine| engine.set_requested_volume(Some(half_volume()), 0.5);
            start_fails(mode, device, ask, reason);
        }
    }
}

/// Pedidos 87%, este device vai a 90%: a faixa sairia mais alta do que se pediu.
#[test]
fn volume_pedido_que_o_device_so_cumpre_acima_impede_a_partida() {
    for mode in BOTH_MODES {
        let device = device_for(mode).with_faults(&[Fault::CoarseVolume]);
        let ask = |engine: &Engine| {
            let volume = request(0.87, VolumeUnit::Percent);
            engine.set_requested_volume(Some(volume), 1.0);
        };
        start_fails(mode, device, ask, "o device não assumiu o volume pedido");
    }
}

#[test]
fn volume_que_o_device_nao_tem_como_receber_impede_a_partida() {
    for mode in BOTH_MODES {
        for (volume, wanted, reason) in [
            (
                None,
                half_volume(),
                "este device não expõe controle de volume",
            ),
            (
                Some(0.9),
                request(-20.0, VolumeUnit::Decibels),
                "este device não converte decibéis",
            ),
        ] {
            let device = device_for(mode).with_volume(volume);
            let ask = |engine: &Engine| engine.set_requested_volume(Some(wanted.clone()), 0.5);
            start_fails(mode, device, ask, reason);
        }
    }
}

#[test]
fn afinacao_que_nao_se_monta_devolve_o_device() {
    let double = Format {
        mBitsPerChannel: 64,
        mBytesPerFrame: 16,
        mBytesPerPacket: 16,
        ..Sample::Float32.format(96_000.0)
    };
    let flat = [20.0, 20_000.0].map(|hz| CurvePoint { hz, db: 0.0 });
    let curve = Curve::from_points(flat.to_vec()).expect("a curva é válida");
    for mode in BOTH_MODES {
        let device = device_for(mode).with_surprise_format(double);
        let tune = |engine: &Engine| engine.set_tuning(Some(curve.clone()));
        start_fails(mode, device, tune, "float de 64 bits não é suportado");
    }
}

/// A posição valia para o arquivo da carga; no Play, o arquivo é outro, mais curto. Isso já se sabe ao abri-lo,
/// e o som dos outros apps não precisa parar para nada.
#[test]
fn posicao_alem_do_fim_do_arquivo_nem_toca_o_device() {
    for mode in BOTH_MODES {
        let long = track_96_24();
        let short = Track::noise(Spec::stereo24(96_000, 2));
        let rig = Rig::with(device_for(mode));
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.engine.load(long.path()).expect("deveria carregar");
        rig.engine
            .set_start_frame(90_000)
            .expect("a posição cabe na faixa da carga");
        long.overwrite_file_with(&short);

        play_fails_and_gives_back(&rig, "o arquivo mudou no disco");
        assert_eq!(hal::writes(), []);
    }
}

#[test]
fn callback_que_o_device_nao_aceita_devolve_o_device() {
    for mode in BOTH_MODES {
        for (fault, reason) in [
            (
                Fault::CallbackRefused,
                "não consegui registrar o callback de áudio",
            ),
            (Fault::StartRefused, "não consegui iniciar a reprodução"),
        ] {
            fault_stops_the_start(mode, fault, reason);
        }
    }
}

/// Os dois erros chegam juntos: o da partida e o do device que não voltou ao que era.
#[test]
fn falha_na_volta_nao_esconde_a_falha_da_partida() {
    let track = track_96_24();
    let faults = [Fault::StartRefused, Fault::OriginalFormatRefused];
    let rig = Rig::with(device_for(OutputMode::Exclusive).with_faults(&faults));
    rig.engine.load(track.path()).expect("deveria carregar");

    let error = rig.engine.play().expect_err("a partida deveria falhar");

    assert!(
        error.contains("não consegui iniciar a reprodução"),
        "{error}"
    );
    assert!(error.contains(NOT_GIVEN_BACK), "{error}");
    assert!(!hal::settings().hogged, "o hog é solto mesmo assim");
}

/// O mesmo quando a partida nem passa da aquisição: o formato já tinha sido escrito.
#[test]
fn falha_na_volta_nao_esconde_a_falha_da_aquisicao() {
    let track = track_96_24();
    let faults = [
        Fault::CallbackFormatUnreadable,
        Fault::OriginalFormatRefused,
    ];
    let rig = Rig::with(device_for(OutputMode::Exclusive).with_faults(&faults));
    rig.engine.load(track.path()).expect("deveria carregar");

    let error = rig.engine.play().expect_err("a partida deveria falhar");

    assert!(
        error.contains("não consegui ler o formato que o device vai entregar ao callback"),
        "{error}"
    );
    assert!(error.contains(NOT_GIVEN_BACK), "{error}");
    assert!(!hal::settings().hogged, "o hog é solto mesmo assim");
}

/// Quem fecha o player tem de saber que o DAC ficou noutro formato. Responde assim todas as vezes: a fila
/// chama o `shutdown` por conta própria e descarta a resposta.
#[test]
fn o_shutdown_nao_diz_que_deu_certo_com_o_device_noutro_formato() {
    for start_fault in [Fault::CallbackFormatUnreadable, Fault::StartRefused] {
        let track = track_96_24();
        let faults = [start_fault, Fault::OriginalFormatRefused];
        let rig = Rig::with(device_for(OutputMode::Exclusive).with_faults(&faults));
        let before = hal::settings();
        rig.engine.load(track.path()).expect("deveria carregar");
        rig.engine.play().expect_err("a partida deveria falhar");
        assert_eq!(hal::settings().physical.sample, Sample::Int24);

        for _ in 0..2 {
            let error = rig
                .engine
                .shutdown()
                .expect_err("o device continua noutro formato");
            assert!(error.contains(NOT_GIVEN_BACK), "{start_fault:?}: {error}");
        }

        hal::adjust_by_hand(before);
        assert_eq!(rig.engine.shutdown(), Ok(()), "o device já voltou");
    }
}

/// O fone no compartilhado, que toca a faixa e não aceita de volta o rate de antes dela.
fn shared_rig_stuck_in_the_track_rate(faults: &[Fault]) -> Rig {
    let faults = [faults, &[Fault::OriginalRateRefused]].concat();
    let rig = Rig::with(device_for(OutputMode::Shared).with_faults(&faults));
    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("parado, a troca só escolhe");
    rig
}

#[test]
fn no_compartilhado_a_falha_na_volta_aparece_na_partida_e_no_shutdown() {
    let track = track_96_24();
    let rig = shared_rig_stuck_in_the_track_rate(&[Fault::StartRefused]);
    let before = hal::settings();
    rig.engine.load(track.path()).expect("deveria carregar");

    let error = rig.engine.play().expect_err("a partida deveria falhar");

    assert!(
        error.contains("não consegui iniciar a reprodução"),
        "{error}"
    );
    assert!(error.contains(RATE_NOT_GIVEN_BACK), "{error}");
    for _ in 0..2 {
        let error = rig.engine.shutdown().expect_err("continua noutro rate");
        assert!(error.contains(RATE_NOT_GIVEN_BACK), "{error}");
    }

    hal::adjust_by_hand(before);
    assert_eq!(rig.engine.shutdown(), Ok(()), "o device já voltou");
}

/// O rate em que o player deixou o device não é o de antes dele.
#[test]
fn no_compartilhado_a_volta_que_falhou_continua_devida_na_faixa_seguinte() {
    let rig = shared_rig_stuck_in_the_track_rate(&[]);
    for _ in 0..2 {
        rig.play(&track_96_24());
        let error = rig.engine.shutdown().expect_err("continua noutro rate");
        assert!(error.contains(RATE_NOT_GIVEN_BACK), "{error}");
    }
}

/// O device volta a aceitar o rate de antes, e o player só o escreve na soltura final. Escrito na partida, a
/// música sairia noutro rate. O que o ouvinte pôs à mão depois da falha vale mais do que o de antes.
#[test]
fn no_compartilhado_a_volta_devida_so_e_paga_depois_da_faixa_seguinte() {
    let cases = [
        (96_000, None, vec![], 44_100.0),
        (48_000, None, vec![Write::Rate(48_000.0)], 44_100.0),
        (
            96_000,
            Some(48_000.0),
            vec![Write::Rate(96_000.0)],
            48_000.0,
        ),
    ];
    for (track_rate, by_hand, rate_writes, given_back) in cases {
        let case = format!("faixa em {track_rate}, à mão {by_hand:?}");
        let rig = shared_rig_stuck_in_the_track_rate(&[]);
        rig.play(&track_96_24());
        rig.engine.shutdown().expect_err("continua noutro rate");
        hal::recover_volume(Fault::OriginalRateRefused);
        if let Some(rate) = by_hand {
            hal::adjust_by_hand(Settings {
                rate,
                ..hal::settings()
            });
        }
        let already_written = hal::writes().len();

        rig.play(&Track::noise(Spec::stereo24(track_rate, 2)));

        let expected = [rate_writes, vec![Write::RegisterCallback, Write::Start]].concat();
        assert_eq!(hal::writes()[already_written..], expected, "{case}");
        assert_eq!(hal::settings().rate, f64::from(track_rate), "{case}");
        assert_eq!(rig.engine.shutdown(), Ok(()), "{case}");
        assert_eq!(hal::settings().rate, given_back, "{case}");
    }
}

/// O primeiro fone ainda deve a volta, e o segundo, em que a faixa seguinte tocou, a aceita.
#[test]
fn no_compartilhado_a_volta_que_deu_certo_nao_esconde_a_que_falhou() {
    let rig = shared_rig_stuck_in_the_track_rate(&[]);
    rig.play(&track_96_24());
    rig.engine.shutdown().expect_err("continua noutro rate");
    hal::switch_output_to(Device::headphones());
    let before = hal::settings();
    rig.play(&track_96_24());

    let error = rig
        .engine
        .shutdown()
        .expect_err("o primeiro continua noutro rate");

    assert!(error.contains(RATE_NOT_GIVEN_BACK), "{error}");
    assert_eq!(hal::settings(), before, "o segundo voltou");
}

/// O formato novo é escolha de quem o pôs, e não sobra do player.
#[test]
fn o_erro_da_volta_some_quando_o_usuario_escolhe_outro_formato() {
    let track = track_96_24();
    let faults = [Fault::StartRefused, Fault::OriginalFormatRefused];
    let rig = Rig::with(device_for(OutputMode::Exclusive).with_faults(&faults));
    rig.engine.load(track.path()).expect("deveria carregar");
    rig.engine.play().expect_err("a partida deveria falhar");

    hal::adjust_by_hand(Settings {
        rate: 48_000.0,
        ..hal::settings()
    });

    assert_eq!(rig.engine.shutdown(), Ok(()));
}

/// O volume o ouvinte vê e ajusta. O aviso repetido é para o formato, que ninguém vê.
#[test]
fn a_volta_que_falha_so_no_volume_e_contada_uma_vez() {
    let device = device_for(OutputMode::Exclusive).with_faults(&[Fault::VolumeNeverRises]);
    let rig = Rig::with(device);
    rig.play(&track_96_24());

    let error = rig
        .engine
        .shutdown()
        .expect_err("o volume ficou em 50%, e era 90%");

    assert!(
        error.contains("não consegui devolver o volume original"),
        "{error}"
    );
    assert_eq!(rig.engine.shutdown(), Ok(()));
}

/// `noErr` também não prova que a volta valeu.
#[test]
fn o_device_que_aceita_o_formato_de_volta_e_nao_o_assume_e_acusado() {
    let device = device_for(OutputMode::Exclusive).with_faults(&[Fault::OriginalFormatIgnored]);
    let rig = Rig::with(device);
    rig.play(&track_96_24());

    for _ in 0..2 {
        let error = rig
            .engine
            .shutdown()
            .expect_err("o device continua noutro formato");
        assert!(error.contains(NOT_GIVEN_BACK), "{error}");
    }
    assert_eq!(hal::settings().physical.sample, Sample::Int24);
}

/// A faixa seguinte toma por original o formato que a anterior deixou, e a volta dela dá certo.
#[test]
fn a_volta_que_falhou_entre_as_faixas_tambem_chega_ao_shutdown() {
    let faults = [Fault::OriginalFormatRefused];
    let rig = Rig::with(device_for(OutputMode::Exclusive).with_faults(&faults));
    rig.play(&track_96_24());
    rig.play(&track_96_24());

    let error = rig
        .engine
        .shutdown()
        .expect_err("o device continua noutro formato");

    assert!(error.contains(NOT_GIVEN_BACK), "{error}");
}

/// Sem saber de quem é o hog, o player não escreve no device: poderia ser o de outro app. Também não pode
/// esquecê-lo, ou ele ficaria preso ao player, no volume e no rate da faixa, e todo Play seguinte seria recusado.
#[test]
fn o_device_que_nao_diz_o_dono_na_recusa_e_devolvido_quando_disser() {
    let track = track_96_24();
    let refusals: [fn(); 2] = [
        || hal::when_hog_is_taken(hal::hide_hog_owner),
        || hal::when_volume_is_checked(hal::hide_hog_owner),
    ];
    for refuse in refusals {
        let refused = || {
            let rig = Rig::with(Device::headphones().with_volume(Some(0.45)));
            rig.engine.load(track.path()).expect("deveria carregar");
            rig.engine.set_volume(0.1).expect("deveria guardar");
            let before = hal::settings();
            refuse();
            let error = rig.engine.play().expect_err("o dono não se lê");
            assert!(error.contains("não consegui ler quem usa"), "{error}");
            assert!(error.contains("a restauração falhou"), "{error}");
            assert!(!hal::writes().contains(&Write::Start));
            (rig, before)
        };

        let (rig, before) = refused();
        rig.engine
            .shutdown()
            .expect_err("o device continua com o player");
        hal::show_hog_owner();
        rig.engine.shutdown().expect("agora ele volta");
        assert_eq!(hal::settings(), before, "ao fechar");
        drop(rig);

        let (rig, before) = refused();
        hal::show_hog_owner();
        rig.engine.play().expect("o Play seguinte o devolve antes");
        assert_eq!(hal::settings().volume, Some(0.1), "o pedido vale");
        rig.engine.shutdown().expect("deveria soltar");
        assert_eq!(hal::settings(), before, "depois de tocar");
        drop(rig);

        // Com o hog preso, a saída padrão é outra: a faixa iria para as caixas.
        let (rig, _) = refused();
        hal::show_hog_owner();
        rig.engine.load(track.path()).expect("deveria carregar");
        let output = rig.engine.output_device_name();
        assert_eq!(output.as_deref(), Some("Fones simulados"), "na carga");
    }
}

/// Escrever o hog alterna a posse: um Play que não soubesse que o device ainda é do player o soltaria no meio da
/// partida, e a volta dele se perderia.
#[test]
fn o_play_repetido_com_o_dono_ilegivel_nao_solta_o_device() {
    let track = track_96_24();
    let rig = Rig::with(device_for(OutputMode::Exclusive));
    rig.engine.load(track.path()).expect("deveria carregar");
    let before = hal::settings();
    hal::when_volume_is_checked(hal::hide_hog_owner);
    rig.engine.play().expect_err("o dono não se lê");
    let writes = hal::writes().len();

    let error = rig.engine.play().expect_err("o dono continua sem se ler");

    assert!(error.contains("não consegui ler quem usa"), "{error}");
    assert_eq!(
        hal::writes().len(),
        writes,
        "nada é escrito sem saber o dono"
    );
    hal::show_hog_owner();
    rig.engine.shutdown().expect("agora ele volta");
    assert_eq!(hal::settings(), before);
}

/// O device foi solto por fora, e o Play seguinte o tomou de novo sem saber da volta que faltava. Ela não pode
/// acontecer com a faixa tocando: o device iria aos 90% de antes do player com a tela em 10%.
#[test]
fn a_volta_atrasada_nao_mexe_no_device_que_esta_tocando() {
    let track = track_96_24();
    let rig = Rig::with(device_for(OutputMode::Exclusive));
    rig.engine.load(track.path()).expect("deveria carregar");
    rig.engine.set_volume(0.1).expect("deveria guardar");
    hal::when_volume_is_checked(hal::hide_hog_owner);
    rig.engine.play().expect_err("o dono não se lê");
    hal::lose_hog();
    hal::when_owner_is_read(hal::show_hog_owner);
    rig.engine.play().expect("o device não é de ninguém");
    assert_eq!(hal::settings().volume, Some(0.1));
    let writes = hal::writes().len();

    rig.play(&track);

    let next = hal::writes().get(writes).copied();
    assert_eq!(next, Some(Write::Stop), "nada antes de a faixa parar");
    assert_eq!(hal::settings().volume, Some(0.1));
}

/// O mesmo na soltura de uma faixa que tocava.
#[test]
fn o_device_que_nao_diz_o_dono_na_soltura_e_devolvido_quando_disser() {
    let rig = Rig::with(device_for(OutputMode::Exclusive));
    let before = hal::settings();
    rig.play(&track_96_24());
    hal::hide_hog_owner();
    rig.engine
        .shutdown()
        .expect_err("o device continua com o player");

    hal::show_hog_owner();
    rig.engine.shutdown().expect("agora ele volta");

    assert_eq!(hal::settings(), before);
}

/// O device que some no meio da soltura não responde mais nada. Não há o que devolver, nem o que avisar.
#[test]
fn o_device_que_some_no_meio_da_soltura_nao_fica_para_depois() {
    let rig = Rig::with(device_for(OutputMode::Exclusive));
    rig.play(&track_96_24());
    hal::when_callback_is_destroyed(|| hal::between_owner_and_life(hal::unplug));

    rig.engine.shutdown().expect("não há o que devolver");
}

/// Enquanto o dono não se lia, outro app tomou o device: ele não é mais do player, e nada pode ser escrito nele.
#[test]
fn o_device_que_ja_tem_outro_dono_nao_recebe_a_volta_atrasada() {
    let track = track_96_24();
    let rig = Rig::with(device_for(OutputMode::Exclusive));
    rig.engine.load(track.path()).expect("deveria carregar");
    hal::when_volume_is_checked(hal::hide_hog_owner);
    let error = rig.engine.play().expect_err("o dono não se lê");
    assert!(error.contains("não consegui ler quem usa"), "{error}");

    hal::take_by_other_app();
    hal::show_hog_owner();
    let writes = hal::writes().len();
    rig.engine.shutdown().expect("não há mais o que devolver");

    assert_eq!(hal::writes().len(), writes, "o device é de outro app");
}

/// Depois que o device some, nada mais pode ser escrito nele.
#[test]
fn device_que_some_na_partida_nao_recebe_mais_nada() {
    let track = track_96_24();
    let device = device_for(OutputMode::Exclusive).with_faults(&[Fault::GoneOnVolume]);
    let rig = Rig::with(device);
    rig.engine.load(track.path()).expect("deveria carregar");
    rig.engine.set_requested_volume(Some(half_volume()), 0.5);

    let error = rig.engine.play().expect_err("a partida deveria falhar");

    assert!(error.contains("o device de saída sumiu"), "{error}");
    assert_eq!(hal::writes().last(), Some(&Write::Volume(0.5)));
    assert!(!rig.engine.status().hog_held());
}

/// Um device que não volta da pausa não pode deixar a tela dizendo que toca.
#[test]
fn retomada_que_o_device_recusa_continua_pausada() {
    for mode in BOTH_MODES {
        let track = track_96_24();
        let rig = Rig::with(device_for(mode).with_faults(&[Fault::RestartRefused]));
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);
        rig.mac.listen(1);
        rig.pause();

        let error = rig.engine.play().expect_err("a retomada deveria falhar");

        assert!(
            error.contains("não consegui retomar a reprodução"),
            "{error}"
        );
        assert_eq!(rig.engine.state(), PlayerState::Paused, "{mode:?}");
    }
}
