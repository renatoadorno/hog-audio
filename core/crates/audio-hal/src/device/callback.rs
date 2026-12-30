//! O registro do callback num device, e a música que ele lê.

use std::sync::Arc;

use coreaudio_sys::*;

use crate::ffi::os_status_text;
use crate::playback::{Playback, PlaybackReader, io_proc};

/// Um callback registrado num device. O Core Audio guarda a música como ponteiro cru e não conta referência: quem a
/// mantém viva é este registro, que só a solta depois de destruir o callback. Parar não basta, porque a retomada
/// religa o mesmo callback.
#[derive(Debug)]
pub(super) struct RegisteredCallback {
    device: AudioObjectID,
    id: AudioDeviceIOProcID,
    playback: Arc<Playback>,
    running: bool,
}

impl RegisteredCallback {
    /// O callback passa a ser quem lê a música, e ainda não corre.
    pub(super) fn register(device: AudioObjectID, reader: PlaybackReader) -> Result<Self, String> {
        let playback = reader.into_callback();
        let context = Arc::as_ptr(&playback) as *mut std::ffi::c_void;
        let mut id: AudioDeviceIOProcID = None;
        // SAFETY: `context` aponta para o `Playback` deste `Arc`, que o registro devolvido guarda até o callback
        // ser destruído; se o Core Audio o recusa, ninguém o lê. `id` vive até a chamada voltar.
        let status =
            unsafe { AudioDeviceCreateIOProcID(device, Some(io_proc), context, &raw mut id) };
        if status != 0 || id.is_none() {
            return Err(format!(
                "não consegui registrar o callback de áudio: {}",
                os_status_text(status)
            ));
        }
        Ok(Self {
            device,
            id,
            playback,
            running: false,
        })
    }

    /// Liga o device, na partida ou depois de uma pausa. A música volta aqui, e não logo depois de parar: um
    /// callback atrasado a levaria sem ninguém ouvir.
    pub(super) fn run(&mut self) -> Result<(), OSStatus> {
        self.playback.end_pause();
        if self.running {
            return Ok(());
        }
        // SAFETY: `id` está registrado neste device até o `Drop`, e o que o callback lê vive até lá.
        let status = unsafe { AudioDeviceStart(self.device, self.id) };
        if status != 0 {
            return Err(status);
        }
        self.running = true;
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        if !self.running {
            return;
        }
        // Sem olhar a resposta: quem diz se o callback acabou é a destruição.
        // SAFETY: `id` está registrado neste device até o `Drop`.
        unsafe { AudioDeviceStop(self.device, self.id) };
        self.running = false;
    }
}

impl Drop for RegisteredCallback {
    fn drop(&mut self) {
        self.stop();
        // SAFETY: `id` está registrado neste device, e ninguém o usa depois daqui.
        let status = unsafe { AudioDeviceDestroyIOProcID(self.device, self.id) };
        if status != 0 {
            // O callback continua registrado e pode correr: uma referência que nunca cai mantém vivo o que ele lê.
            std::mem::forget(Arc::clone(&self.playback));
        }
    }
}
