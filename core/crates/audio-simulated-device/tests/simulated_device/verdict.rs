//! O veredito com o device de cada lugar, e o que acontece com ele no meio da música. A regra em si está
//! provada em `bit_perfect`: aqui se prova que os fatos que chegam a ela são os do device.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use audio_domain::bit_perfect::Verdict::BitPerfect;
use audio_domain::bit_perfect::{Alteration, Doubt, Verdict};
use audio_domain::output_mode::OutputMode;
use audio_domain::transitions::PlayerState;
use coreaudio_sys::*;
use hog_audio::api::AudioPlayer;

use crate::assumed::flat_curve;
use crate::device::{Device, Fault, HEADPHONES, Layout, SPEAKERS, Sample};
use crate::hal;
use crate::mac::{Pace, Rig, SimulatedMac};
use crate::track::{Container, Spec, Track};

const VOLUME_OF_HEADPHONES: Verdict = altered(Alteration::HeadphonesVolume);
const HIDDEN_VOLUME: Verdict = unknown(Doubt::UnreadableVolume);

const fn altered(cause: Alteration) -> Verdict {
    Verdict::Altered { cause }
}

const fn unknown(doubt: Doubt) -> Verdict {
    Verdict::Unknown { doubt }
}

fn at_full_volume(device: Device) -> Device {
    device.with_volume(Some(1.0))
}

fn short_track() -> Track {
    Track::noise(Spec::stereo24(48_000, 2))
}

/// O player no volume em que o device estiver: sem isto, o teto o baixaria a 50%.
fn without_ceiling(device: Device) -> Rig {
    let rig = Rig::with(device);
    rig.engine.set_requested_volume(None, 1.0);
    rig
}

/// O que a tela diria no próximo poll, com o device tomado.
fn next_poll(rig: &Rig) -> Verdict {
    rig.engine.poll_finished();
    let verdict = rig.engine.status().verdict();
    verdict.expect("com o device tomado há veredito")
}

#[test]
fn cada_saida_tem_o_seu_veredito() {
    let track = short_track();
    let not_known = unknown(Doubt::UnrecognizedOutput);
    let line_out = u32::from_be_bytes(*b"espk");
    let mut places = vec![
        (
            Some(kAudioDeviceTransportTypeBuiltIn),
            Some(HEADPHONES),
            BitPerfect,
        ),
        (
            Some(kAudioDeviceTransportTypeBuiltIn),
            Some(SPEAKERS),
            altered(Alteration::Speakers),
        ),
        (
            Some(kAudioDeviceTransportTypeBuiltIn),
            Some(line_out),
            not_known,
        ),
        (Some(kAudioDeviceTransportTypeBuiltIn), None, not_known),
        // A fonte só diz algo na saída embutida.
        (
            Some(kAudioDeviceTransportTypeUSB),
            Some(SPEAKERS),
            BitPerfect,
        ),
        (None, Some(HEADPHONES), not_known),
        (None, None, not_known),
    ];
    for (transport, expected) in [
        (kAudioDeviceTransportTypeUSB, BitPerfect),
        (kAudioDeviceTransportTypeHDMI, BitPerfect),
        (kAudioDeviceTransportTypeDisplayPort, BitPerfect),
        (kAudioDeviceTransportTypeThunderbolt, BitPerfect),
        (kAudioDeviceTransportTypeFireWire, BitPerfect),
        (
            kAudioDeviceTransportTypeBluetooth,
            altered(Alteration::Bluetooth),
        ),
        (
            kAudioDeviceTransportTypeBluetoothLE,
            altered(Alteration::Bluetooth),
        ),
        (
            kAudioDeviceTransportTypeAirPlay,
            altered(Alteration::AirPlay),
        ),
        (kAudioDeviceTransportTypeVirtual, not_known),
        (kAudioDeviceTransportTypeAggregate, not_known),
        (kAudioDeviceTransportTypeUnknown, not_known),
    ] {
        places.push((Some(transport), None, expected));
    }
    for (transport, source, expected) in places {
        let device = at_full_volume(Device::headphones()).connected_by(transport, source);
        let rig = without_ceiling(device);

        rig.play(&track);

        assert_eq!(next_poll(&rig), expected, "{transport:?} {source:?}");
    }
}

