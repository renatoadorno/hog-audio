//! Núcleo do hog-audio: decodificação, negociação de formato, ring buffer e controle do
//! device em modo exclusivo. Tanto a CLI quanto a interface gráfica consomem esta
//! biblioteca; nenhuma das duas fala com o Core Audio diretamente.

uniffi::setup_scaffolding!();

pub mod api;
pub mod device;
pub mod device_watch;
pub mod engine;
pub mod ffi;
pub mod fixtures;
pub mod format;
pub mod output_mode;
pub mod playback;
pub mod queue;
pub mod recovery;
pub mod ring;
pub mod source;
pub mod status;
pub mod timings;
pub mod transitions;
pub mod tuning;
pub mod volume;
