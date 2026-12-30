//! O que fala com o Core Audio: a decodificação, o ring buffer, o callback e o controle do device, que aplicam as
//! regras do `audio-domain`. Quem comanda é o `audio-engine`.

pub mod device;
pub mod device_watch;
pub mod ffi;
pub mod fixtures;
pub mod interrupt;
pub mod playback;
pub mod ring;
pub mod source;