#[test]
fn so_ha_veredito_com_o_device_tomado() {
    let track = short_track();
    let rig = without_ceiling(at_full_volume(Device::headphones()));
    let status = rig.engine.status();
    assert_eq!(status.verdict(), None);

    rig.engine.load(track.path()).expect("deveria carregar");
    assert_eq!(status.verdict(), None, "carregar não confere nada");

    rig.engine.play().expect("deveria tocar");
    assert_eq!(status.verdict(), Some(BitPerfect));

    rig.pause();
    assert_eq!(status.verdict(), Some(BitPerfect));

    rig.engine.play().expect("deveria retomar");
    rig.listen_to_end();
    assert_eq!(rig.engine.state(), PlayerState::Finished);
    assert_eq!(status.verdict(), Some(BitPerfect));

    rig.engine.shutdown().expect("deveria devolver o device");
    assert_eq!(status.verdict(), None);
}

#[test]
fn a_partida_recusada_nao_deixa_o_veredito_da_faixa_anterior() {
    let track = short_track();
    let rig = without_ceiling(at_full_volume(Device::headphones()));
    rig.play(&track);
    rig.listen_to_end();
    assert_eq!(next_poll(&rig), BitPerfect);

    hal::when_hog_is_released(hal::take_by_other_app);
    rig.engine.play().expect_err("outro app tomou o device");

    assert_eq!(rig.engine.status().verdict(), None);
}

#[test]
fn o_veredito_e_o_da_faixa_que_toca() {
    let track = short_track();
    let lossy = track.stored_as(Container::Aac);
    let rig = without_ceiling(at_full_volume(Device::headphones()));

    rig.play(&lossy);
    assert_eq!(next_poll(&rig), altered(Alteration::LossyTrack));

    rig.play(&track);
    assert_eq!(next_poll(&rig), BitPerfect);

    // A curva só vale na próxima partida, e o veredito também.
    rig.engine.set_tuning(Some(flat_curve()));
    assert_eq!(next_poll(&rig), BitPerfect);
    rig.play(&track);
    assert_eq!(next_poll(&rig), altered(Alteration::Tuned));
}

#[test]
fn a_troca_de_modo_troca_o_veredito() {
    let track = Track::noise(Spec::stereo24(48_000, 40));
    let rig = without_ceiling(at_full_volume(Device::headphones()));
    rig.play(&track);
    rig.mac.listen(1);
    assert_eq!(next_poll(&rig), BitPerfect);

    for (mode, expected) in [
        (OutputMode::Shared, altered(Alteration::SharedMode)),
        (OutputMode::Exclusive, BitPerfect),
    ] {
        rig.engine.set_output_mode(mode).expect("deveria trocar");
        assert_eq!(rig.engine.state(), PlayerState::Playing);
        assert_eq!(next_poll(&rig), expected);
    }
}

#[test]
fn uma_falha_de_alimentacao_vale_ate_a_proxima_faixa() {
    /// Mais do que cabe no ring, e menos do que a faixa tem.
    const FOUR_SECONDS: u32 = 48_000 * 4;
    let track = Track::noise(Spec::stereo24(48_000, 60));
    let rig = without_ceiling(at_full_volume(Device::headphones()));
    rig.play(&track);

    rig.mac.request(FOUR_SECONDS, Pace::Now);
    assert_eq!(next_poll(&rig), altered(Alteration::Underrun));

    rig.play(&track);
    assert_eq!(next_poll(&rig), BitPerfect);
}

#[test]
fn estereo_num_device_que_so_tem_oito_canais_nao_se_afirma() {
    let layout = Layout::mixable(Sample::Int24).with_channels(8);
    let device = Device::publishing("HDMI simulado", &[48_000.0], &[layout]);
    let rig = without_ceiling(at_full_volume(device));

    rig.play(&short_track());

    assert_eq!(next_poll(&rig), unknown(Doubt::MoreThanTwoChannels));
}

