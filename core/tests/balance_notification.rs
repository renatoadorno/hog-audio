//! O aviso do balanço num device de verdade. Em 100%, o veredito só deixa de afirmar bit-perfect quando o
//! ouvinte mexe no balanço se o macOS avisar (ADR 0008), e o device simulado só prova o que o player faz com o
//! aviso.
//!
//! Move o balanço da saída padrão e o devolve. Não toma o device nem toca som.
//!
//! `cargo nextest run --profile hardware --run-ignored only --test balance_notification`

#![cfg(test)]

use std::time::Duration;

use coreaudio_sys::*;
use hog_audio::device::{live_balance, query_default_output_device, settled_default_output};
use hog_audio::device_watch::{WatchState, Watched, watch};
use hog_audio::ffi::{property_address, set_property};

const SAME: f32 = 0.005;

fn write_balance(device: AudioObjectID, balance: f32) {
    let address = property_address(
        kAudioDevicePropertyStereoPan,
        kAudioObjectPropertyScopeOutput,
    );
    let status = set_property(device, &address, &balance);
    assert_eq!(status, 0, "o device recusou o balanço em {balance}");
}

/// Devolve o balanço que encontrou, inclusive num pânico.
struct RestoreBalance {
    device: AudioObjectID,
    original: f32,
}

impl Drop for RestoreBalance {
    fn drop(&mut self) {
        let address = property_address(
            kAudioDevicePropertyStereoPan,
            kAudioObjectPropertyScopeOutput,
        );
        for _ in 0..20 {
            set_property(self.device, &address, &self.original);
            std::thread::sleep(Duration::from_millis(50));
            if live_balance(self.device).is_some_and(|now| (now - self.original).abs() < SAME) {
                return;
            }
        }
        eprintln!("aviso: não consegui devolver o balanço a {}", self.original);
    }
}

fn moving_to_is_notified(device: AudioObjectID, state: &WatchState, target: f32) {
    let seen = state.generation(Watched::Balance);

    write_balance(device, target);

    assert!(
        state.wait_for_change(Watched::Balance, seen, Duration::from_secs(2)),
        "o macOS não avisou que o balanço foi a {target}"
    );
    let now = live_balance(device).expect("o balanço ainda existe");
    assert!(
        (now - target).abs() < SAME,
        "ficou em {now}, e não {target}"
    );
}

#[test]
#[ignore = "move o balanço da saída de verdade"]
fn mexer_no_balanco_avisa_o_player() {
    assert!(
        settled_default_output(None).is_some(),
        "a saída padrão não assentou"
    );
    let device = query_default_output_device().expect("a saída padrão");
    let original = live_balance(device.id).expect("a saída precisa ter balanço");
    assert!(!original.is_nan(), "o balanço não se lê");
    let state = watch(device.id, device.stream_id).expect("os listeners");
    let _restore = RestoreBalance {
        device: device.id,
        original,
    };
    let aside = if original < 0.5 {
        original + 0.1
    } else {
        original - 0.1
    };

    moving_to_is_notified(device.id, &state, aside);
    moving_to_is_notified(device.id, &state, original);
}
