//! O `Playback` que o callback lê. O Core Audio o recebe como ponteiro cru e não conta referência: quem o mantém
//! vivo é o `HoggedDevice`. Aqui ninguém mais o segura, para um teste reprovar se ele o soltar cedo.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

use audio_domain::status::SharedStatus;
use audio_hal::device::{HoggedDevice, query_default_output_device};
use audio_hal::playback::{Playback, PlaybackReader};

use crate::device::{BLOCK, Device, Fault};
use crate::hal::{self, Write};
use crate::mac::SimulatedMac;

/// No compartilhado, em que a soltura só para e destrói o callback.
fn hold_default_output() -> HoggedDevice {
    let device = query_default_output_device().expect("a saída simulada");
    let mut held = HoggedDevice::new();
    held.acquire_shared(&device, device.nominal_rate, &device.physical_formats[0])
        .expect("deveria segurar o device");
    held
}

/// Música para todos os blocos que um teste daqui pede, e quem diz se alguém ainda a segura.
fn music_for(held: &HoggedDevice) -> (PlaybackReader, Weak<Playback>) {
    const BLOCKS: u32 = 8;
    let client = held.stream_format();
    let music = vec![1; (BLOCKS * BLOCK * client.mBytesPerFrame) as usize];
    let status = Arc::new(SharedStatus::new());
    let (playback, mut writer, reader) = Playback::new(music.len(), &client, false, 0, status);
    assert_eq!(writer.write(&music), music.len());
    (reader, Arc::downgrade(&playback))
}

#[test]
fn o_device_segura_o_que_o_callback_le_ate_o_callback_ser_destruido() {
    let mac = SimulatedMac::with(Device::headphones());
    let mut held = hold_default_output();
    let (reader, alive) = music_for(&held);

    held.start(reader).expect("deveria tocar");
    mac.listen(1);
    held.stop();
    assert_eq!(alive.strong_count(), 1, "a retomada religa o callback");
    held.resume().expect("deveria retomar");
    mac.listen(1);

    let at_destruction = Arc::new(AtomicUsize::new(0));
    hal::when_callback_is_destroyed({
        let (alive, at_destruction) = (alive.clone(), Arc::clone(&at_destruction));
        move || at_destruction.store(alive.strong_count(), Ordering::Release)
    });
    held.finish().expect("deveria soltar");

    assert_eq!(at_destruction.load(Ordering::Acquire), 1, "solto cedo");
    assert_eq!(alive.strong_count(), 0, "ninguém mais o lê");
}

/// Com o callback ainda registrado, perder a memória é o único jeito de ele não ler o que já foi liberado.
#[test]
fn o_playback_so_e_vazado_quando_o_callback_nao_foi_destruido() {
    let cases: [(&[Fault], usize); 5] = [
        (&[Fault::StopRefused], 0),
        (&[Fault::StartRefused], 0),
        (&[Fault::DestroyRefused], 1),
        (&[Fault::StopRefused, Fault::DestroyRefused], 1),
        (&[Fault::StartRefused, Fault::DestroyRefused], 1),
    ];
    for (faults, left) in cases {
        let mac = SimulatedMac::with(Device::headphones().with_faults(faults));
        let mut held = hold_default_output();
        let (reader, alive) = music_for(&held);
        let started = held.start(reader);
        assert_eq!(started.is_ok(), !faults.contains(&Fault::StartRefused));

        drop(held);

        assert_eq!(alive.strong_count(), left, "{faults:?}");
        if faults == [Fault::StopRefused, Fault::DestroyRefused] {
            mac.listen(1);
        }
    }
}

/// Tomado por cima, o device mudaria de formato com o callback correndo, e a soltura não devolveria o hog.
#[test]
fn o_device_ja_seguro_no_compartilhado_nao_e_tomado_no_exclusivo() {
    let mac = SimulatedMac::with(Device::headphones());
    let device = query_default_output_device().expect("a saída simulada");
    let mut held = hold_default_output();
    let (reader, _) = music_for(&held);
    held.start(reader).expect("deveria tocar");

    let error = held
        .acquire(&device, device.nominal_rate, &device.physical_formats[0])
        .expect_err("ele já está seguro");

    assert!(error.contains("já foi tomado"), "{error}");
    assert_eq!(hal::writes(), [Write::RegisterCallback, Write::Start]);
    mac.listen(1);
}

#[test]
fn o_segundo_start_e_recusado_e_o_primeiro_continua_tocando() {
    let mac = SimulatedMac::with(Device::headphones());
    let mut held = hold_default_output();
    let (first, first_alive) = music_for(&held);
    let (second, second_alive) = music_for(&held);
    held.start(first).expect("deveria tocar");

    let error = held.start(second).expect_err("já há um callback");

    assert!(error.contains("já tem um callback registrado"), "{error}");
    assert_eq!(hal::writes(), [Write::RegisterCallback, Write::Start]);
    assert_eq!(first_alive.strong_count(), 1);
    assert_eq!(second_alive.strong_count(), 0);
    mac.listen(1);
}