#[test]
fn o_device_que_mudou_so_e_bit_perfect_depois_de_conferido() {
    let rig = without_ceiling(at_full_volume(Device::headphones()));
    let status = rig.engine.status();
    rig.play(&short_track());

    status.set_device_suspect(true);
    assert_eq!(status.verdict(), Some(unknown(Doubt::DeviceUnconfirmed)));

    assert_eq!(rig.engine.recover(), None);
    assert_eq!(status.verdict(), Some(BitPerfect));
}

/// Há DAC USB que só tem o volume de cada canal. Se o player não o vê, não pode dizer que ele não existe.
#[test]
fn o_volume_que_o_player_nao_ve_ou_nao_acompanha_nao_se_afirma() {
    let track = short_track();
    for (faults, volume, expected) in [
        (&[][..], None, BitPerfect),
        (&[Fault::VolumePerChannel][..], Some(1.0), HIDDEN_VOLUME),
        (&[Fault::VolumeAlsoPerChannel][..], Some(1.0), HIDDEN_VOLUME),
        (&[Fault::VolumeAlsoOnTheRight][..], Some(1.0), HIDDEN_VOLUME),
        (&[Fault::MuteUnreadable][..], Some(1.0), HIDDEN_VOLUME),
        (&[Fault::VolumeUnreadable][..], Some(1.0), HIDDEN_VOLUME),
        (&[Fault::ListenersRefused][..], Some(1.0), HIDDEN_VOLUME),
        (&[Fault::ListenersRefused][..], None, BitPerfect),
    ] {
        let rig = without_ceiling(Device::dac().with_volume(volume).with_faults(faults));
        rig.play(&track);
        assert_eq!(next_poll(&rig), expected, "{faults:?} {volume:?}");
    }
}

/// Sem ler o balanço, ou sem avisos do que o ouvinte muda no próprio aparelho, a tela não teria como saber.
#[test]
fn o_mudo_e_o_balanco_que_o_player_nao_acompanha_contam_como_o_volume() {
    let track = short_track();
    let only_mute = || Device::dac().with_volume(None).with_mute_control();
    let only_balance = || Device::dac().with_volume(None).with_balance(0.5);
    let silent = [Fault::ListenersRefused];
    for (device, expected) in [
        (only_mute(), BitPerfect),
        (only_balance(), BitPerfect),
        (
            only_balance().with_faults(&[Fault::BalanceUnreadable]),
            HIDDEN_VOLUME,
        ),
        (only_mute().with_faults(&silent), HIDDEN_VOLUME),
        (only_balance().with_faults(&silent), HIDDEN_VOLUME),
    ] {
        let rig = without_ceiling(device);
        rig.play(&track);
        assert_eq!(next_poll(&rig), expected);
    }
}

/// Um DAC com um lado mudo não toca a faixa inteira, e o mudo do device não diz nada.
#[test]
fn o_mudo_de_cada_canal_nao_se_afirma() {
    let device = Device::dac()
        .with_volume(None)
        .with_mute_control()
        .with_faults(&[Fault::MutePerChannel]);
    let rig = without_ceiling(device);
    rig.play(&short_track());
    assert_eq!(next_poll(&rig), HIDDEN_VOLUME);
}

/// O último mudo lido pode já não valer.
#[test]
fn o_mudo_que_deixa_de_responder_no_meio_da_faixa_nao_se_afirma() {
    let rig = without_ceiling(at_full_volume(Device::headphones()));
    rig.play(&short_track());
    assert_eq!(next_poll(&rig), BitPerfect);

    hal::hide_mute();

    assert_eq!(next_poll(&rig), HIDDEN_VOLUME);
}

#[test]
fn o_dac_mudo_nao_se_afirma_nem_sem_ter_volume() {
    let rig = without_ceiling(Device::dac().with_volume(None).muted());
    rig.play(&short_track());
    assert_eq!(next_poll(&rig), unknown(Doubt::ExternalMuted));
}

