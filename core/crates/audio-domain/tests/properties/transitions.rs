//! A máquina de estados, depois de qualquer sequência de comandos.

use audio_domain::transitions::{Command, PlayerState, next_state};
use proptest::prelude::*;
use proptest::sample::select;

fn states() -> impl Strategy<Value = PlayerState> {
    select(vec![
        PlayerState::Idle,
        PlayerState::Loaded,
        PlayerState::Playing,
        PlayerState::Paused,
        PlayerState::Finished,
        PlayerState::Failed,
    ])
}

fn commands() -> impl Strategy<Value = Command> {
    select(vec![
        Command::Load,
        Command::Play,
        Command::Pause,
        Command::Stop,
        Command::DeviceLost,
        Command::DeviceReleased,
    ])
}

/// O comando recusado não muda o estado.
fn after(state: PlayerState, commands: &[Command]) -> PlayerState {
    let mut state = state;
    for &command in commands {
        state = next_state(state, command).unwrap_or(state);
    }
    state
}

proptest! {
    /// Nem perder o device, nem carregar outra faixa: música só começa quando o ouvinte pede.
    #[test]
    fn so_o_play_faz_tocar(state in states(), command in commands()) {
        if next_state(state, command) == Ok(PlayerState::Playing) {
            prop_assert_eq!(command, Command::Play);
        }
    }

    #[test]
    fn repetir_um_comando_aceito_nao_muda_nada(state in states(), command in commands()) {
        if let Ok(next) = next_state(state, command) {
            prop_assert_eq!(next_state(next, command), Ok(next));
        }
    }

    #[test]
    fn de_onde_estiver_carregar_e_dar_play_toca(
        state in states(), before in proptest::collection::vec(commands(), 0..20),
    ) {
        let state = after(state, &before);
        prop_assert_eq!(after(state, &[Command::Load, Command::Play]), PlayerState::Playing);
    }

    /// O device some quando quer: não há estado em que isso seja um erro, nem em que a música continue.
    #[test]
    fn sem_o_device_nada_fica_tocando(
        state in states(),
        before in proptest::collection::vec(commands(), 0..20),
        loss in select(vec![Command::DeviceLost, Command::DeviceReleased, Command::Stop]),
    ) {
        let state = after(state, &before);
        let left = next_state(state, loss);
        prop_assert!(left.is_ok_and(|left| left != PlayerState::Playing));
    }

    /// Só a partida que falha leva a `Failed`, e quem o grava é o engine.
    #[test]
    fn nenhum_comando_inventa_uma_falha(
        before in proptest::collection::vec(commands(), 0..20),
    ) {
        prop_assert_ne!(after(PlayerState::Idle, &before), PlayerState::Failed);
    }
}
