//! Estado compartilhado entre a thread que decodifica e o IOProc de tempo real, mais o
//! próprio callback.
//!
//! Tudo que roda dentro do `io_proc` obedece à disciplina de tempo real: só cópia de memória
//! e operações atômicas. Alocar, travar um mutex ou imprimir aqui produz falhas audíveis e
//! intermitentes, que não aparecem em teste.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use coreaudio_sys::*;

use crate::ring::{RingBuffer, RingReader, RingWriter, aligned_read_size};
use audio_domain::status::SharedStatus;

/// O que a produtora, o IOProc e o engine dividem. Quem grava a música é só o `PlaybackWriter`, e quem a lê, só o
/// `PlaybackReader` ou o callback que ficou com ele.
#[derive(Debug)]
pub struct Playback {
    ring: Arc<RingBuffer>,
    /// Só por `PlaybackWriter::finish` e `producer_is_done`: é nas barreiras deles que o Miri confere que o
    /// último bloco não se perde.
    producer_done: AtomicBool,
    /// O aviso da faixa que acabou antes da hora. A produtora o grava antes de `producer_done`, e o
    /// callback nunca o toca.
    early_end: OnceLock<String>,
    finished: AtomicBool,
    /// O player quer pausar: o callback manda silêncio e não toca no ring, para a música continuar do
    /// frame seguinte.
    pausing: AtomicBool,
    /// Pausando, o device já tocou toda a música que recebeu, e pode parar.
    drained: AtomicBool,
    /// Quantos frames entregues o device ainda não tocou, no pior caso.
    frames_in_flight: u64,
    status: Arc<SharedStatus>,
    bytes_per_frame: u32,
    bytes_per_sample: u32, // por canal, incluindo o padding do container
    channels: u32,
    non_interleaved: bool,
    reading: UnsafeCell<Reading>,
}

/// O que só quem lê a música usa.
#[derive(Debug)]
struct Reading {
    ring: RingReader,
    /// Pré-alocado: o IOProc não pode alocar.
    scratch: Vec<u8>,
    /// Os frames de silêncio entregues depois do último de música.
    silence: u64,
}

// SAFETY: só `reading` não é `Sync` por si, e há um leitor por vez. O `PlaybackReader` é um só, não se copia, e
// pede `&mut self` para ler. Entregue a um device, ele deixa de existir, e quem lê passa a ser o callback daquele
// registro, que o Core Audio chama numa thread por vez.
unsafe impl Sync for Playback {}

/// O lado que grava a música: a thread que decodifica.
#[derive(Debug)]
pub struct PlaybackWriter {
    playback: Arc<Playback>,
    ring: RingWriter,
}

impl PlaybackWriter {
    /// Grava até `bytes.len()`; devolve quanto coube no ring.
    pub fn write(&mut self, bytes: &[u8]) -> usize {
        self.ring.write(bytes)
    }

    /// A última coisa que a produtora faz: daqui em diante ninguém grava mais nada. `early_end` é o aviso da
    /// faixa que acabou antes da hora.
    pub fn finish(self, early_end: Option<String>) {
        let Self { playback, ring: _ } = self;
        if let Some(warning) = early_end {
            playback.early_end.get_or_init(|| warning);
        }
        playback.producer_done.store(true, Ordering::Release);
    }
}

/// O lado que lê a música: o `HoggedDevice`, que o entrega ao callback, ou quem a grava em disco.
#[derive(Debug)]
pub struct PlaybackReader(Arc<Playback>);

impl PlaybackReader {
    pub fn playback(&self) -> &Playback {
        &self.0
    }

    /// Leva os frames inteiros que houver, até encher `block`; devolve quantos bytes.
    pub fn read(&mut self, block: &mut [u8]) -> usize {
        let Self(playback) = self;
        // SAFETY: este é o único `PlaybackReader`, emprestado com `&mut`, e nenhum callback ficou com ele:
        // `into_callback` o consome.
        let reading = unsafe { &mut *playback.reading.get() };
        playback.take_music(&mut reading.ring, block)
    }

    /// O que o callback lê, por ponteiro cru. Quem registra o callback tem de o manter vivo até o registro acabar.
    pub(crate) fn into_callback(self) -> Arc<Playback> {
        let Self(playback) = self;
        playback
    }
}

/// Roda em thread de tempo real: só cópia e atômicos. Nada de alocar, travar ou imprimir.
///
/// # Safety
///
/// Só o Core Audio deve chamar isto, com os ponteiros que ele próprio fornece, e `context`
/// tem de ser o `Playback` de `PlaybackReader::into_callback`, registrado em
/// `AudioDeviceCreateIOProcID` e vivo durante toda a chamada. Os testes deste módulo cumprem o mesmo
/// contrato à mão, com um `AudioBufferList` sintético.
pub(crate) unsafe extern "C" fn io_proc(
    _device: AudioObjectID,
    _now: *const AudioTimeStamp,
    _input_data: *const AudioBufferList,
    _input_time: *const AudioTimeStamp,
    output_data: *mut AudioBufferList,
    _output_time: *const AudioTimeStamp,
    context: *mut std::ffi::c_void,
) -> OSStatus {
    // SAFETY: um bloco só, e não um por operação, porque as operações cruas daqui não têm
    // contratos independentes — todas repousam sobre os mesmos três invariantes:
    //
    // 1. `context` é o ponteiro registrado em `AudioDeviceCreateIOProcID` e aponta para um
    //    `Playback` ainda vivo. Quem garante é o `RegisteredCallback` (`device/callback.rs`): ele
    //    guarda o `Arc<Playback>` até destruir o registro, e o vaza se a destruição falhar. Que
    //    nenhum callback corra depois de destruído vem do comportamento do Core Audio; o cabeçalho
    //    dele não promete, e por isso o engine ainda segura uma referência até o fim da soltura.
    // 2. `output_data`, e cada buffer dentro dele, vêm do Core Audio e valem enquanto a chamada
    //    durar, que é o que `Request::new` pede.
    // 3. `reading` só é tocado aqui, porque o `PlaybackReader` acabou no registro, e o Core Audio
    //    chama o IOProc numa thread por vez (ver o `unsafe impl Sync for Playback` acima).
    let (playback, reading, request) = unsafe {
        let playback = &*(context as *const Playback);
        let reading = &mut *playback.reading.get();
        (playback, reading, Request::new(output_data))
    };
    let Some(request) = request else {
        return 0;
    };
    if playback.pausing.load(Ordering::Acquire) {
        playback.hold_music(reading, request);
    } else if playback.non_interleaved {
        playback.fill_per_channel(reading, request);
    } else {
        playback.fill_interleaved(reading, request);
    }
    0
}

