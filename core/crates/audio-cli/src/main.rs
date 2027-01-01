#![forbid(unsafe_code)]

use audio_hal::interrupt;

fn main() {
    interrupt::install();
    std::process::exit(audio_cli::run(std::env::args().skip(1)));
}
