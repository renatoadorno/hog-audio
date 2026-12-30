//! O que um executável importa das bibliotecas do sistema. É como os testes conferem a quem ele está ligado: ao
//! Core Audio do macOS, no player que o usuário roda, ou ao device simulado.
//!
//! O device simulado fica em `tests/`, de onde nenhum crate consegue importá-lo. Aqui não entra função do HAL.

use std::process::Command;

/// As funções do Core Audio que o player usa para falar com o device. No player de verdade, todas vêm do sistema.
pub const HAL_FUNCTIONS: [&str; 10] = [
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
];

/// Uma função que o binário busca numa biblioteca do sistema.
#[derive(Clone, Debug)]
pub struct Import {
    pub name: String,
    pub library: String,
}

/// Os imports de um executável, pelo `nm`: `(undefined) external _nome (from Biblioteca)`. Uma linha
/// noutro formato é erro: pode ser justamente a que importa um device.
pub fn imports_of(executable: &str) -> Result<Vec<Import>, String> {
    let output = Command::new("/usr/bin/nm")
        .args(["-m", "-u", executable])
        .output()
        .map_err(|error| format!("o nm deveria rodar: {error}"))?;
    if !output.status.success() {
        return Err(format!("o nm não leu {executable}"));
    }
    let mut imports = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let import = line.strip_suffix(')').and_then(|line| {
            let (symbol, library) = line.split_once(" (from ")?;
            Some(Import {
                name: symbol.split_whitespace().last()?.to_string(),
                library: library.to_string(),
            })
        });
        imports.push(import.ok_or_else(|| format!("não sei ler esta linha do nm: {line}"))?);
    }
    Ok(imports)
}

/// O que o executável busca no Core Audio do sistema, em ordem alfabética.
pub fn system_hal_functions(executable: &str) -> Result<Vec<String>, String> {
    let mut functions = Vec::new();
    for Import { name, library } in imports_of(executable)? {
        if library == "CoreAudio" {
            functions.push(name);
        }
    }
    functions.sort();
    Ok(functions)
}