/// O que o device pede numa chamada: um buffer com todos os canais ou, no formato não intercalado, um por canal.
struct Request<'a>(&'a mut [AudioBuffer]);

impl Request<'_> {
    /// `None` se não há o que preencher.
    ///
    /// # Safety
    ///
    /// `list` é nulo ou vale durante todo o tempo de vida do `Request`, com `mNumberBuffers` buffers contíguos.
    /// Cada `mData` é nulo ou vale por `mDataByteSize` bytes nesse tempo, e ninguém mais os toca.
    unsafe fn new(list: *mut AudioBufferList) -> Option<Self> {
        if list.is_null() {
            return None;
        }
        // SAFETY: `list` não é nulo, e é o contrato desta função. O tipo só declara o primeiro buffer, e por isso
        // o endereço dele sai de `list`: uma referência ao array só daria acesso a esse primeiro.
        let buffers = unsafe {
            let count = (*list).mNumberBuffers as usize;
            let first = (&raw mut (*list).mBuffers).cast::<AudioBuffer>();
            std::slice::from_raw_parts_mut(first, count)
        };
        (!buffers.is_empty()).then_some(Self(buffers))
    }

    fn count(&self) -> usize {
        self.0.len()
    }

    /// Os bytes do buffer `index`. O cabeçalho (`AudioHardware.h`) prevê `mData` nulo em stream desligado: não há
    /// o que preencher nele.
    fn bytes(&mut self, index: usize) -> &mut [u8] {
        let buffer = &self.0[index];
        if buffer.mData.is_null() {
            return &mut [];
        }
        // SAFETY: não é nulo, e o resto é o contrato de `new`. O empréstimo de `self` impede dois ao mesmo tempo.
        unsafe {
            std::slice::from_raw_parts_mut(buffer.mData.cast(), buffer.mDataByteSize as usize)
        }
    }

    /// Silêncio é o único preenchimento seguro: lixo de memória enviado ao DAC vira ruído branco em
    /// volume total.
    fn silence(&mut self) {
        for index in 0..self.count() {
            self.bytes(index).fill(0);
        }
    }
}

impl Playback {
    /// O que as threads dividem, e os dois lados da música.
    pub fn new(
        capacity_bytes: usize,
        client: &AudioStreamBasicDescription,
        non_interleaved: bool,
        frames_in_flight: u64,
        status: Arc<SharedStatus>,
    ) -> (Arc<Self>, PlaybackWriter, PlaybackReader) {
        let (ring, ring_writer, ring_reader) = RingBuffer::new(capacity_bytes);
        let playback = Arc::new(Self {
            ring,
            producer_done: AtomicBool::new(false),
            early_end: OnceLock::new(),
            finished: AtomicBool::new(false),
            pausing: AtomicBool::new(false),
            drained: AtomicBool::new(false),
            frames_in_flight,
            status,
            bytes_per_frame: client.mBytesPerFrame,
            bytes_per_sample: client.mBytesPerFrame / client.mChannelsPerFrame,
            channels: client.mChannelsPerFrame,
            non_interleaved,
            reading: UnsafeCell::new(Reading {
                ring: ring_reader,
                scratch: vec![0u8; capacity_bytes],
                silence: 0,
            }),
        });
        let writer = PlaybackWriter {
            playback: Arc::clone(&playback),
            ring: ring_writer,
        };
        let reader = PlaybackReader(Arc::clone(&playback));
        (playback, writer, reader)
    }

    /// O ring, só para perguntar quanto ele tem e quanto já saiu dele.
    pub fn ring(&self) -> &RingBuffer {
        &self.ring
    }

    pub fn bytes_per_frame(&self) -> u32 {
        self.bytes_per_frame
    }

    pub fn frames_in_flight(&self) -> u64 {
        self.frames_in_flight
    }

    /// A música acabou, e o device já a tocou inteira.
    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    /// O aviso da faixa que acabou antes da hora.
    pub fn early_end(&self) -> Option<&str> {
        self.early_end.get().map(String::as_str)
    }

    /// Quem recebe `true` vê tudo o que a produtora gravou, no ring e em `early_end`.
    pub fn producer_is_done(&self) -> bool {
        self.producer_done.load(Ordering::Acquire)
    }

