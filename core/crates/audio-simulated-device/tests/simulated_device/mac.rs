//! O Mac do teste: dois devices de saída e um relógio que o próprio teste gira.
//!
//! O device de verdade chama o callback de tempos em tempos. Aqui quem chama é o teste, e só quando o
//! ring já tem o bloco pedido ou a produtora acabou. Assim o resultado não depende de quanto a
//! máquina está ocupada, e todo underrun que aparecer foi pedido. A exceção é quem pede com
//! `Pace::Now`, que diz no próprio teste por que pode. Na pausa quem gira é outra thread, porque o
//! player espera o device tocar o que já recebeu. E o device que vai parar pede mais um bloco por conta
//! própria, em `request_in_vain`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use audio_domain::transitions::PlayerState;
use audio_engine::engine::Engine;
use audio_hal::playback::Playback;
use coreaudio_sys::*;

pub(crate) use crate::device::BLOCK;
use crate::device::{Device, Format, IN_FLIGHT, Sample};
use crate::hal::{self, Callback, Registration};
use crate::isolation::was_checked;
use crate::track::Track;

/// Se o device espera a produtora antes de pedir o bloco.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pace {
    /// Pede só o que já está pronto, como um device que nunca alcança a produtora.
    Ready,
    /// Pede agora, com o que houver no ring.
    Now,
}

/// O caminho do som depois do callback, sempre intercalado.
#[derive(Default)]
struct Sound {
    /// Tudo o que o callback entregou, menos o bloco pedido por um device que já ia parar.
    heard: Vec<u8>,
    /// O que saiu do device.
    played: Vec<u8>,
    /// O que o device recebeu e ainda não tocou. Quando ele para, isto se perde: é o pior caso, e o
    /// cabeçalho da Apple não promete outro.
    inside: Vec<u8>,
    stops: usize,
}

impl Sound {
    fn drop_what_a_stop_cut(&mut self) {
        let stops = hal::stops();
        if stops != self.stops {
            self.inside.clear();
            self.stops = stops;
        }
    }

    /// O device pediu mais um bloco: do que tinha dentro, só os `in_flight` bytes que ele sempre guarda
    /// ainda não tocaram.
    fn advance(&mut self, block: &[u8], in_flight: usize) {
        self.drop_what_a_stop_cut();
        let out = self.inside.len().saturating_sub(in_flight);
        self.played.extend(self.inside.drain(..out));
        self.inside.extend(block);
        self.heard.extend(block);
    }
}

/// Dá o sinal ao cair, para um comando que entra em pânico não deixar o relógio girando.
struct Done<'a>(&'a AtomicBool);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub(crate) struct SimulatedMac {
    sound: Mutex<Sound>,
    /// O Mac simulado é um só no processo, e o `cargo test` roda vários testes juntos.
    _turn: MutexGuard<'static, ()>,
}

impl SimulatedMac {
    /// Só para o silêncio de uma pausa não passar de uns poucos blocos.
    const BETWEEN_BLOCKS: Duration = Duration::from_micros(200);

    /// `device` é a saída padrão. As caixas existem para o hog ter para onde empurrar a saída
    /// padrão: quem a consultar com o device tomado acha o hardware errado.
    pub(crate) fn with(device: Device) -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        assert!(was_checked(), "a trava de isolamento não correu");
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        hal::install(vec![device, Device::speakers()]);
        Self {
            sound: Mutex::new(Sound::default()),
            _turn: turn,
        }
    }

    fn sound(&self) -> MutexGuard<'_, Sound> {
        self.sound.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// O que saiu do callback, menos o que `request_in_vain` levou.
    pub(crate) fn heard(&self) -> Vec<u8> {
        self.sound().heard.clone()
    }

    /// O que saiu do device: sem o que ele ainda guardava quando parou.
    pub(crate) fn played(&self) -> Vec<u8> {
        self.sound().played.clone()
    }

    pub(crate) fn listen(&self, blocks: u32) {
        for _ in 0..blocks {
            self.request(BLOCK, Pace::Ready);
        }
    }

    /// Um pedido do device: `frames` por canal.
    pub(crate) fn request(&self, frames: u32, pace: Pace) {
        assert!(
            self.request_if_running(frames, pace),
            "o device está parado e não pede nada"
        );
    }

    fn request_if_running(&self, frames: u32, pace: Pace) -> bool {
        let _cycle = hal::cycle();
        let Some(running) = hal::running_callback() else {
            return false;
        };
        let Registration {
            callback,
            format,
            in_flight,
        } = running;
        let in_flight = in_flight as usize;
        if pace == Pace::Ready {
            wait_for_music(&callback, frames);
        }
        let buffers = call_io_proc(&callback, &format, frames);
        let sample = format.mBytesPerFrame as usize;
        let [left, right] = &buffers[..] else {
            self.sound().advance(&buffers[0], in_flight * sample);
            return true;
        };
        let mut block = Vec::with_capacity(left.len() * 2);
        for (left, right) in left.chunks(sample).zip(right.chunks(sample)) {
            block.extend(left);
            block.extend(right);
        }
        self.sound().advance(&block, in_flight * sample * 2);
        true
    }

    /// Corre `command` com o device pedindo blocos noutra thread, como o de verdade faz.
    pub(crate) fn listen_during<T>(&self, command: impl FnOnce() -> T) -> T {
        self.listen_every(Self::BETWEEN_BLOCKS, command)
    }

    /// O mesmo no ritmo do som, para o que depende de quanto tempo a música leva para sair do device.
    pub(crate) fn listen_in_real_time<T>(&self, rate: u32, command: impl FnOnce() -> T) -> T {
        self.listen_every(
            Duration::from_secs_f64(f64::from(BLOCK) / f64::from(rate)),
            command,
        )
    }

    fn listen_every<T>(&self, between_blocks: Duration, command: impl FnOnce() -> T) -> T {
        let done = AtomicBool::new(false);
        std::thread::scope(|threads| {
            threads.spawn(|| {
                while !done.load(Ordering::Acquire) && self.request_if_running(BLOCK, Pace::Ready) {
                    std::thread::sleep(between_blocks);
                }
            });
            let _done = Done(&done);
            command()
        })
    }

    /// Corre `command`, que liga e para o device por conta própria, com ele pedindo blocos enquanto está ligado.
    pub(crate) fn listen_while<T>(&self, command: impl FnOnce() -> T) -> T {
        let done = AtomicBool::new(false);
        std::thread::scope(|threads| {
            threads.spawn(|| {
                while !done.load(Ordering::Acquire) {
                    self.request_if_running(BLOCK, Pace::Ready);
                    std::thread::sleep(Self::BETWEEN_BLOCKS);
                }
            });
            let _done = Done(&done);
            command()
        })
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
    // SAFETY: o contexto é o `Playback`, que o `HoggedDevice` só solta depois de parar o device. Quem chama o
    // callback segura o `CYCLE`, e a parada espera por ele. Os outros usos são da thread do teste, sem
    // comando nenhum em curso.
    unsafe { &*(callback.context.0 as *const Playback) }
}

