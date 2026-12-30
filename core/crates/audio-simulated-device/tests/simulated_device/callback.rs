//! O `Playback` que o callback lê. O Core Audio o recebe como ponteiro cru e não conta referência: quem o mantém
//! vivo é o `HoggedDevice`. Aqui ninguém mais o segura, para um teste reprovar se ele o soltar cedo.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use audio_domain::status::SharedStatus;
use audio_hal::device::{HoggedDevice, query_default_output_device};
use audio_hal::playback::Playback;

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

/// Música para todos os blocos que um teste daqui pede.
fn music_for(held: &HoggedDevice) -> Arc<Playback> {
    const BLOCKS: u32 = 8;
    let client = held.stream_format();
    let music = vec![1; (BLOCKS * BLOCK * client.mBytesPerFrame) as usize];
    let status = Arc::new(SharedStatus::new());
    let playback = Playback::new(music.len(), &client, false, 0, status);
    assert_eq!(playback.ring.write(&music), music.len());
    Arc::new(playback)
}

#[test]
fn o_device_segura_o_que_o_callback_le_ate_o_callback_ser_destruido() {
    let mac = SimulatedMac::with(Device::headphones());
    let mut held = hold_default_output();
    let playback = music_for(&held);
    let alive = Arc::downgrade(&playback);

    held.start(playback).expect("deveria tocar");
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

/// Com o callback talvez vivo, perder a memória é o único jeito de ele não ler o que já foi liberado.
#[test]
fn o_playback_so_e_vazado_quando_nem_a_parada_nem_a_destruicao_funcionam() {
    let cases: [(&[Fault], usize); 3] = [
        (&[Fault::StopRefused], 0),
        (&[Fault::DestroyRefused], 0),
        (&[Fault::StopRefused, Fault::DestroyRefused], 1),
    ];
    for (faults, left) in cases {
        let mac = SimulatedMac::with(Device::headphones().with_faults(faults));
        let mut held = hold_default_output();
        let playback = music_for(&held);
        let alive = Arc::downgrade(&playback);
        held.start(playback).expect("deveria tocar");

        drop(held);

        assert_eq!(alive.strong_count(), left, "{faults:?}");
        if left > 0 {
            mac.listen(1);
        }
    }
}

/// O segundo registro soltaria o `Playback` do primeiro com o callback dele ainda vivo.
#[test]
fn o_segundo_start_e_recusado_e_o_primeiro_continua_tocando() {
    let mac = SimulatedMac::with(Device::headphones());
    let mut held = hold_default_output();
    let (first, second) = (music_for(&held), music_for(&held));
    let (first_alive, second_alive) = (Arc::downgrade(&first), Arc::downgrade(&second));
    held.start(first).expect("deveria tocar");

    let error = held.start(second).expect_err("já há um callback");

    assert!(error.contains("já tem um callback registrado"), "{error}");
    assert_eq!(hal::writes(), [Write::RegisterCallback, Write::Start]);
    assert_eq!(first_alive.strong_count(), 1);
    assert_eq!(second_alive.strong_count(), 0);
    mac.listen(1);
}
