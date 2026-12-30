//! As regras puras do player: aqui se decide, e quem age no hardware, no arquivo e nas threads são os outros
//! crates. Não conhece o Core Audio nem o uniffi, e cada regra se prova só com o teste ao lado dela.

#![forbid(unsafe_code)]

pub mod bit_perfect;
pub mod format;
pub mod output_mode;
pub mod queue;
pub mod recovery;
pub mod requested_volume;
pub mod status;
pub mod transitions;
pub mod tuning;
pub mod volume;