fn wait_for_music(callback: &Callback, frames: u32) {
    let playback = playback_of(callback);
    let need = (frames * playback.bytes_per_frame()) as usize;
    wait_until("a produtora não entregou o bloco", || {
        playback.producer_is_done() || playback.ring().available_to_read() >= need
    });
}

/// O pedido de um device que já vai parar, ou que já parou. O que ele leva ninguém ouve, e por isso não
/// entra no som: se for música, ela falta no que sair depois.
pub(crate) fn request_in_vain(registration: &Registration) {
    wait_for_music(&registration.callback, BLOCK);
    call_io_proc(&registration.callback, &registration.format, BLOCK);
}

/// Um pedido que chega depois da parada. O cabeçalho da Apple não promete que nenhum chegue.
pub(crate) fn request_late() {
    let _cycle = hal::cycle();
    let stopped = hal::stopped_callback().expect("nenhum callback registrado está parado");
    request_in_vain(&stopped);
}

/// Espera a produtora parar no último byte que cabe no ring. Devolve quantos cabem.
pub(crate) fn wait_for_full_ring() -> usize {
    let running = hal::running_callback().expect("o device está parado");
    let ring = playback_of(&running.callback).ring();
    wait_until("o ring não encheu", || ring.available_to_write() == 0);
    ring.capacity()
}

/// A parte do ring que já tem música, de 0 a 1.
#[expect(
    clippy::cast_precision_loss,
    reason = "o ring tem poucos megabytes, muito abaixo do que o `f64` guarda exato"
)]
pub(crate) fn ring_level() -> f64 {
    let running = hal::running_callback().expect("o device está parado");
    let ring = playback_of(&running.callback).ring();
    ring.available_to_read() as f64 / ring.capacity() as f64
}

pub(crate) fn producer_is_done() -> bool {
    let running = hal::running_callback().expect("o device está parado");
    playback_of(&running.callback).producer_is_done()
}

/// Quantos ainda seguram a reprodução: a thread da produtora e o `Playback` que o callback lê. Cada um
/// guarda uma referência ao status do engine, e a conta desconta a do próprio engine e a daqui.
pub(crate) fn playback_leftovers(engine: &Engine) -> usize {
    Arc::strong_count(&engine.status()) - 2
}

/// O limite só existe para um defeito virar falha em vez de teste travado.
pub(crate) fn wait_until(problem: &str, ready: impl Fn() -> bool) {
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
            mNumberChannels: format.mChannelsPerFrame / count,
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
    // `HoggedDevice` mantém vivo até destruir o registro.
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

    pub(crate) fn pause(&self) {
        self.mac
            .listen_during(|| self.engine.pause())
            .expect("deveria pausar");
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

/// A música inteira e, depois dela, só silêncio: o que completa o último bloco e o que empurra a
/// música para fora do device.
pub(crate) fn assert_whole(heard: &[u8], music: &[u8]) {
    const LARGEST_FRAME: usize = 8;
    const MOST_SILENCE: usize = (IN_FLIGHT + 2 * BLOCK) as usize * LARGEST_FRAME;
    let silence = assert_only_silence_after(heard, music);
    assert!(
        silence <= MOST_SILENCE,
        "saíram {silence} bytes de silêncio depois do fim da música"
    );
}

/// O mesmo sem limite para o silêncio, que é o que volta, em bytes. É para o som de uma pausa: quem
/// chama o callback é outra thread, e o silêncio dura o que o escalonador levar para acordar a pausa.
pub(crate) fn assert_only_silence_after(heard: &[u8], music: &[u8]) -> usize {
    let (sound, rest) = heard.split_at(music.len().min(heard.len()));
    assert_same(sound, music);
    assert!(
        rest.iter().all(|&byte| byte == 0),
        "saiu som depois do fim da música"
    );
    rest.len()
}

/// `sound` sem os frames mudos, que é o que uma pausa põe no meio da música. Só serve para faixas de
/// ruído, que não têm nenhum.
pub(crate) fn without_silence(sound: &[u8], sample: Sample) -> Vec<u8> {
    let frame = sample.bytes() as usize * 2;
    let mut music = Vec::with_capacity(sound.len());
    for frame in sound.chunks(frame) {
        if frame.iter().any(|&byte| byte != 0) {
            music.extend(frame);
        }
    }
    music
}
