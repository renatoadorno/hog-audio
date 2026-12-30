//! Nenhum crate do player depende do device simulado, nem do leitor de imports que o acompanha.

#![cfg(test)]

use std::process::Command;

#[test]
fn so_os_testes_dependem_do_device_simulado() {
    // Sem as dependências de teste, a árvore de quem o usa é só ele. O cargo sai com 0 mesmo quando há mais alguém:
    // a resposta é o que ele imprime.
    let output = Command::new(env!("CARGO"))
        .args(["tree", "--workspace", "--edges", "normal,build"])
        .args(["--offline", "--locked"])
        .args(["--invert", "audio-simulated-device"])
        .output()
        .expect("o cargo deveria rodar");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let tree = String::from_utf8_lossy(&output.stdout);
    let users: Vec<&str> = tree.lines().collect();

    assert_eq!(users.len(), 1, "alguém o leva para o player:\n{tree}");
    assert!(users[0].starts_with("audio-simulated-device "), "{tree}");
}
