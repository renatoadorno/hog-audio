//! O engine do player: a partida, os comandos, a fila e a troca de modo, sobre as regras do `audio-domain` e o
//! device do `audio-hal`.

#![forbid(unsafe_code)]
// Na raiz porque o clippy ignora esta exceção num módulo. A produção continua coberta: ela também
// é compilada sem `test`.
#![cfg_attr(
    test,
    expect(
        clippy::disallowed_macros,
        reason = "nos testes, o `matches!` só confere a variante dentro do `assert!`"
    )
)]

pub mod engine;
pub mod timings;
