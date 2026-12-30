//! Núcleo do hog-audio: decodificação, ring buffer e controle do device, que aplicam as regras do
//! `audio-domain`. Tanto a CLI quanto a interface gráfica consomem esta biblioteca; nenhuma das duas
//! fala com o Core Audio diretamente.

// Na raiz porque o clippy ignora esta exceção num módulo. A produção continua coberta: ela também
// é compilada sem `test`.
#![cfg_attr(
    test,
    expect(
        clippy::disallowed_macros,
        reason = "nos testes, o `matches!` só confere a variante dentro do `assert!`"
    )
)]

// O engine já chama este crate pelo nome de fora, para mudar de crate sem ser editado.
extern crate self as audio_hal;

// As regras moram no `audio-domain`, e quem está neste crate as alcança como se fossem dele.
pub use audio_domain::{
    bit_perfect, format, output_mode, queue, recovery, requested_volume, status, transitions,
    tuning, volume,
};

pub mod device;
pub mod device_watch;
pub mod engine;
pub mod ffi;
pub mod fixtures;
pub mod interrupt;
pub mod playback;
pub mod ring;
pub mod source;
pub mod timings;