/// 99,8% é tão perto que o engine nem conta como mudança de volume, e já não é volume cheio.
#[test]
fn o_volume_mexido_por_fora_muda_o_veredito_no_proximo_poll() {
    let track = short_track();
    for (device, below, silenced) in [
        (
            Device::headphones(),
            VOLUME_OF_HEADPHONES,
            altered(Alteration::HeadphonesMuted),
        ),
        (
            Device::dac(),
            unknown(Doubt::ExternalVolume),
            unknown(Doubt::ExternalMuted),
        ),
    ] {
        let rig = without_ceiling(at_full_volume(device));
        rig.play(&track);
        assert_eq!(next_poll(&rig), BitPerfect);

        for (volume, muted, expected) in [
            (0.998, false, below),
            (1.0, false, BitPerfect),
            (1.0, true, silenced),
            (1.0, false, BitPerfect),
            (0.3, false, below),
            (0.3, true, silenced),
        ] {
            hal::turn_volume(volume, muted);
            assert_eq!(next_poll(&rig), expected, "{volume} {muted}");
        }
    }
}

/// O slider mostra o volume que o core publica: em 100% com o device em 99,8%, ele negaria o motivo que a
/// linha técnica dá.
#[test]
fn o_volume_que_a_tela_le_acompanha_a_passagem_pelos_100_por_cento() {
    let rig = without_ceiling(at_full_volume(Device::headphones()));
    rig.play(&short_track());
    assert_eq!(next_poll(&rig), BitPerfect);

    for (volume, expected) in [
        (0.998, VOLUME_OF_HEADPHONES),
        (1.0, BitPerfect),
        (0.998, VOLUME_OF_HEADPHONES),
    ] {
        hal::turn_volume(volume, false);
        assert_eq!(next_poll(&rig), expected);
        assert_eq!(rig.engine.status().volume(), Some(volume));
    }
}

/// O USB Audio deixa o volume passar de 0 dB. Nesse DAC, os 100% que o ouvinte vê já são ganho.
#[test]
fn em_100_por_cento_com_ganho_nao_se_afirma() {
    let gain = unknown(Doubt::GainAtFullVolume);
    let device = at_full_volume(Device::dac()).with_faults(&[Fault::GainAtFull]);
    let rig = without_ceiling(device);

    rig.play(&short_track());
    assert_eq!(next_poll(&rig), gain, "na partida");

    rig.engine.set_volume(0.5).expect("deveria ajustar");
    assert_eq!(next_poll(&rig), unknown(Doubt::ExternalVolume));

    hal::turn_volume(1.0, false);
    assert_eq!(next_poll(&rig), gain, "pelo próprio aparelho");
}

/// O fone do Mac tem um balanço à parte, e em 100% ele abaixa só um dos lados.
#[test]
fn o_balanco_fora_do_centro_nao_se_afirma() {
    let rig = without_ceiling(at_full_volume(Device::headphones()));
    rig.play(&short_track());
    assert_eq!(next_poll(&rig), BitPerfect);

    for (balance, expected) in [
        (0.4, unknown(Doubt::Balance)),
        (0.5, BitPerfect),
        (1.0, unknown(Doubt::Balance)),
    ] {
        hal::turn_balance(balance);
        assert_eq!(next_poll(&rig), expected, "{balance}");
    }

    rig.play(&short_track());
    assert_eq!(next_poll(&rig), unknown(Doubt::Balance), "já na partida");

    hal::turn_volume(0.3, false);
    assert_eq!(next_poll(&rig), VOLUME_OF_HEADPHONES);
}

#[test]
fn o_volume_mexido_na_tela_muda_o_veredito_sem_esperar_o_poll() {
    let rig = Rig::with(at_full_volume(Device::headphones()));
    let status = rig.engine.status();
    rig.play(&short_track());
    assert_eq!(
        status.verdict(),
        Some(VOLUME_OF_HEADPHONES),
        "o teto baixou a 50%"
    );

    rig.engine.set_volume(1.0).expect("deveria ajustar");
    assert_eq!(status.verdict(), Some(BitPerfect));

    rig.engine.set_volume(0.5).expect("deveria ajustar");
    assert_eq!(status.verdict(), Some(VOLUME_OF_HEADPHONES));
}

