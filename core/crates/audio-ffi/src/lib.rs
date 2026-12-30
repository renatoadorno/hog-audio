//! A fachada do core para o app em Swift, pelo uniffi. Por aqui passam só controle e estado, nunca áudio.

// Na raiz porque o clippy ignora esta exceção num módulo. A produção continua coberta: ela também
// é compilada sem `test`.
#![cfg_attr(
    test,
    expect(
        clippy::disallowed_macros,
        reason = "nos testes, o `matches!` só confere a variante dentro do `assert!`"
    )
)]

uniffi::setup_scaffolding!();

pub mod api;
mod remote;
