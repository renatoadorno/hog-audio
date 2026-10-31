#![allow(dead_code)]

use hog_audio::api::Snapshot;
use hog_audio::output_mode::OutputMode;
use hog_audio::transitions::PlayerState;

/// Caminho de uma fixture de `testdata/` na raiz do repositório. Reprova se ela não existir:
/// um teste que depende de fixture não pode passar sem exercitá-la.
pub fn fixture(name: &str) -> String {
    let path = format!("{}/../../../testdata/{name}", env!("CARGO_MANIFEST_DIR"));
    assert!(
        std::path::Path::new(&path).exists(),
        "fixture ausente: {path}\nrode `make fixtures` na raiz do repositório"
    );
    path
}

/// No exclusivo, com o hog seguro nos estados em que o device fica retido.
pub fn snapshot(
    state: PlayerState,
    elapsed: f64,
    underruns: u64,
    current: Option<u32>,
    queue_len: u32,
) -> Snapshot {
    let held = matches!(
        state,
        PlayerState::Playing | PlayerState::Paused | PlayerState::Finished
    );
    Snapshot {
        elapsed_seconds: elapsed,
        underruns,
        current_index: current,
        queue_len,
        ..snapshot_in_mode(state, OutputMode::Exclusive, held)
    }
}

pub fn snapshot_in_mode(state: PlayerState, output_mode: OutputMode, hog_held: bool) -> Snapshot {
    Snapshot {
        state,
        elapsed_seconds: 0.0,
        total_seconds: 208.7,
        underruns: 0,
        volume_scalar: Some(0.5),
        muted: false,
        current_index: Some(0),
        queue_len: 1,
        queue_version: 0,
        device_suspect: false,
        problem_seq: 0,
        output_mode,
        hog_held,
    }
}