/// Sem os decibéis, o volume ainda se lê, e nada indica que 100% sejam ganho.
#[test]
fn o_device_que_nao_diz_os_decibeis_continua_com_veredito() {
    let device = at_full_volume(Device::dac()).with_faults(&[Fault::DecibelsUnreadable]);
    let rig = without_ceiling(device);
    let status = rig.engine.status();
    rig.play(&short_track());

    rig.engine.set_volume(0.5).expect("deveria ajustar");
    assert_eq!(status.verdict(), Some(unknown(Doubt::ExternalVolume)));

    rig.engine.set_volume(1.0).expect("deveria ajustar");
    assert_eq!(status.verdict(), Some(BitPerfect));
}

/// Sob suspeita, o pedido do slider fica guardado e não chega ao device. Se ela não se confirma, a tela volta
/// ao volume que o device tem, e a faixa seguinte não sobe de repente.
#[test]
fn o_volume_pedido_sob_suspeita_nao_vale_se_ela_nao_se_confirma() {
    let track = short_track();
    for (mode, device, expected) in [
        (
            OutputMode::Exclusive,
            Device::headphones(),
            VOLUME_OF_HEADPHONES,
        ),
        (
            OutputMode::Shared,
            Device::headphones(),
            altered(Alteration::SharedMode),
        ),
        (
            OutputMode::Exclusive,
            Device::dac().with_volume(None),
            BitPerfect,
        ),
    ] {
        let volume = device.settled().volume;
        let rig = Rig::with(device);
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        let status = rig.engine.status();
        rig.play(&track);
        status.set_device_suspect(true);
        rig.engine.set_volume(1.0).expect("deveria guardar");

        assert_eq!(rig.engine.recover(), None);

        assert_eq!(status.volume(), volume, "{mode:?}");
        assert_eq!(status.verdict(), Some(expected));
        rig.play(&track);
        assert_eq!(hal::settings().volume, volume, "{mode:?}");
    }
}

/// A tela lê o veredito no poll, e a partida segura o engine por centenas de milissegundos.
#[test]
fn a_tela_le_o_veredito_sem_esperar_o_comando_em_curso() {
    const PATIENCE: Duration = Duration::from_secs(10);
    let track = short_track();
    let _mac = SimulatedMac::with(at_full_volume(Device::headphones()));
    let player = AudioPlayer::new();
    player.append_tracks(vec![track.path().to_string()]);
    player.play().expect("deveria tocar");
    assert_eq!(
        player.snapshot().verdict,
        Some(VOLUME_OF_HEADPHONES),
        "o teto baixou a 50%"
    );
    player.set_volume(1.0).expect("deveria ajustar");
    assert_eq!(player.snapshot().verdict, Some(BitPerfect));

    let (send, during_the_start) = mpsc::channel();
    let screen = Arc::clone(&player);
    hal::when_hog_is_taken(move || {
        std::thread::spawn(move || send.send(screen.snapshot().verdict));
        let read = during_the_start.recv_timeout(PATIENCE);
        assert_eq!(read, Ok(None), "o device ainda não foi conferido");
    });
    player.select_track(0).expect("deveria tocar de novo");

    assert_eq!(player.snapshot().verdict, Some(BitPerfect));
}

/// O volume que o próprio player escreve ele sabe, mas não o que o ouvinte fizer depois no aparelho.
#[test]
fn sem_avisos_do_device_nem_o_volume_da_tela_se_afirma() {
    let device = at_full_volume(Device::headphones()).with_faults(&[Fault::ListenersRefused]);
    let rig = without_ceiling(device);
    rig.play(&short_track());

    rig.engine.set_volume(1.0).expect("deveria ajustar");

    assert_eq!(next_poll(&rig), HIDDEN_VOLUME);
}
