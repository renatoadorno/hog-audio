//! A trava que impede estes testes de alcançar o device de verdade.
//!
//! Se o core passar a usar uma função do Core Audio que o `hal` não define, o linker a busca no
//! sistema e o teste tomaria o fone de quem o roda. A conferência corre antes do `main`: reprovada,
//! ela aborta o executável, e nem o teste que se esquecesse dela chega a rodar.
//!
//! O limite: ela lê o que o executável importa ao ser ligado. Uma função buscada pelo nome em tempo
//! de execução (`dlsym`) passaria; o core não faz isso.

use std::panic::catch_unwind;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

/// Uma função que o binário busca numa biblioteca do sistema.
#[derive(Clone, Debug)]
struct Import {
    name: String,
    library: String,
}

impl Import {
    /// Só o que lê arquivo e o que não é áudio. A lista é do permitido, e não do proibido: o que
    /// aparecer de novo reprova até alguém decidir.
    fn is_harmless(&self) -> bool {
        const NOT_AUDIO: [&str; 2] = ["libSystem", "CoreFoundation"];
        const FILE_READING: [&str; 2] = ["_ExtAudioFile", "_AudioFile"];
        if self.library == "AudioToolbox" {
            return FILE_READING
                .iter()
                .any(|prefix| self.name.starts_with(prefix));
        }
        NOT_AUDIO.contains(&self.library.as_str())
    }
}

/// Os imports de um executável, pelo `nm`: `(undefined) external _nome (from Biblioteca)`. Uma linha
/// noutro formato reprova: pode ser justamente a que importa um device.
fn imports_of(executable: &str) -> Vec<Import> {
    let output = Command::new("/usr/bin/nm")
        .args(["-m", "-u", executable])
        .output()
        .expect("o nm deveria rodar");
    assert!(output.status.success(), "o nm não leu {executable}");
    let mut imports = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let import = line.strip_suffix(')').and_then(|line| {
            let (symbol, library) = line.split_once(" (from ")?;
            Some(Import {
                name: symbol.split_whitespace().last()?.to_string(),
                library: library.to_string(),
            })
        });
        imports.push(import.unwrap_or_else(|| panic!("não sei ler esta linha do nm: {line}")));
    }
    imports
}

/// # Panics
///
/// Se este executável alcança o HAL do sistema, ou se não deu para saber.
fn assert_no_system_hal() {
    let executable = std::env::current_exe().expect("o executável do teste");
    let imports = imports_of(&executable.to_string_lossy());
    // Todo player lê arquivo. Sem este import na lista, o `nm` não mostrou o que importa.
    assert!(
        imports
            .iter()
            .any(|import| import.name == "_ExtAudioFileRead"),
        "não reconheci os imports deste executável: {imports:?}"
    );
    for import in &imports {
        assert!(
            import.is_harmless(),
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

/// O outro lado da trava: o player que o usuário roda não pode ficar ligado a um simulador.
#[test]
fn a_cli_continua_ligada_ao_core_audio_do_sistema() {
    let mut from_system = Vec::new();
    for import in imports_of(env!("CARGO_BIN_EXE_hog-audio")) {
        if import.library == "CoreAudio" {
            from_system.push(import.name);
        }
    }
    from_system.sort();

    assert_eq!(
        from_system,
        [
            "_AudioDeviceCreateIOProcID",
            "_AudioDeviceDestroyIOProcID",
            "_AudioDeviceStart",
            "_AudioDeviceStop",
            "_AudioObjectAddPropertyListener",
            "_AudioObjectGetPropertyData",
            "_AudioObjectGetPropertyDataSize",
            "_AudioObjectHasProperty",
            "_AudioObjectIsPropertySettable",
            "_AudioObjectSetPropertyData",
        ]
    );
}
