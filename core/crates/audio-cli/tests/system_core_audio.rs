//! O outro lado da trava do device simulado: o player que o usuário roda não pode ficar ligado a ele.

#![cfg(test)]

use audio_simulated_device::{HAL_FUNCTIONS, system_hal_functions};

#[test]
fn a_cli_continua_ligada_ao_core_audio_do_sistema() {
    let functions = system_hal_functions(env!("CARGO_BIN_EXE_hog-audio"));

    assert_eq!(functions.expect("os imports da CLI"), HAL_FUNCTIONS);
}