    /// Pausando: o device recebe silêncio, e a música fica no ring.
    fn hold_music(&self, reading: &mut Reading, mut request: Request<'_>) {
        request.silence();
        let frames = self.frames_asked(&mut request);
        if self.music_has_left(reading, 0, frames) {
            self.drained.store(true, Ordering::Release);
        }
    }

    /// Quantos frames cabem no pedido. Com um buffer por canal, o formato promete todos iguais: se um vier menor,
    /// é ele que manda, e os canais continuam juntos.
    fn frames_asked(&self, request: &mut Request<'_>) -> usize {
        if !self.non_interleaved {
            return request.bytes(0).len() / self.bytes_per_frame as usize;
        }
        let mut shortest = request.bytes(0).len();
        for channel in 1..request.count().min(self.channels as usize) {
            shortest = shortest.min(request.bytes(channel).len());
        }
        shortest / self.bytes_per_sample as usize
    }

    /// Todos os canais num buffer só, como o ring guarda.
    fn fill_interleaved(&self, reading: &mut Reading, mut request: Request<'_>) {
        // Antes de ler o ring, e não depois: a produtora pode gravar o último bloco e terminar entre
        // as duas coisas, e ele se perderia. Se ela já tinha terminado, a leitura abaixo vê tudo.
        let producer_done = self.producer_is_done();
        let block = request.bytes(0);
        let got = self.take_music(&mut reading.ring, block);
        block[got..].fill(0);
        self.account(reading, got, block.len(), producer_done);
    }

    /// Um buffer por canal: o ring guarda LRLRLR..., e cada buffer leva as amostras do seu. Os que passam dos
    /// canais da música recebem silêncio.
    fn fill_per_channel(&self, reading: &mut Reading, mut request: Request<'_>) {
        // Antes de ler o ring, como em `fill_interleaved`.
        let producer_done = self.producer_is_done();
        let sample = self.bytes_per_sample as usize;
        let frame = self.bytes_per_frame as usize;
        let frames = self.frames_asked(&mut request);
        let need = frames * frame;
        if need > reading.scratch.len() {
            // O device pediu mais do que reservamos: cala, não arrisca.
            request.silence();
            self.music_has_left(reading, 0, frames);
            self.status.add_underrun();
            return;
        }

        let block = &mut reading.scratch[..need];
        let got = self.take_music(&mut reading.ring, block);
        block[got..].fill(0);
        for channel in 0..request.count() {
            let target = request.bytes(channel);
            if channel >= self.channels as usize {
                target.fill(0);
                continue;
            }
            let (samples, beyond) = target.split_at_mut(frames * sample);
            let from = channel * sample;
            for (target, frame) in samples
                .chunks_exact_mut(sample)
                .zip(block.chunks_exact(frame))
            {
                target.copy_from_slice(&frame[from..from + sample]);
            }
            beyond.fill(0);
        }
        self.account(reading, got, need, producer_done);
    }

    /// Passa do ring para `block` só frames inteiros; devolve quantos bytes.
    fn take_music(&self, ring: &mut RingReader, block: &mut [u8]) -> usize {
        let available = self.ring.available_to_read();
        let take = aligned_read_size(block.len(), available, self.bytes_per_frame);
        ring.read(&mut block[..take])
    }

    /// Registra um bloco entregue: `need` bytes, dos quais `got` são música e o resto é silêncio.
    fn account(&self, reading: &mut Reading, got: usize, need: usize, producer_done: bool) {
        let frame = self.bytes_per_frame as usize;
        self.status.add_frames((need / frame) as u64);
        let music_has_left = self.music_has_left(reading, got / frame, (need - got) / frame);
        if got == need {
            return;
        }
        if !producer_done {
            self.status.add_underrun();
        } else if music_has_left {
            self.finished.store(true, Ordering::Release);
        }
    }

    /// Chamado pelo callback, com os frames de música e de silêncio que ele entrega. Devolve se o
    /// device já tocou toda a música que recebeu.
    ///
    /// Vale o silêncio entregue antes desta chamada: o bloco de agora ainda nem começou a tocar. Quando
    /// `frames_in_flight` frames de silêncio já entraram atrás da música, ela saiu.
    fn music_has_left(&self, reading: &mut Reading, music: usize, silence: usize) -> bool {
        let before = if music > 0 { 0 } else { reading.silence };
        reading.silence = before + silence as u64;
        music == 0 && before >= self.frames_in_flight
    }

    /// Daqui em diante o callback só manda silêncio, e `has_drained` diz quando o device pode parar.
    pub fn begin_pause(&self) {
        self.drained.store(false, Ordering::Relaxed);
        self.pausing.store(true, Ordering::Release);
    }

    pub fn has_drained(&self) -> bool {
        self.drained.load(Ordering::Acquire)
    }

    /// Só quem religa o device chama isto (`RegisteredCallback::run`).
    pub(crate) fn end_pause(&self) {
        self.pausing.store(false, Ordering::Release);
    }
}

