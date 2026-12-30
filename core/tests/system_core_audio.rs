//! O outro lado da trava do device simulado: o player que o usuário roda não pode ficar ligado a ele.

#![cfg(test)]

use audio_simulated_device::imports_of;

#[test]
fn a_cli_continua_ligada_ao_core_audio_do_sistema() {
    let mut from_system = Vec::new();
    for import in imports_of(env!("CARGO_BIN_EXE_hog-audio")).expect("os imports da CLI") {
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
