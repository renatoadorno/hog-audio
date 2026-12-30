//! A CLI inteira, dos argumentos ao código de saída, sem tomar o device de verdade. A ajuda e os argumentos
//! recusados estão em `command_line.rs`, no `audio-cli`.

use std::path::PathBuf;

use crate::device::{Device, Sample};
use crate::hal::{self, Write};
use crate::mac::{SimulatedMac, assert_only_silence_after, assert_same, wait_until};
use crate::track::{Container, Spec, Track, new_path};

/// O arquivo do `--dump`, que some junto com ele. A CLI que recusa a faixa nem o cria.
struct Dump(PathBuf);

impl Dump {
    fn new() -> Self {
        Self(new_path("raw"))
    }

    fn path(&self) -> &str {
        self.0.to_str().expect("o caminho do teste é UTF-8")
    }

    fn bytes(&self) -> Vec<u8> {
        std::fs::read(&self.0).expect("a CLI deveria ter gravado o dump")
    }
}

impl Drop for Dump {
    fn drop(&mut self) {
        if self.0.exists()
            && let Err(error) = std::fs::remove_file(&self.0)
        {
            eprintln!("sobrou {}: {error}", self.0.display());
        }
    }
}

fn run(mac: &SimulatedMac, args: &[&str]) -> i32 {
    mac.listen_while(|| audio_cli::run(args.iter().map(ToString::to_string)))
}

#[test]
fn a_cli_toca_a_faixa_inteira_devolve_o_device_e_sai_com_0() {
    let track = Track::noise(Spec::stereo24(96_000, 5));
    let mac = SimulatedMac::with(Device::headphones());
    let before = hal::settings();

    assert_eq!(run(&mac, &[track.path()]), 0);

    assert_only_silence_after(&mac.heard(), &track.in_stereo(Sample::Float32));
    assert_eq!(hal::settings(), before);
}

#[test]
fn o_dump_grava_a_musica_a_partir_do_frame_pedido_e_sai_com_0() {
    const START: usize = 1_001;
    const FRAME: usize = 8;
    let track = Track::noise(Spec::stereo24(96_000, 5));
    let dump = Dump::new();
    let mac = SimulatedMac::with(Device::headphones());

    let start = START.to_string();
    let code = run(
        &mac,
        &["--dump", dump.path(), "--start-at", &start, track.path()],
    );

    assert_eq!(code, 0);
    let music = track.in_stereo(Sample::Float32);
    assert_same(&dump.bytes(), &music[START * FRAME..]);
    assert!(mac.heard().is_empty(), "o dump não toca");
}

/// Tomar o device cala os outros apps, e é o que o ouvinte recusa com `--shared`.
#[test]
fn com_shared_a_cli_nao_toma_o_device() {
    let track = Track::noise(Spec::stereo24(96_000, 2));
    let dump = Dump::new();
    let to_disk = ["--dump", dump.path()];
    for output in [&[][..], &to_disk] {
        for (mode, takes_device) in [(&[][..], true), (&["--shared"], false)] {
            let mac = SimulatedMac::with(Device::headphones());
            let args = [mode, output, &[track.path()]].concat();

            assert_eq!(run(&mac, &args), 0, "{args:?}");

            let took = hal::writes().contains(&Write::TakeHog);
            assert_eq!(took, takes_device, "{args:?}");
        }
    }
}

#[test]
fn a_faixa_que_acaba_antes_da_hora_sai_com_1_tocando_e_no_dump() {
    let track = Track::noise(Spec::stereo24(44_100, 80)).stored_as(Container::Flac);
    track.damage_file(0.5, |bytes, at| bytes[at] ^= 0x10);
    let dump = Dump::new();
    for output in [&[][..], &["--dump", dump.path()]] {
        let mac = SimulatedMac::with(Device::headphones());
        let args = [output, &[track.path()]].concat();
        assert_eq!(run(&mac, &args), 1, "{args:?}");
    }
    let (music, saved) = (track.in_stereo(Sample::Float32), dump.bytes());
    assert!(!saved.is_empty() && saved.len() < music.len());
    assert_same(&saved, &music[..saved.len()]);
}

#[test]
fn o_device_que_outro_app_toma_no_meio_da_musica_sai_com_1() {
    let track = Track::noise(Spec::stereo24(44_100, 200));
    let mac = SimulatedMac::with(Device::headphones());

    let code = std::thread::scope(|threads| {
        threads.spawn(|| {
            wait_until("a CLI não começou a tocar", || !mac.heard().is_empty());
            hal::take_by_other_app();
        });
        run(&mac, &[track.path()])
    });

    assert_eq!(code, 1);
    let music = track.in_stereo(Sample::Float32);
    assert!(mac.heard().len() < music.len(), "a faixa tocou inteira");
}

#[test]
fn o_que_nao_chega_a_tocar_sai_com_1() {
    let track = Track::noise(Spec::stereo24(96_000, 2));
    let after_the_end = (track.spec.frames + 1).to_string();
    for args in [
        &["nao-existe.flac"][..],
        &["--info", "nao-existe.flac"],
        &["--start-at", &after_the_end, track.path()],
        &["--dump", "/nao-existe/saida.raw", track.path()],
    ] {
        let mac = SimulatedMac::with(Device::headphones());
        assert_eq!(run(&mac, args), 1, "{args:?}");
        assert!(mac.heard().is_empty(), "{args:?}");
    }
    let mac = SimulatedMac::with(Device::headphones());
    hal::take_by_other_app();
    assert_eq!(run(&mac, &[track.path()]), 1, "o device tem outro dono");
}

#[test]
fn o_info_sai_com_0_sem_mexer_no_device() {
    let track = Track::noise(Spec::stereo24(96_000, 2));
    let mac = SimulatedMac::with(Device::headphones());

    assert_eq!(run(&mac, &["--info", track.path()]), 0);

    assert_eq!(hal::writes(), []);
}
