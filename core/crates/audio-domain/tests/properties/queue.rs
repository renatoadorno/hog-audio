//! A fila, contra um passo de cada vez e contra uma lista de verdade.

use audio_domain::queue::{
    QueueAction, RESTART_THRESHOLD_SECONDS, after_removal, next_playable, on_finished, on_navigate,
    on_next, on_previous,
};
use proptest::prelude::*;

/// Uma fila com uma faixa carregada: o tamanho e a posição.
fn loaded_queues() -> impl Strategy<Value = (usize, usize)> {
    (1..40usize).prop_flat_map(|len| (Just(len), 0..len))
}

/// Dos dois lados do limite que separa voltar de rebobinar.
fn elapsed_times() -> impl Strategy<Value = f64> {
    prop_oneof![
        0.0..RESTART_THRESHOLD_SECONDS,
        Just(RESTART_THRESHOLD_SECONDS),
        RESTART_THRESHOLD_SECONDS..600.0,
    ]
}

/// Onde param os cliques dados um a um, e o que o último que valeu pediu. A faixa carregada ou rebobinada
/// recomeça do zero.
fn one_click_at_a_time(
    current: usize,
    len: usize,
    elapsed: f64,
    steps: i32,
) -> Option<QueueAction> {
    let (mut current, mut elapsed) = (current, elapsed);
    let mut last = None;
    for _ in 0..steps.unsigned_abs() {
        let action = if steps > 0 {
            on_next(Some(current), len)
        } else {
            on_previous(Some(current), elapsed)
        };
        let Some(action) = action else { break };
        if let QueueAction::Load(index) = action {
            current = index;
        }
        elapsed = 0.0;
        last = Some(action);
    }
    last
}

proptest! {
    #[test]
    fn varios_cliques_juntos_param_onde_parariam_um_a_um(
        (len, current) in loaded_queues(), elapsed in elapsed_times(), steps in -60..60i32,
    ) {
        prop_assert_eq!(
            on_navigate(Some(current), len, elapsed, steps),
            one_click_at_a_time(current, len, elapsed, steps)
        );
    }

    #[test]
    fn nenhum_deslocamento_sai_da_fila(
        (len, current) in loaded_queues(), elapsed in elapsed_times(), steps in any::<i32>(),
    ) {
        if let Some(QueueAction::Load(index)) = on_navigate(Some(current), len, elapsed, steps) {
            prop_assert!(index < len && index != current);
        }
    }

    /// Deixada tocar, a fila passa uma vez por cada faixa que falta, na ordem, e para.
    #[test]
    fn a_fila_toca_cada_faixa_uma_vez_e_para((len, start) in loaded_queues()) {
        let mut played = vec![start];
        loop {
            let current = *played.last().expect("começa com uma");
            match on_finished(Some(current), len) {
                Some(QueueAction::Load(next)) if played.len() <= len => played.push(next),
                action => {
                    prop_assert_eq!(action, Some(QueueAction::Stop));
                    break;
                }
            }
        }
        prop_assert_eq!(played, (start..len).collect::<Vec<_>>());
    }

    #[test]
    fn a_proxima_que_toca_e_a_primeira_que_nao_se_pula(
        unplayable in proptest::collection::vec(any::<bool>(), 0..30),
        from in 0..35usize,
        unmarked in 0..5usize,
    ) {
        // A faixa que ninguém marcou toca.
        let len = unplayable.len() + unmarked;
        let skipped = |index: usize| unplayable.get(index) == Some(&true);
        let found = next_playable(from, &unplayable, len);
        if let Some(index) = found {
            prop_assert!((from..len).contains(&index) && !skipped(index));
        }
        for index in from..found.unwrap_or(len) {
            prop_assert!(skipped(index), "pulou a {index}, que toca");
        }
    }

    /// Remover uma faixa que não é a atual nunca troca a que está carregada; remover a atual deixa no lugar dela a
    /// que vinha depois.
    #[test]
    fn remover_uma_faixa_nao_troca_a_que_esta_carregada(
        (len, current) in loaded_queues(), removed in any::<prop::sample::Index>(),
    ) {
        let removed = removed.index(len);
        let mut tracks: Vec<usize> = (0..len).collect();
        tracks.remove(removed);

        let (now, was_current) = after_removal(Some(current), removed, tracks.len());

        prop_assert_eq!(was_current, removed == current);
        let expected = if was_current { current + 1 } else { current };
        let expected = (expected < len).then_some(expected);
        prop_assert_eq!(now.map(|index| tracks[index]), expected);
    }
}
