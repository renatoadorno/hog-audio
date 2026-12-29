//! O Mac do teste: dois devices de saída e um relógio que o próprio teste gira.
//!
//! O device de verdade chama o callback de tempos em tempos. Aqui quem chama é o teste, e só quando o
//! ring já tem o bloco pedido ou a produtora acabou. Assim o resultado não depende de quanto a
//! máquina está ocupada, e todo underrun que aparecer foi pedido. A exceção é quem pede com
//! `Pace::Now`, que diz no próprio teste por que pode.

use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use coreaudio_sys::*;
use hog_audio::engine::Engine;
use hog_audio::playback::Playback;
use hog_audio::transitions::PlayerState;

use crate::device::{Device, Format, Sample};
use crate::hal::{self, Callback};
use crate::isolation::was_checked;
use crate::track::Track;

/// Os frames que o device pede por vez: o padrão do macOS.
pub(crate) const BLOCK: u32 = 512;

/// Se o device espera a produtora antes de pedir o bloco.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pace {
    /// Pede só o que já está pronto, como um device que nunca alcança a produtora.
    Ready,
    /// Pede agora, com o que houver no ring.
    Now,
}

pub(crate) struct SimulatedMac {
    /// O que saiu do callback, sempre intercalado.
    heard: RefCell<Vec<u8>>,
    /// O Mac simulado é um só no processo, e o `cargo test` roda vários testes juntos.
    _turn: MutexGuard<'static, ()>,
}

impl SimulatedMac {
    /// `device` é a saída padrão. As caixas existem para o hog ter para onde empurrar a saída
    /// padrão: quem a consultar com o device tomado acha o hardware errado.
    pub(crate) fn with(device: Device) -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        assert!(was_checked(), "a trava de isolamento não correu");
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let speakers = Device::new("Caixas simuladas", &[48_000.0], &[Sample::Float32]);
        hal::install(vec![device, speakers]);
        Self {
            heard: RefCell::new(Vec::new()),
            _turn: turn,
        }
    }

    pub(crate) fn heard(&self) -> Vec<u8> {
        self.heard.borrow().clone()
    }

    pub(crate) fn listen(&self, blocks: u32) {
        for _ in 0..blocks {
            self.request(BLOCK, Pace::Ready);
        }
    }

    /// Um pedido do device: `frames` por canal.
    pub(crate) fn request(&self, frames: u32, pace: Pace) {
        let (callback, format) =
            hal::running_callback().expect("o device está parado e não pede nada");
        if pace == Pace::Ready {
            wait_for_music(&callback, frames);
        }
        let buffers = call_io_proc(&callback, &format, frames);
        let mut heard = self.heard.borrow_mut();
        let [left, right] = &buffers[..] else {
            heard.extend(&buffers[0]);
            return;
        };
        let sample = format.mBytesPerFrame as usize;
        for (left, right) in left.chunks(sample).zip(right.chunks(sample)) {
            heard.extend(left);
            heard.extend(right);
        }
    }

    /// Toca até `finished`, que é consultado a cada bloco, como a interface faz com o player.
    pub(crate) fn listen_until(&self, finished: impl Fn() -> bool) {
        /// Quase um minuto a 96 kHz, mais do que qualquer faixa daqui.
        const MOST_BLOCKS: u32 = 10_000;
        for _ in 0..MOST_BLOCKS {
            self.listen(1);
            if finished() {
                return;
            }
        }
        panic!("a faixa nunca acabou");
    }
}

impl Drop for SimulatedMac {
    fn drop(&mut self) {
        hal::uninstall();
    }
}

/// O que o engine entregou ao callback como contexto.
fn playback_of(callback: &Callback) -> &Playback {
    // SAFETY: o contexto é o `Playback` que o engine mantém vivo enquanto o callback estiver
    // registrado. Só a thread do teste manda no engine, e ela está aqui, de posse do callback.
    unsafe { &*(callback.context.0 as *const Playback) }
}

fn wait_for_music(callback: &Callback, frames: u32) {
    let playback = playback_of(callback);
    let need = (frames * playback.bytes_per_frame) as usize;
    wait_until("a produtora não entregou o bloco", || {
        playback.producer_done.load(Ordering::Acquire) || playback.ring.available_to_read() >= need
    });
}

/// Espera a produtora parar no último byte que cabe no ring. Devolve quantos cabem.
pub(crate) fn wait_for_full_ring() -> usize {
    let (callback, _) = hal::running_callback().expect("o device está parado");
    let ring = &playback_of(&callback).ring;
    wait_until("o ring não encheu", || ring.available_to_write() == 0);
    ring.capacity()
}

