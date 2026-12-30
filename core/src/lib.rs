//! Núcleo do hog-audio: decodificação, negociação de formato, ring buffer e controle do
//! device em modo exclusivo. Tanto a CLI quanto a interface gráfica consomem esta
//! biblioteca; nenhuma das duas fala com o Core Audio diretamente.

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

// As regras moram no `audio-domain`, e quem está neste crate as alcança como se fossem dele.
pub use audio_domain::{format, output_mode, queue, transitions, volume};

pub mod api;
pub mod bit_perfect;
pub mod device;
pub mod device_watch;
pub mod engine;
pub mod ffi;
pub mod fixtures;
pub mod playback;
pub mod recovery;
mod remote;
pub mod requested_volume;
pub mod ring;
pub mod source;
pub mod status;
pub mod timings;
pub mod tuning;
