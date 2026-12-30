//! O outro lado da trava do device simulado: a biblioteca que o app liga não pode levá-lo.
//!
//! O `nm` da Apple não lê a `.a` do Rust, e a resposta vazia pareceria aprovação. Por isso o que se confere é um
//! executável já ligado à biblioteca: este.

#![cfg(test)]

use std::hint::black_box;

use audio_simulated_device::{HAL_FUNCTIONS, system_hal_functions};
use hog_audio::api::{AudioPlayer, PlayerError};

#[test]
fn a_biblioteca_do_app_continua_ligada_ao_core_audio_do_sistema() {
    // Só o endereço, sem tocar nada: o linker descarta o que ninguém usa, e o `play` alcança todas as funções do HAL.
    let play: fn(&AudioPlayer) -> Result<(), PlayerError> = AudioPlayer::play;
    black_box(play);

    let executable = std::env::current_exe().expect("o executável do teste");
    let functions = system_hal_functions(&executable.to_string_lossy());

    assert_eq!(functions.expect("os imports deste teste"), HAL_FUNCTIONS);
}
