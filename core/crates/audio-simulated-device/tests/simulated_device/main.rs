//! O player inteiro, do arquivo ao callback, contra um device simulado.
//!
//! O engine, a aquisição, o ring e o `io_proc` são os de produção; de mentira é só o Core Audio que
//! fala com o device (`hal`). Os `tools/verify*` não cobrem isto: eles rodam em `--dump`, que pula
//! o `io_proc`. Nada aqui toma um device nem faz som: `isolation` aborta o executável se ele puder.

#![cfg(test)]

mod acquisition;
mod assumed;
mod callback;
mod cli;
mod commands;
mod device;
mod devices;
mod failures;
mod hal;
mod incomplete;
mod isolation;
mod mac;
mod negotiation;
mod properties;
mod replaced;
mod resolutions;
mod track;
mod verdict;
mod volume;
mod whole_track;