/// Quantos ainda seguram a reprodução: a thread da produtora e o `Playback` que o callback lê. Cada um
/// guarda uma referência ao status do engine, e a conta desconta a do próprio engine e a daqui.
pub(crate) fn playback_leftovers(engine: &Engine) -> usize {
    Arc::strong_count(&engine.status()) - 2
}

/// O limite só existe para um defeito virar falha em vez de teste travado.
fn wait_until(problem: &str, ready: impl Fn() -> bool) {
    const PATIENCE: Duration = Duration::from_secs(60);
    let started = Instant::now();
    while !ready() {
        assert!(started.elapsed() < PATIENCE, "{problem} em {PATIENCE:?}");
        std::thread::sleep(Duration::from_micros(200));
    }
}

/// O `AudioBufferList` da Apple tem tamanho variável; este é o de dois buffers.
#[repr(C)]
struct BufferPair {
    count: u32,
    buffers: [AudioBuffer; 2],
}

/// Um bloco por buffer: um só no device intercalado, um por canal no outro. Chegam zerados ao
/// callback, como os do HAL.
fn call_io_proc(callback: &Callback, format: &Format, frames: u32) -> Vec<Vec<u8>> {
    let per_channel = format.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0;
    let count = if per_channel { 2 } else { 1 };
    let bytes = frames * format.mBytesPerFrame;
    let mut blocks = vec![vec![0u8; bytes as usize]; count as usize];
    let mut list = BufferPair {
        count,
        buffers: [AudioBuffer {
            mNumberChannels: 2 / count,
            mDataByteSize: bytes,
            mData: std::ptr::null_mut(),
        }; 2],
    };
    for (buffer, block) in list.buffers.iter_mut().zip(&mut blocks) {
        buffer.mData = block.as_mut_ptr().cast();
    }
    let stamp = AudioTimeStamp::default();
    let io_proc = callback
        .io_proc
        .expect("o player registrou uma função nula");
    // SAFETY: os ponteiros vivem até a chamada voltar, `list` tem o layout de um `AudioBufferList`
    // com `count` buffers de `bytes` bytes, e o contexto é o que foi registrado com o callback, que o
    // engine mantém vivo até destruir o registro.
    let status = unsafe {
        io_proc(
            0,
            &raw const stamp,
            std::ptr::null(),
            &raw const stamp,
            (&raw mut list).cast(),
            &raw const stamp,
            callback.context.0,
        )
    };
    assert_eq!(status, 0);
    blocks
}

/// O engine de verdade ligado ao Mac simulado. A ordem dos campos importa: o engine cai primeiro,
/// porque soltar o device ainda usa o Mac.
pub(crate) struct Rig {
    pub(crate) engine: Engine,
    pub(crate) mac: SimulatedMac,
}

impl Rig {
    pub(crate) fn with(device: Device) -> Self {
        let mac = SimulatedMac::with(device);
        Self {
            engine: Engine::new(),
            mac,
        }
    }

    pub(crate) fn play(&self, track: &Track) {
        self.engine
            .load(track.path())
            .expect("a faixa deveria carregar");
        self.engine.play().expect("a faixa deveria tocar");
    }

    pub(crate) fn listen_to_end(&self) {
        self.mac.listen_until(|| {
            self.engine.poll_finished();
            self.engine.state() == PlayerState::Finished
        });
    }
}

/// `heard` tem de ser `music`, byte a byte.
pub(crate) fn assert_same(heard: &[u8], music: &[u8]) {
    if heard == music {
        return;
    }
    let same = heard.iter().zip(music).take_while(|(a, b)| a == b).count();
    panic!(
        "o som difere da música no byte {same}: saíram {} bytes e a música tem {}",
        heard.len(),
        music.len()
    );
}

/// A música inteira e, depois dela, só o silêncio que completa o último bloco.
pub(crate) fn assert_whole(heard: &[u8], music: &[u8]) {
    const LARGEST_BLOCK: usize = BLOCK as usize * 8;
    let (sound, rest) = heard.split_at(music.len().min(heard.len()));
    assert_same(sound, music);
    assert!(
        rest.len() <= LARGEST_BLOCK && rest.iter().all(|&byte| byte == 0),
        "saíram {} bytes depois do fim da música",
        rest.len()
    );
}