#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{AudioBuffer, AudioBufferList, Ordering, Playback, PlaybackReader, io_proc};

    /// Marca o fim da música, como o callback faz quando o device a tocou inteira.
    pub fn mark_finished(playback: &Playback) {
        playback.finished.store(true, Ordering::Release);
    }

    /// Deixa o aviso da faixa que acabou antes da hora, sem encerrar a produtora.
    pub fn warn_of_early_end(playback: &Playback, warning: &str) {
        playback.early_end.get_or_init(|| warning.to_string());
    }

    /// Pede `block` ao callback num buffer só, como um device intercalado.
    pub fn request_block(reader: &mut PlaybackReader, block: &mut [u8]) {
        let PlaybackReader(playback) = reader;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "os blocos dos testes têm poucos bytes, e um tamanho cortado só pediria menos"
        )]
        let bytes = block.len() as u32;
        let mut list = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: playback.channels,
                mDataByteSize: bytes,
                mData: block.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: `playback`, `list` e `block` vivem até a chamada voltar, `mData` aponta para os
        // `mDataByteSize` bytes de `block`, e nenhum device chama o callback deste `Playback`: o leitor dele,
        // que o registro consumiria, está emprestado aqui.
        unsafe {
            io_proc(
                0,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                &raw mut list,
                std::ptr::null(),
                std::sync::Arc::as_ptr(playback) as *mut std::ffi::c_void,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::cast_possible_truncation,
        reason = "as contagens destes testes são pequenas"
    )]

    use super::*;

    /// `AudioBufferList` é de tamanho variável: a struct gerada declara só
    /// `mBuffers: [AudioBuffer; 1]`, mas o layout real do Core Audio tem `mNumberBuffers`
    /// elementos contíguos. `Vec<u64>` garante alinhamento de 8 bytes — o que a struct exige
    /// por causa do ponteiro em `AudioBuffer` — sem depender de quanto o alocador de `u8`
    /// decide alinhar na prática.
    struct SyntheticBufferList {
        storage: Vec<u64>,
    }

    impl SyntheticBufferList {
        fn new(buffers: &[AudioBuffer]) -> Self {
            let bytes = size_of::<AudioBufferList>()
                + buffers.len().saturating_sub(1) * size_of::<AudioBuffer>();
            let mut storage = vec![0u64; bytes.div_ceil(size_of::<u64>())];
            let list = storage.as_mut_ptr().cast::<AudioBufferList>();
            // SAFETY: `storage` tem o tamanho e o alinhamento de um `AudioBufferList` com
            // `buffers.len()` elementos, e ninguém mais o acessa aqui.
            unsafe {
                (*list).mNumberBuffers = buffers.len() as UInt32;
                let first = std::ptr::addr_of_mut!((*list).mBuffers).cast::<AudioBuffer>();
                for (i, b) in buffers.iter().enumerate() {
                    first.add(i).write(*b);
                }
            }
            Self { storage }
        }

        fn as_mut_ptr(&mut self) -> *mut AudioBufferList {
            self.storage.as_mut_ptr().cast::<AudioBufferList>()
        }
    }

    /// Um `AudioBuffer` apontando para memória que o teste possui e pode inspecionar depois
    /// do callback rodar.
    fn buffer(data: &mut [u8]) -> AudioBuffer {
        AudioBuffer {
            mNumberChannels: 1,
            mDataByteSize: data.len() as UInt32,
            mData: data.as_mut_ptr().cast::<std::ffi::c_void>(),
        }
    }

    /// Formato de cliente mínimo para os testes: `bytes_per_sample` sempre inteiro para não
    /// obscurecer a aritmética de offset que os testes de desintercalação verificam.
    fn client_format(bytes_per_frame: u32, channels: u32) -> AudioStreamBasicDescription {
        AudioStreamBasicDescription {
            mSampleRate: 100.0,
            mFormatID: 0,
            mFormatFlags: 0,
            mBytesPerPacket: bytes_per_frame,
            mFramesPerPacket: 1,
            mBytesPerFrame: bytes_per_frame,
            mChannelsPerFrame: channels,
            mBitsPerChannel: (bytes_per_frame / channels) * 8,
            mReserved: 0,
        }
    }

    /// Chama o callback fora do Core Audio, como a thread de tempo real chamaria — só que com
    /// um `AudioBufferList` sintético em vez de um device de verdade.
    fn call_io_proc(reader: &mut PlaybackReader, list: *mut AudioBufferList) {
        let PlaybackReader(playback) = reader;
        // SAFETY: `playback` e `list` vivem até a chamada voltar, e cada `mData` aponta para
        // `mDataByteSize` bytes que o teste possui. O leitor emprestado garante uma chamada por vez.
        unsafe {
            io_proc(
                0,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                list,
                std::ptr::null(),
                Arc::as_ptr(playback) as *mut std::ffi::c_void,
            );
        }
    }

    #[test]
    fn ramo_intercalado_entrega_bytes_do_ring_na_ordem_certa() {
        let status = Arc::new(SharedStatus::new());
        let client = client_format(4, 2);
        let (_playback, mut writer, mut reader) =
            Playback::new(64, &client, false, 0, Arc::clone(&status));

        let pattern: Vec<u8> = (0u8..32).collect(); // 8 frames de 4 bytes, ring cheio o bastante
        assert_eq!(writer.write(&pattern), pattern.len());

        let mut out = vec![0xAAu8; pattern.len()];
        let mut list = SyntheticBufferList::new(&[buffer(&mut out)]);
        call_io_proc(&mut reader, list.as_mut_ptr());

        assert_eq!(out, pattern);
    }

    #[test]
    fn ramo_intercalado_preenche_silencio_no_underrun_e_conta_a_falha() {
        let status = Arc::new(SharedStatus::new());
        status.set_track(1_000, 100.0);
        let client = client_format(4, 2);
        let (playback, mut writer, mut reader) =
            Playback::new(64, &client, false, 0, Arc::clone(&status));

        let pattern: Vec<u8> = (0u8..8).collect(); // só 2 frames disponíveis
        assert_eq!(writer.write(&pattern), pattern.len());

        // Sentinela não-zero: distingue "escreveu silêncio" de "não escreveu nada".
        let mut out = vec![0xFFu8; 32]; // device pede 8 frames
        let mut list = SyntheticBufferList::new(&[buffer(&mut out)]);
        call_io_proc(&mut reader, list.as_mut_ptr());

        assert_eq!(&out[..8], &pattern[..]);
        assert!(out[8..].iter().all(|&b| b == 0));
        assert_eq!(status.underruns(), 1);
        assert!(!playback.is_finished());
        // need (8 frames pedidos) != got (2 frames lidos) de propósito: só assim a contagem
        // consegue provar que segue o pedido, e não o lido, tem como reprovar sob mutação.
        assert!((status.elapsed_seconds() - 0.08).abs() < 1e-9);
    }

    /// A posição de retomada sai do ring, e não dos frames que o IOProc conta: no underrun ele
    /// conta o silêncio que completou, e retomar por essa conta pularia música.
    #[test]
    fn no_underrun_o_ring_so_conta_os_frames_do_arquivo() {
        for non_interleaved in [false, true] {
            let status = Arc::new(SharedStatus::new());
            let client = client_format(4, 2);
            let (playback, mut writer, mut reader) =
                Playback::new(64, &client, non_interleaved, 0, Arc::clone(&status));
            writer.write(&[7u8; 8]); // 2 frames; o device pede 4

            let mut left = vec![0u8; 8];
            let mut right = vec![0u8; 8];
            let mut whole = vec![0u8; 16];
            let mut list = if non_interleaved {
                SyntheticBufferList::new(&[buffer(&mut left), buffer(&mut right)])
            } else {
                SyntheticBufferList::new(&[buffer(&mut whole)])
            };
            call_io_proc(&mut reader, list.as_mut_ptr());

            assert_eq!(status.frames_rendered(), 4, "{non_interleaved}");
            assert_eq!(
                playback.ring.consumed() / playback.bytes_per_frame as usize,
                2,
                "{non_interleaved}"
            );
        }
    }

    /// A produtora escreve bytes, e o ring pode ter um pedaço do frame seguinte. Levá-lo no underrun
    /// deixaria o resto da faixa fora de fase, com os canais trocados. Frames de 6 bytes, como os de
    /// um DAC de 24 bits.
    #[test]
    fn no_underrun_o_frame_pela_metade_espera_no_ring() {
        for non_interleaved in [false, true] {
            let status = Arc::new(SharedStatus::new());
            let client = client_format(6, 2);
            let (_playback, mut writer, mut reader) =
                Playback::new(64, &client, non_interleaved, 0, Arc::clone(&status));
            let music: Vec<u8> = (1..=30).collect(); // 5 frames
            let mut heard = Vec::new();

            for part in [&music[..20], &music[20..]] {
                writer.write(part);
                let mut left = [0xFFu8; 12];
                let mut right = [0xFFu8; 12];
                let mut whole = [0xFFu8; 24]; // o device pede 4 frames
                let mut list = if non_interleaved {
                    SyntheticBufferList::new(&[buffer(&mut left), buffer(&mut right)])
                } else {
                    SyntheticBufferList::new(&[buffer(&mut whole)])
                };
                call_io_proc(&mut reader, list.as_mut_ptr());
                if non_interleaved {
                    for frame in 0..4 {
                        heard.extend(&left[frame * 3..frame * 3 + 3]);
                        heard.extend(&right[frame * 3..frame * 3 + 3]);
                    }
                } else {
                    heard.extend(whole);
                }
            }

            assert_eq!(heard[..18], music[..18], "{non_interleaved}");
            assert_eq!(heard[18..24], [0; 6], "{non_interleaved}");
            assert_eq!(heard[24..36], music[18..], "{non_interleaved}");
            assert_eq!(heard[36..], [0; 12], "{non_interleaved}");
        }
    }

    #[test]
    fn ramo_nao_intercalado_cala_o_pedido_que_nao_cabe_no_rascunho() {
        let status = Arc::new(SharedStatus::new());
        let client = client_format(4, 2);
        let (playback, mut writer, mut reader) =
            Playback::new(64, &client, true, 0, Arc::clone(&status));
        writer.write(&[7u8; 64]);

        let mut left = vec![0xFFu8; 40]; // 20 frames, 80 bytes intercalados
        let mut right = vec![0xFFu8; 40];
        let mut list = SyntheticBufferList::new(&[buffer(&mut left), buffer(&mut right)]);
        call_io_proc(&mut reader, list.as_mut_ptr());

        assert!(left.iter().chain(&right).all(|&b| b == 0));
        assert_eq!(status.underruns(), 1);
        assert_eq!(playback.ring.consumed(), 0, "a música não se perde");
    }

    /// O pedido que não cabe também empurra a música para fora do device, com o silêncio dele. Sem entrar
    /// na conta, a faixa demoraria mais para acabar.
    #[test]
    fn o_silencio_do_pedido_que_nao_cabe_conta_para_o_fim() {
        const IN_FLIGHT: u64 = 20;
        let status = Arc::new(SharedStatus::new());
        let client = client_format(4, 2);
        let (playback, writer, mut reader) =
            Playback::new(64, &client, true, IN_FLIGHT, Arc::clone(&status));
        writer.finish(None);

        let mut left = vec![0xFFu8; 40]; // 20 frames, 80 bytes intercalados
        let mut right = vec![0xFFu8; 40];
        let mut list = SyntheticBufferList::new(&[buffer(&mut left), buffer(&mut right)]);
        call_io_proc(&mut reader, list.as_mut_ptr());
        assert!(!playback.is_finished());

        ask_four_frames(&mut reader);

        assert!(playback.is_finished());
    }

    #[test]
    fn ramo_intercalado_marca_fim_sem_contar_underrun_quando_produtora_terminou() {
        let status = Arc::new(SharedStatus::new());
        let client = client_format(4, 2);
        let (playback, writer, mut reader) =
            Playback::new(64, &client, false, 0, Arc::clone(&status));
        writer.finish(None);
        // ring vazio de propósito: é o fim real da faixa, não uma falha de alimentação

        let mut out = vec![0xFFu8; 32];
        let mut list = SyntheticBufferList::new(&[buffer(&mut out)]);
        call_io_proc(&mut reader, list.as_mut_ptr());

        assert!(out.iter().all(|&b| b == 0));
        assert!(playback.is_finished());
        assert_eq!(status.underruns(), 0);
    }

    /// A produtora grava o último bloco e termina enquanto o callback corre. O fim só pode aparecer
    /// depois que esse bloco saiu: marcado antes, o player pararia o device com ele ainda no ring.
    ///
    /// O pedido grande é o que faz o teste reprovar: o silêncio que o completa ocupa quase todo o
    /// callback, e é entre a leitura do ring e o fim dele que a produtora tem de cair.
    #[test]
    fn o_fim_nao_aparece_com_musica_ainda_no_ring() {
        // O Miri interpreta cada instrução, e não precisa do pedido grande: ele escolhe a ordem das threads
        // e entrega valores velhos a quem lê sem barreira.
        const ROUNDS: usize = if cfg!(miri) { 4 } else { 60 };
        const LAST_BLOCK: usize = if cfg!(miri) { 8 } else { 64 };
        const ASKED: usize = if cfg!(miri) { 16 } else { 64 << 10 };
        for non_interleaved in [false, true] {
            for round in 0..ROUNDS {
                let status = Arc::new(SharedStatus::new());
                let client = client_format(4, 2);
                let (playback, mut writer, mut reader) =
                    Playback::new(ASKED, &client, non_interleaved, 0, status);
                let started = AtomicBool::new(false);
                std::thread::scope(|threads| {
                    threads.spawn(|| {
                        while !started.load(Ordering::Acquire) {
                            std::hint::spin_loop();
                        }
                        writer.write(&[7u8; LAST_BLOCK]);
                        writer.finish(None);
                    });
                    let mut left = vec![0u8; ASKED / 2];
                    let mut right = vec![0u8; ASKED / 2];
                    let mut whole = vec![0u8; ASKED];
                    while !playback.is_finished() {
                        let mut list = if non_interleaved {
                            SyntheticBufferList::new(&[buffer(&mut left), buffer(&mut right)])
                        } else {
                            SyntheticBufferList::new(&[buffer(&mut whole)])
                        };
                        call_io_proc(&mut reader, list.as_mut_ptr());
                        started.store(true, Ordering::Release);
                    }
                });

                assert_eq!(
                    playback.ring.consumed(),
                    LAST_BLOCK,
                    "o último bloco ficou no ring (não intercalado: {non_interleaved}, {round})"
                );
            }
        }
    }

    /// São três threads: a produtora grava o aviso, o callback marca o fim, e o engine lê os dois. Só o Miri vê
    /// a barreira que faltar.
    #[test]
    fn quem_ve_o_fim_ve_o_aviso_da_produtora() {
        const ROUNDS: usize = if cfg!(miri) { 8 } else { 60 };
        for non_interleaved in [false, true] {
            for round in 0..ROUNDS {
                let status = Arc::new(SharedStatus::new());
                let client = client_format(4, 2);
                let (playback, writer, mut reader) =
                    Playback::new(16, &client, non_interleaved, 0, status);
                std::thread::scope(|threads| {
                    threads.spawn(|| {
                        writer.finish(Some("acabou antes".to_string()));
                    });
                    threads.spawn(|| {
                        while !playback.finished.load(Ordering::Relaxed) {
                            ask_four_frames(&mut reader);
                        }
                    });
                    while !playback.is_finished() {
                        std::hint::spin_loop();
                    }
                    assert!(
                        playback.early_end().is_some(),
                        "o aviso se perdeu (não intercalado: {non_interleaved}, {round})"
                    );
                });
            }
        }
    }

    /// Pede 4 frames estéreo de 4 bytes e devolve o que saiu, intercalado.
    fn ask_four_frames(reader: &mut PlaybackReader) -> Vec<u8> {
        let mut left = vec![0xFFu8; 8];
        let mut right = vec![0xFFu8; 8];
        let mut whole = vec![0xFFu8; 16];
        if !reader.playback().non_interleaved {
            let mut list = SyntheticBufferList::new(&[buffer(&mut whole)]);
            call_io_proc(reader, list.as_mut_ptr());
            return whole;
        }
        let mut list = SyntheticBufferList::new(&[buffer(&mut left), buffer(&mut right)]);
        call_io_proc(reader, list.as_mut_ptr());
        let mut out = Vec::new();
        for (left, right) in left.chunks(2).zip(right.chunks(2)) {
            out.extend(left);
            out.extend(right);
        }
        out
    }

    /// Com 10 frames ainda dentro do device, a música só saiu quando 10 de silêncio entraram atrás
    /// dela. O bloco de agora não conta: ele nem começou a tocar.
    #[test]
    fn o_fim_espera_o_silencio_empurrar_a_musica_para_fora_do_device() {
        for non_interleaved in [false, true] {
            let status = Arc::new(SharedStatus::new());
            let client = client_format(4, 2);
            let (playback, mut writer, mut reader) =
                Playback::new(64, &client, non_interleaved, 10, Arc::clone(&status));
            let music: Vec<u8> = (1..=24).collect(); // 6 frames
            writer.write(&music);
            writer.finish(None);

            let mut heard = Vec::new();
            let mut silence_before = Vec::new();
            while !playback.is_finished() {
                silence_before.push((heard.len() / 4).saturating_sub(6));
                heard.extend(ask_four_frames(&mut reader));
            }

            assert_eq!(silence_before, [0, 0, 2, 6, 10], "{non_interleaved}");
            assert_eq!(heard[..24], music, "{non_interleaved}");
            assert!(heard[24..].iter().all(|&b| b == 0), "{non_interleaved}");
            assert_eq!(status.underruns(), 0, "{non_interleaved}");
        }
    }

    /// O silêncio do underrun saiu antes desse resto, e não o empurra para fora do device.
    #[test]
    fn um_resto_curto_depois_de_um_underrun_recomeca_a_conta_do_silencio() {
        for non_interleaved in [false, true] {
            let status = Arc::new(SharedStatus::new());
            let client = client_format(4, 2);
            let (playback, mut writer, mut reader) =
                Playback::new(64, &client, non_interleaved, 10, Arc::clone(&status));
            for _ in 0..3 {
                ask_four_frames(&mut reader); // 12 frames de silêncio, mais do que o device guarda
            }
            writer.write(&[7u8; 4]); // 1 frame, e a faixa acaba
            writer.finish(None);

            let mut silence_before = Vec::new();
            let mut heard = 0usize;
            while !playback.is_finished() {
                silence_before.push(heard.saturating_sub(1));
                heard += ask_four_frames(&mut reader).len() / 4;
            }

            assert_eq!(silence_before, [0, 3, 7, 11], "{non_interleaved}");
        }
    }

    #[test]
    fn pausando_o_callback_manda_silencio_e_guarda_a_musica() {
        for non_interleaved in [false, true] {
            let status = Arc::new(SharedStatus::new());
            let client = client_format(4, 2);
            let (playback, mut writer, mut reader) =
                Playback::new(64, &client, non_interleaved, 6, Arc::clone(&status));
            let music: Vec<u8> = (1..=32).collect(); // 8 frames
            writer.write(&music);
            assert_eq!(ask_four_frames(&mut reader), music[..16]);

            for pause in 0..2 {
                playback.begin_pause();
                assert!(!playback.has_drained(), "{non_interleaved}, {pause}");
                let mut blocks = 0;
                while !playback.has_drained() {
                    assert_eq!(ask_four_frames(&mut reader), [0; 16], "{non_interleaved}");
                    blocks += 1;
                }
                // 0, 4 e 8 frames de silêncio antes de cada bloco. Na segunda pausa eles já estavam lá.
                assert_eq!(blocks, if pause == 0 { 3 } else { 1 }, "{non_interleaved}");
            }
            assert_eq!(status.frames_rendered(), 4, "a pausa não move o relógio");
            assert_eq!(status.underruns(), 0, "{non_interleaved}");

            playback.end_pause();
            assert_eq!(
                ask_four_frames(&mut reader),
                music[16..],
                "{non_interleaved}: continua do frame seguinte"
            );
        }
    }

    #[test]
    fn ramo_nao_intercalado_desintercala_lr_para_buffers_separados() {
        let status = Arc::new(SharedStatus::new());
        // 2 bytes por amostra, de propósito: com largura 1 o offset `ch * sample` é igual a
        // `ch`, e um bug que esquecesse de multiplicar pela largura passaria despercebido.
        let client = client_format(4, 2);
        let (_playback, mut writer, mut reader) =
            Playback::new(64, &client, true, 0, Arc::clone(&status));

        // LRLRLR..., 3 frames de 2 bytes por canal; os dois bytes de cada amostra são
        // diferentes entre si, para que inverter a ordem deles também reprove o teste.
        let interleaved = [
            0x10, 0x11, 0x20, 0x21, // frame 0: L, R
            0x12, 0x13, 0x22, 0x23, // frame 1: L, R
            0x14, 0x15, 0x24, 0x25, // frame 2: L, R
        ];
        assert_eq!(writer.write(&interleaved), interleaved.len());

        let mut left = vec![0xFFu8; 6];
        let mut right = vec![0xFFu8; 6];
        let mut list = SyntheticBufferList::new(&[buffer(&mut left), buffer(&mut right)]);
        call_io_proc(&mut reader, list.as_mut_ptr());

        assert_eq!(left, vec![0x10, 0x11, 0x12, 0x13, 0x14, 0x15]);
        assert_eq!(right, vec![0x20, 0x21, 0x22, 0x23, 0x24, 0x25]);
    }

    #[test]
    fn ramo_nao_intercalado_zera_buffers_alem_dos_canais_existentes() {
        let status = Arc::new(SharedStatus::new());
        let client = client_format(4, 2); // 2 canais, 2 bytes por amostra
        let (_playback, mut writer, mut reader) =
            Playback::new(64, &client, true, 0, Arc::clone(&status));

        let interleaved = [
            0x10, 0x11, 0x20, 0x21, 0x12, 0x13, 0x22, 0x23, 0x14, 0x15, 0x24, 0x25,
        ];
        assert_eq!(writer.write(&interleaved), interleaved.len());

        let mut left = vec![0xFFu8; 6];
        let mut right = vec![0xFFu8; 6];
        let mut extra = vec![0xEEu8; 6]; // device pediu 3 buffers, só há 2 canais
        let mut list =
            SyntheticBufferList::new(&[buffer(&mut left), buffer(&mut right), buffer(&mut extra)]);
        call_io_proc(&mut reader, list.as_mut_ptr());

        assert_eq!(left, vec![0x10, 0x11, 0x12, 0x13, 0x14, 0x15]);
        assert_eq!(right, vec![0x20, 0x21, 0x22, 0x23, 0x24, 0x25]);
        assert_eq!(extra, vec![0, 0, 0, 0, 0, 0]);
    }

    /// O cabeçalho do Core Audio prevê `mData` nulo num stream desligado.
    #[test]
    fn o_buffer_sem_memoria_nao_e_tocado_e_a_musica_espera() {
        for non_interleaved in [false, true] {
            let status = Arc::new(SharedStatus::new());
            let client = client_format(4, 2);
            let (playback, mut writer, mut reader) =
                Playback::new(64, &client, non_interleaved, 0, Arc::clone(&status));
            writer.write(&[7u8; 16]);
            let off = AudioBuffer {
                mNumberChannels: 1,
                mDataByteSize: 8,
                mData: std::ptr::null_mut(),
            };

            for pausing in [false, true] {
                if pausing {
                    playback.begin_pause();
                }
                let mut list = SyntheticBufferList::new(&[off, off]);
                call_io_proc(&mut reader, list.as_mut_ptr());
            }

            assert_eq!(playback.ring().consumed(), 0, "{non_interleaved}");
        }
    }

    /// O formato promete buffers iguais. Se um vier menor, nada é escrito fora dele, e nenhum canal leva música
    /// que o outro não levou.
    #[test]
    fn com_buffers_desiguais_os_canais_param_no_menor() {
        for (left_frames, right_frames) in [(4, 2), (2, 4)] {
            let status = Arc::new(SharedStatus::new());
            let client = client_format(4, 2);
            let (playback, mut writer, mut reader) =
                Playback::new(64, &client, true, 0, Arc::clone(&status));
            let music: Vec<u8> = (1..=16).collect(); // 4 frames
            writer.write(&music);

            let mut left = vec![0xFFu8; left_frames * 2];
            let mut right = vec![0xFFu8; right_frames * 2];
            let mut list = SyntheticBufferList::new(&[buffer(&mut left), buffer(&mut right)]);
            call_io_proc(&mut reader, list.as_mut_ptr());

            assert_eq!(left[..4], [1, 2, 5, 6], "{left_frames}");
            assert_eq!(right[..4], [3, 4, 7, 8], "{left_frames}");
            assert!(left[4..].iter().chain(&right[4..]).all(|&b| b == 0));
            assert_eq!(playback.ring().consumed(), 8, "o resto espera no ring");
            assert_eq!(status.frames_rendered(), 2, "{left_frames}");
            assert_eq!(status.underruns(), 0, "{left_frames}");
        }
    }

    #[test]
    fn ramo_nao_intercalado_preenche_silencio_no_underrun_e_conta_a_falha() {
        let status = Arc::new(SharedStatus::new());
        status.set_track(1_000, 100.0);
        let client = client_format(4, 2);
        let (playback, mut writer, mut reader) =
            Playback::new(64, &client, true, 0, Arc::clone(&status));

        // só 2 dos 4 frames que o device vai pedir estão disponíveis no ring
        let interleaved = [0x10, 0x11, 0x20, 0x21, 0x12, 0x13, 0x22, 0x23];
        assert_eq!(writer.write(&interleaved), interleaved.len());

        // Sentinela não-zero: distingue "escreveu silêncio" de "não escreveu nada".
        let mut left = vec![0xFFu8; 8]; // device pede 4 frames
        let mut right = vec![0xFFu8; 8];
        let mut list = SyntheticBufferList::new(&[buffer(&mut left), buffer(&mut right)]);
        call_io_proc(&mut reader, list.as_mut_ptr());

        assert_eq!(left, vec![0x10, 0x11, 0x12, 0x13, 0, 0, 0, 0]);
        assert_eq!(right, vec![0x20, 0x21, 0x22, 0x23, 0, 0, 0, 0]);
        assert_eq!(status.underruns(), 1);
        assert!(!playback.is_finished());
        // need (4 frames pedidos) != got (2 frames lidos) de propósito: só assim a contagem
        // consegue provar que segue o pedido, e não o lido, tem como reprovar sob mutação.
        assert!((status.elapsed_seconds() - 0.04).abs() < 1e-9);
    }

    #[test]
    fn ramo_nao_intercalado_marca_fim_sem_contar_underrun_quando_produtora_terminou() {
        let status = Arc::new(SharedStatus::new());
        let client = client_format(4, 2);
        let (playback, writer, mut reader) =
            Playback::new(64, &client, true, 0, Arc::clone(&status));
        writer.finish(None);
        // ring vazio de propósito: é o fim real da faixa, não uma falha de alimentação

        let mut left = vec![0xFFu8; 4]; // device pede 2 frames
        let mut right = vec![0xFFu8; 4];
        let mut list = SyntheticBufferList::new(&[buffer(&mut left), buffer(&mut right)]);
        call_io_proc(&mut reader, list.as_mut_ptr());

        assert!(left.iter().all(|&b| b == 0));
        assert!(right.iter().all(|&b| b == 0));
        assert!(playback.is_finished());
        assert_eq!(status.underruns(), 0);
    }
}
