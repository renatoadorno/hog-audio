//! O pedido de encerrar que chega à CLI por sinal, como o Ctrl+C. O sinal só marca que chegou; quem o instalou
//! pergunta por ele e faz a limpeza.

use std::sync::atomic::{AtomicI32, Ordering};

// Declarado à mão em vez de trazer a crate libc: o projeto mantém `coreaudio-sys` como
// dependência única, e o que se precisa daqui é uma função só.
unsafe extern "C" {
    fn signal(sig: i32, handler: usize) -> usize;
}

const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGQUIT: i32 = 3;
const SIGTERM: i32 = 15;

static INTERRUPTED: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_interrupt(_sig: i32) {
    INTERRUPTED.store(1, Ordering::Relaxed); // a limpeza é de quem pergunta
}

pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed) != 0
}

/// Troca o tratador destes sinais no processo inteiro. Só a CLI o chama.
pub fn install() {
    for sig in [SIGINT, SIGTERM, SIGHUP, SIGQUIT] {
        // SAFETY: `on_interrupt` tem a assinatura que o `signal` espera, existe o programa inteiro e
        // só escreve num atômico, o que um tratador de sinal pode fazer.
        unsafe { signal(sig, on_interrupt as *const () as usize) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        fn raise(sig: i32) -> i32;
    }

    /// Sem o tratador, o primeiro sinal mataria o processo do teste.
    #[test]
    fn o_sinal_marca_que_chegou_e_nao_encerra_o_processo() {
        install();
        assert!(!interrupted());
        for sig in [SIGINT, SIGTERM, SIGHUP, SIGQUIT] {
            INTERRUPTED.store(0, Ordering::Relaxed);
            // SAFETY: manda o sinal para esta mesma thread, e o tratador já está instalado.
            assert_eq!(unsafe { raise(sig) }, 0);
            assert!(interrupted(), "sinal {sig}");
        }
    }
}
