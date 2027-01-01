//! O executável que o usuário roda, até onde ele não fala com o Core Audio: a ajuda e os argumentos que ele recusa.
//! A CLI tocando e gravando está em `simulated_device/cli.rs`, no `audio-simulated-device`.
//!
//! A faixa daqui não existe: se um argumento inválido passar, a CLI acusa o arquivo em vez de tocar.

#![cfg(test)]

use std::time::Duration;

use assert_cmd::Command;
use assert_cmd::assert::Assert;
use predicates::str::{contains, is_empty, starts_with};

const MISSING_TRACK: &str = "nao-existe.flac";

/// O código de saída de quem não chegou a abrir a faixa.
const REFUSED: i32 = 2;

fn run(args: &[&str]) -> Assert {
    Command::new(env!("CARGO_BIN_EXE_hog-audio"))
        .args(args)
        .timeout(Duration::from_secs(20))
        .assert()
}

#[test]
fn a_ajuda_sai_no_erro_com_o_codigo_2() {
    for args in [
        &["--help"][..],
        &["-h"],
        &["--info", "--help", MISSING_TRACK],
        &[],
        &["--shared"],
        &[MISSING_TRACK, "outra.flac"],
    ] {
        run(args)
            .code(REFUSED)
            .stdout(is_empty())
            .stderr(starts_with("uso: hog-audio "));
    }
}

#[test]
fn a_ajuda_cita_toda_opcao_que_a_cli_aceita() {
    let mut help = run(&["--help"]);
    for option in [
        "--info",
        "--shared",
        "--volume V",
        "--max-volume V",
        "--tuning CURVA",
        "--dump ARQUIVO",
        "--pause-at N",
        "--start-at N",
    ] {
        help = help.stderr(contains(format!("\n  {option} ")));
    }
}

#[test]
fn a_opcao_sem_o_valor_e_recusada_com_o_que_falta() {
    for (option, missing) in [
        ("--dump", "um caminho de arquivo"),
        ("--tuning", "o caminho de uma curva"),
        ("--pause-at", "um número de frames"),
        ("--start-at", "um número de frames"),
        ("--volume", "um valor"),
        ("--max-volume", "um valor"),
    ] {
        refuses(
            &[MISSING_TRACK, option],
            &format!("erro: {option} exige {missing}\n"),
        );
    }
}

#[test]
fn o_valor_que_nao_serve_e_recusado() {
    for option in ["--pause-at", "--start-at"] {
        for value in ["dez", "-1", "1.5", ""] {
            refuses(
                &[option, value, MISSING_TRACK],
                &format!("erro: {option} espera um número inteiro de frames\n"),
            );
        }
    }
    for option in ["--volume", "--max-volume"] {
        for value in ["alto", "101%", "-1%", "+3dB", ""] {
            refuses(&[option, value, MISSING_TRACK], "erro: ");
        }
    }
    refuses(
        &["--max-volume", "-18dB", MISSING_TRACK],
        "erro: --max-volume aceita só porcentagem\n",
    );
}

#[test]
fn a_curva_que_nao_da_para_ler_e_recusada_pelo_nome() {
    refuses(
        &["--tuning", "nao-existe.txt", MISSING_TRACK],
        "erro: não consegui ler nao-existe.txt: ",
    );
    // Um arquivo de texto que existe e não é uma curva.
    refuses(
        &["--tuning", "Cargo.toml", MISSING_TRACK],
        "erro: Cargo.toml: ",
    );
}

fn refuses(args: &[&str], reason: &str) {
    run(args)
        .code(REFUSED)
        .stdout(is_empty())
        .stderr(starts_with(reason));
}
