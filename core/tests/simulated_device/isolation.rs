//! A trava que impede estes testes de alcançar o device de verdade.
//!
//! Se o core passar a usar uma função do Core Audio que o `hal` não define, o linker a busca no
//! sistema e o teste tomaria o fone de quem o roda. A conferência corre antes do `main`: reprovada,
//! ela aborta o executável, e nem o teste que se esquecesse dela chega a rodar.
//!
//! O limite: ela lê o que o executável importa ao ser ligado. Uma função buscada pelo nome em tempo
//! de execução (`dlsym`) passaria; o core não faz isso.

use std::panic::catch_unwind;
use std::sync::atomic::{AtomicBool, Ordering};

use audio_simulated_device::{Import, imports_of};

/// Só o que lê arquivo e o que não é áudio. A lista é do permitido, e não do proibido: o que
/// aparecer de novo reprova até alguém decidir.
fn is_harmless(import: &Import) -> bool {
    const NOT_AUDIO: [&str; 2] = ["libSystem", "CoreFoundation"];
    const FILE_READING: [&str; 2] = ["_ExtAudioFile", "_AudioFile"];
    if import.library == "AudioToolbox" {
        return FILE_READING
            .iter()
            .any(|prefix| import.name.starts_with(prefix));
    }
    NOT_AUDIO.contains(&import.library.as_str())
}

/// # Panics
///
/// Se este executável alcança o HAL do sistema, ou se não deu para saber.
fn assert_no_system_hal() {
    let executable = std::env::current_exe().expect("o executável do teste");
    let imports = imports_of(&executable.to_string_lossy()).expect("os imports deste executável");
    // Todo player lê arquivo. Sem este import na lista, o `nm` não mostrou o que importa.
    assert!(
        imports
            .iter()
            .any(|import| import.name == "_ExtAudioFileRead"),
        "não reconheci os imports deste executável: {imports:?}"
    );
    for import in &imports {
        assert!(
            is_harmless(import),
            "este teste alcançaria o device de verdade: {import:?}"
        );
    }
}

static CHECKED: AtomicBool = AtomicBool::new(false);

extern "C" fn check_before_main() {
    // O pânico já escreveu o motivo; daqui ele não pode sair para o C que chamou.
    if catch_unwind(assert_no_system_hal).is_err() {
        std::process::abort();
    }
    CHECKED.store(true, Ordering::Release);
}

// SAFETY: o macOS chama, uma vez e antes do `main`, cada função apontada nesta seção, que só guarda
// ponteiros de função sem argumento obrigatório.
#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static BEFORE_MAIN: extern "C" fn() = check_before_main;

pub(crate) fn was_checked() -> bool {
    CHECKED.load(Ordering::Acquire)
}

#[test]
fn a_trava_corre_antes_de_qualquer_teste() {
    assert!(was_checked());
}
