//! Um device de saída simulado: o que ele publica, como está ajustado e os defeitos que tem.

use std::ffi::CString;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use coreaudio_sys::*;

pub(crate) type Format = AudioStreamBasicDescription;

/// Os frames que o device pede por vez: o padrão do macOS.
pub(crate) const BLOCK: u32 = 512;

// O resto do que o device guarda sem ter tocado, em frames. Cada parcela passa de um bloco: esquecer
// qualquer uma faz o player parar o device pelo menos um bloco antes da hora.
const SAFETY_OFFSET: u32 = 600;
const DEVICE_LATENCY: u32 = 700;
const STREAM_LATENCY: u32 = 800;

/// As fontes que o MacBook Pro M4 Pro publica no fone e nas caixas, lidas em 30/12/2026.
pub(crate) const HEADPHONES: u32 = u32::from_be_bytes(*b"hdpn");
pub(crate) const SPEAKERS: u32 = u32::from_be_bytes(*b"ispk");

/// Do que o callback entregou, quanto ainda não saiu de um device comum.
pub(crate) const IN_FLIGHT: u32 = BLOCK + SAFETY_OFFSET + DEVICE_LATENCY + STREAM_LATENCY;

pub(crate) const UNKNOWN_PROPERTY: OSStatus = kAudioHardwareUnknownPropertyError.cast_signed();
pub(crate) const BAD_OBJECT: OSStatus = kAudioHardwareBadObjectError.cast_signed();
pub(crate) const ILLEGAL_OPERATION: OSStatus = kAudioHardwareIllegalOperationError.cast_signed();
const UNSUPPORTED_FORMAT: OSStatus = kAudioDeviceUnsupportedFormatError.cast_signed();

/// Como o device guarda cada amostra.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sample {
    Int16,
    Int24,
    /// 24 bits na parte baixa de um container de 32.
    Int24In32,
    /// 20 bits, também num container de 32.
    Int20In32,
    Int32,
    Float32,
}

impl Sample {
    const ALL: [Self; 6] = [
        Self::Int16,
        Self::Int24,
        Self::Int24In32,
        Self::Int20In32,
        Self::Int32,
        Self::Float32,
    ];

    pub(crate) fn bits(self) -> u32 {
        match self {
            Sample::Int16 => 16,
            Sample::Int20In32 => 20,
            Sample::Int24 | Sample::Int24In32 => 24,
            Sample::Int32 | Sample::Float32 => 32,
        }
    }

    pub(crate) fn bytes(self) -> u32 {
        match self {
            Sample::Int16 => 2,
            Sample::Int24 => 3,
            Sample::Int24In32 | Sample::Int20In32 | Sample::Int32 | Sample::Float32 => 4,
        }
    }

    fn flags(self) -> u32 {
        match self {
            Sample::Int16 | Sample::Int24 | Sample::Int32 => {
                kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked
            }
            Sample::Int24In32 | Sample::Int20In32 => kAudioFormatFlagIsSignedInteger,
            Sample::Float32 => kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        }
    }

    /// Estéreo intercalado, com esta amostra.
    pub(crate) fn format(self, rate: f64) -> Format {
        self.format_in(rate, 2)
    }

    /// Intercalado, com esta amostra em cada canal.
    fn format_in(self, rate: f64, channels: u32) -> Format {
        let frame = self.bytes() * channels;
        Format {
            mSampleRate: rate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: self.flags(),
            mBytesPerPacket: frame,
            mFramesPerPacket: 1,
            mBytesPerFrame: frame,
            mChannelsPerFrame: channels,
            mBitsPerChannel: self.bits(),
            mReserved: 0,
        }
    }

    /// A amostra de um formato intercalado, misturável ou não e com quantos canais ele tiver.
    pub(crate) fn of(format: &Format) -> Option<Self> {
        let mixable = Format {
            mFormatFlags: format.mFormatFlags & !kAudioFormatFlagIsNonMixable,
            ..*format
        };
        Self::ALL.into_iter().find(|sample| {
            let known = sample.format_in(format.mSampleRate, format.mChannelsPerFrame);
            same_format(&known, &mixable)
        })
    }
}

/// O formato em que o device conversa com o callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallbackFormat {
    /// O do HAL para um formato misturável, inclusive o do fone do Mac.
    Float32,
    /// Um buffer por canal.
    Float32PerChannel,
    /// O do HAL para um formato não misturável.
    SameAsPhysical,
}

/// Um formato físico que o device publica, em todos os rates dele.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) sample: Sample,
    channels: u32,
    callback: CallbackFormat,
}

impl Layout {
    /// Estéreo.
    pub(crate) fn mixable(sample: Sample) -> Self {
        Self {
            sample,
            channels: 2,
            callback: CallbackFormat::Float32,
        }
    }

    /// Estéreo.
    pub(crate) fn non_mixable(sample: Sample) -> Self {
        Self {
            callback: CallbackFormat::SameAsPhysical,
            ..Self::mixable(sample)
        }
    }

    pub(crate) fn with_channels(self, channels: u32) -> Self {
        Self { channels, ..self }
    }

    fn format(self, rate: f64) -> Format {
        let format = self.sample.format_in(rate, self.channels);
        let mixing = match self.callback {
            CallbackFormat::Float32 | CallbackFormat::Float32PerChannel => 0,
            CallbackFormat::SameAsPhysical => kAudioFormatFlagIsNonMixable,
        };
        Format {
            mFormatFlags: format.mFormatFlags | mixing,
            ..format
        }
    }

    fn format_for_callback(self, rate: f64) -> Format {
        let float32 = Sample::Float32.format_in(rate, self.channels);
        match self.callback {
            CallbackFormat::Float32 => float32,
            CallbackFormat::Float32PerChannel => Format {
                mFormatFlags: float32.mFormatFlags | kAudioFormatFlagIsNonInterleaved,
                mBytesPerFrame: Sample::Float32.bytes(),
                mBytesPerPacket: Sample::Float32.bytes(),
                ..float32
            },
            CallbackFormat::SameAsPhysical => self.format(rate),
        }
    }
}

/// Um defeito do device. Os que escondem o formato só valem depois da primeira escrita: é quando a
/// partida passa a ter o que devolver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// Outro app ganha o hog na mesma hora: `noErr`, e o dono é ele.
    HogWonByOtherApp,
    HogRefused,
    /// `noErr`, e o hog continua sem dono.
    HogIgnored,
    HogUnreadable,
    RateRefused,
    /// `noErr`, e o rate continua o mesmo.
    RateIgnored,
    /// O rate e o formato físico só mudam algumas leituras depois do `noErr`, como no HAL.
    SettlesLate,
    PhysicalFormatRefused,
    PhysicalFormatUnreadable,
    /// `noErr`, e o formato físico continua o mesmo.
    PhysicalFormatIgnored,
    /// `noErr`, e o formato físico só muda quando o volume é escrito, com a aquisição já terminada.
    PhysicalFormatSettlesOnVolume,
    /// O formato físico muda na hora, e o do callback, uma leitura depois.
    CallbackSettlesLate,
    /// O rate pega, e volta ao de antes do player quando o formato físico é escrito.
    RateFallsBack,
    /// O rate de antes do player não é aceito de volta.
    OriginalRateRefused,
    /// O formato físico de antes do player não é aceito de volta.
    OriginalFormatRefused,
    /// `noErr`, e o device continua no formato que o player pôs.
    OriginalFormatIgnored,
    CallbackFormatUnreadable,
    /// O volume existe, mas só se ajusta no próprio aparelho.
    VolumeFixed,
    VolumeUnreadable,
    /// O volume que o device tinha deixa de existir.
    VolumeGone,
    /// Só cada canal tem volume: o do device inteiro não existe.
    VolumePerChannel,
    /// Cada canal tem volume, além do que é do device inteiro.
    VolumeAlsoPerChannel,
    /// Só o lado direito tem volume próprio, além do que é do device inteiro.
    VolumeAlsoOnTheRight,
    /// Só cada canal tem mudo: o do device inteiro não existe.
    MutePerChannel,
    MuteUnreadable,
    BalanceUnreadable,
    DecibelsUnreadable,
    /// Em 100% o device amplifica: são +6 dB.
    GainAtFull,
    /// O device não avisa ninguém do que muda nele.
    ListenersRefused,
    /// `noErr`, e o volume continua o mesmo.
    VolumeIgnored,
    /// O mesmo, só na primeira escrita: o que o HAL faz logo depois de reconfigurar o formato.
    FirstVolumeIgnored,
    /// O mesmo, e quem lê logo em seguida ainda vê o valor escrito, que é o que o HAL guarda.
    FirstVolumeOnlyCached,
    /// `noErr`, e o volume só desce.
    VolumeNeverRises,
    /// O volume anda de 10 em 10%.
    CoarseVolume,
    /// O device some na hora em que o volume é escrito.
    GoneOnVolume,
    CallbackRefused,
    StartRefused,
    /// O device começa a tocar, mas não volta de uma parada.
    RestartRefused,
    /// O device continua tocando.
    StopRefused,
    /// O callback continua registrado.
    DestroyRefused,
    /// O device não diz a própria latência.
    LatencyUnreadable,
    /// O device diz que guarda horas de música.
    LatencyAbsurd,
    /// O device não tem margem de segurança, e por isso não a publica.
    NoSafetyOffset,
    /// O device não diz o tamanho de bloco de sempre.
    BlockUnreadable,
    /// O device publica o maior bloco, e a leitura falha.
    LargestBlockUnreadable,
}

/// O que a partida muda e a soltura tem de devolver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    pub(crate) rate: f64,
    pub(crate) physical: Layout,
    pub(crate) volume: Option<f32>,
    /// O player tem o device só para si.
    pub(crate) hogged: bool,
}

/// O rate e o formato que o device aceitou e ainda não mostra.
#[derive(Clone, Copy, Debug)]
struct Upcoming {
    rate: f64,
    physical: Layout,
    reads_left: u32,
}

/// O formato que o callback ainda mostra depois de o físico já ter mudado.
#[derive(Clone, Copy, Debug)]
struct Outdated {
    format: Format,
    reads_left: u32,
}

/// Como o device conta os rates que aceita.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PublishedRates {
    OneByOne,
    /// Uma faixa só, do menor ao maior, com o rate de cada formato zerado.
    WholeRange,
}

#[derive(Clone, Debug)]
pub(crate) struct Device {
    pub(crate) id: AudioObjectID,
    pub(crate) stream: AudioObjectID,
    settings: Settings,
    upcoming: Option<Upcoming>,
    name: &'static str,
    /// Por onde o device se liga ao Mac, e para onde o som dele sai. `None` se ele não diz.
    transport: Option<u32>,
    source: Option<u32>,
    /// Como o HAL o publica: 1 é mudo. `None` é o device sem esse controle.
    mute: Option<u32>,
    /// 0 é só o lado esquerdo e 1 é só o direito. Os DACs daqui só têm com `with_balance`.
    pub(crate) balance: Option<f32>,
    rates: Vec<f64>,
    layouts: Vec<Layout>,
    publishes: PublishedRates,
    /// Um formato que não é PCM, publicado antes dos outros.
    passthrough: Option<Format>,
    /// O formato físico de antes do player.
    original: Layout,
    latency: u32,
    /// Só no device de bloco variável. `BLOCK` passa a ser o menor.
    largest_block: Option<u32>,
    /// O formato que o device passa a anunciar ao callback depois da primeira escrita.
    surprise: Option<Format>,
    /// O mesmo, no formato físico.
    physical_surprise: Option<Format>,
    /// Com `Fault::CallbackSettlesLate`, o que as leituras do formato do callback ainda devolvem.
    outdated_callback: Option<Outdated>,
    /// Com `Fault::FirstVolumeOnlyCached`, o volume que o device não assumiu, e quando ele foi escrito.
    cached_volume: Option<(f32, Instant)>,
    /// Quantas vezes o player leu o formato do callback.
    pub(crate) callback_format_reads: u32,
    faults: Vec<Fault>,
    /// O hog é de outro processo.
    pub(crate) other_app: bool,
    written: bool,
    pub(crate) alive: bool,
}

impl Device {
    /// Publica `samples` em estéreo misturável.
    pub(crate) fn new(name: &'static str, rates: &[f64], samples: &[Sample]) -> Self {
        let mut layouts = Vec::with_capacity(samples.len());
        for &sample in samples {
            layouts.push(Layout::mixable(sample));
        }
        Self::publishing(name, rates, &layouts)
    }

    /// O player vê os formatos nesta ordem. O primeiro rate e o primeiro formato são os que o device usa
    /// antes dele.
    pub(crate) fn publishing(name: &'static str, rates: &[f64], layouts: &[Layout]) -> Self {
        // Um id nunca volta: o core guarda os listeners por device enquanto o processo viver, e no
        // `cargo test` os testes dividem o processo.
        static NEXT_OBJECT: AtomicU32 = AtomicU32::new(0x7F00_0000);
        let id = NEXT_OBJECT.fetch_add(2, Ordering::Relaxed);
        Self {
            id,
            stream: id + 1,
            settings: Settings {
                rate: rates[0],
                physical: layouts[0],
                volume: Some(0.25),
                hogged: false,
            },
            upcoming: None,
            name,
            transport: Some(kAudioDeviceTransportTypeUSB),
            source: None,
            mute: Some(0),
            balance: None,
            rates: rates.to_vec(),
            layouts: layouts.to_vec(),
            publishes: PublishedRates::OneByOne,
            passthrough: None,
            original: layouts[0],
            latency: DEVICE_LATENCY,
            largest_block: None,
            surprise: None,
            physical_surprise: None,
            outdated_callback: None,
            cached_volume: None,
            callback_format_reads: 0,
            faults: Vec::new(),
            other_app: false,
            written: false,
            alive: true,
        }
    }

    /// A saída de fone de um Mac com Apple Silicon: quatro rates, só float32.
    pub(crate) fn headphones() -> Self {
        let rates = [44_100.0, 48_000.0, 88_200.0, 96_000.0];
        Self {
            balance: Some(0.5),
            ..Self::new("Fones simulados", &rates, &[Sample::Float32])
        }
        .connected_by(Some(kAudioDeviceTransportTypeBuiltIn), Some(HEADPHONES))
    }

    pub(crate) fn speakers() -> Self {
        Self::new("Caixas simuladas", &[48_000.0], &[Sample::Float32])
            .connected_by(Some(kAudioDeviceTransportTypeBuiltIn), Some(SPEAKERS))
    }

    /// Sem isto, o device é USB.
    pub(crate) fn connected_by(mut self, transport: Option<u32>, source: Option<u32>) -> Self {
        self.transport = transport;
        self.source = source;
        self
    }

    /// Um DAC externo que publica inteiros de 16 e 24 bits.
    pub(crate) fn dac() -> Self {
        let rates = [44_100.0, 48_000.0, 88_200.0, 96_000.0];
        Self::new("DAC simulado", &rates, &[Sample::Int16, Sample::Int24])
    }

    /// Vale para todos os formatos que o device publica.
    pub(crate) fn with_callback_format(mut self, callback: CallbackFormat) -> Self {
        for layout in &mut self.layouts {
            layout.callback = callback;
        }
        let original = Layout {
            callback,
            ..self.original
        };
        self.starting_in(original)
    }

    /// Antes do player o device está em `layout`, que pode não ser o primeiro da lista.
    pub(crate) fn starting_in(mut self, layout: Layout) -> Self {
        assert!(self.layouts.contains(&layout), "o device não o publica");
        self.settings.physical = layout;
        self.original = layout;
        self
    }

    /// O device deixa de aceitar o último rate que publicava.
    pub(crate) fn forget_last_rate(&mut self) {
        self.rates.pop();
    }

    pub(crate) fn with_continuous_rates(mut self) -> Self {
        self.publishes = PublishedRates::WholeRange;
        self
    }

    /// O AC-3 que atravessa sem decodificar. No SPDIF ele tem a cara do PCM de 16 bits em estéreo: só o id do
    /// formato o denuncia.
    pub(crate) fn with_passthrough(mut self) -> Self {
        self.passthrough = Some(Format {
            mFormatID: kAudioFormat60958AC3,
            ..Layout::mixable(Sample::Int16).format(0.0)
        });
        self
    }

    /// As faixas de rate, cada uma com o mínimo e o máximo.
    fn published_ranges(&self) -> Vec<(f64, f64)> {
        match self.publishes {
            PublishedRates::OneByOne => self.rates.iter().map(|&rate| (rate, rate)).collect(),
            PublishedRates::WholeRange => {
                let minimum = self.rates.iter().copied().fold(f64::INFINITY, f64::min);
                let maximum = self.rates.iter().copied().fold(0.0, f64::max);
                vec![(minimum, maximum)]
            }
        }
    }

    /// Um `AudioStreamRangedDescription` por formato: ele e a faixa de rates em que vale.
    fn published_formats(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for range in self.published_ranges() {
            let rate = match self.publishes {
                PublishedRates::OneByOne => range.0,
                PublishedRates::WholeRange => 0.0,
            };
            let mut formats = Vec::new();
            if let Some(passthrough) = self.passthrough {
                formats.push(Format {
                    mSampleRate: rate,
                    ..passthrough
                });
            }
            for layout in &self.layouts {
                formats.push(layout.format(rate));
            }
            for format in &formats {
                out.extend(format_bytes(format));
                out.extend(range_bytes(range));
            }
        }
        out
    }

    pub(crate) fn with_surprise_format(mut self, format: Format) -> Self {
        self.surprise = Some(format);
        self
    }

    pub(crate) fn with_physical_surprise(mut self, format: Format) -> Self {
        self.physical_surprise = Some(format);
        self
    }

    /// Os frames que o próprio device guarda, fora o bloco, a margem de segurança e o stream.
    pub(crate) fn with_latency(mut self, latency: u32) -> Self {
        self.latency = latency;
        self
    }

    pub(crate) fn with_largest_block(mut self, frames: u32) -> Self {
        self.largest_block = Some(frames);
        self
    }

    /// Sem volume, o device também não tem mudo, salvo com `with_mute_control` ou `muted`.
    pub(crate) fn with_volume(mut self, volume: Option<f32>) -> Self {
        self.settings.volume = volume;
        if volume.is_none() {
            self.mute = None;
        }
        self
    }

    pub(crate) fn muted(mut self) -> Self {
        self.mute = Some(1);
        self
    }

    pub(crate) fn with_mute_control(mut self) -> Self {
        self.mute = Some(0);
        self
    }

    pub(crate) fn with_balance(mut self, balance: f32) -> Self {
        self.balance = Some(balance);
        self
    }

    /// O defeito aparece com o device já em uso.
    pub(crate) fn develop(&mut self, fault: Fault) {
        self.faults.push(fault);
    }

    pub(crate) fn recover_from(&mut self, fault: Fault) {
        self.faults.retain(|known| *known != fault);
    }

    pub(crate) fn with_faults(mut self, faults: &[Fault]) -> Self {
        self.faults = faults.to_vec();
        self
    }

    pub(crate) fn has(&self, fault: Fault) -> bool {
        self.faults.contains(&fault)
    }

    /// Do que o callback entregou, quanto ainda não saiu do device.
    pub(crate) fn in_flight(&self) -> u32 {
        let safety_offset = if self.has(Fault::NoSafetyOffset) {
            0
        } else {
            SAFETY_OFFSET
        };
        self.largest_block.unwrap_or(BLOCK) + safety_offset + self.latency + STREAM_LATENCY
    }

    pub(crate) fn is_taken(&self) -> bool {
        self.settings.hogged || self.other_app
    }

    /// Como o device está, ou vai estar assim que assentar.
    pub(crate) fn settled(&self) -> Settings {
        match self.upcoming {
            Some(Upcoming { rate, physical, .. }) => Settings {
                rate,
                physical,
                ..self.settings
            },
            None => self.settings,
        }
    }

    pub(crate) fn adjust_by_hand(&mut self, settings: Settings) {
        self.settings = settings;
        self.upcoming = None;
    }

    /// O ouvinte mexe no volume pelo teclado ou pelo próprio aparelho.
    pub(crate) fn turn_volume(&mut self, volume: f32, muted: bool) {
        self.settings.volume = Some(volume);
        self.mute = Some(u32::from(muted));
    }

    pub(crate) fn format_for_callback(&self) -> Format {
        if let Some(surprise) = self.surprise.filter(|_| self.written) {
            return surprise;
        }
        let Settings { rate, physical, .. } = self.settings;
        physical.format_for_callback(rate)
    }

    /// A propriedade existe, mesmo que a leitura dela falhe.
    pub(crate) fn publishes(&mut self, object: AudioObjectID, selector: u32) -> bool {
        selector == kAudioDevicePropertyVolumeScalar && self.has(Fault::VolumeUnreadable)
            || selector == kAudioDevicePropertyMute && self.has(Fault::MuteUnreadable)
            || selector == kAudioDevicePropertyStereoPan && self.has(Fault::BalanceUnreadable)
            || selector == kAudioDevicePropertyUsesVariableBufferFrameSizes
                && self.has(Fault::LargestBlockUnreadable)
            || self.read(object, selector).is_ok()
    }

    pub(crate) fn lets_write(&self, selector: u32) -> bool {
        selector != kAudioDevicePropertyVolumeScalar || !self.has(Fault::VolumeFixed)
    }

    /// Os bytes de uma propriedade do device ou do stream dele.
    pub(crate) fn read(
        &mut self,
        object: AudioObjectID,
        selector: u32,
    ) -> Result<Vec<u8>, OSStatus> {
        if !self.alive {
            return Err(BAD_OBJECT);
        }
        if object == self.stream {
            self.read_stream(selector)
        } else {
            self.read_device(selector)
        }
    }

    #[expect(
        non_upper_case_globals,
        reason = "os nomes são os do cabeçalho da Apple"
    )]
    fn read_stream(&mut self, selector: u32) -> Result<Vec<u8>, OSStatus> {
        let hides = |fault| self.written && self.has(fault);
        match selector {
            kAudioStreamPropertyPhysicalFormat if hides(Fault::PhysicalFormatUnreadable) => {
                Err(UNKNOWN_PROPERTY)
            }
            kAudioStreamPropertyVirtualFormat if hides(Fault::CallbackFormatUnreadable) => {
                Err(UNKNOWN_PROPERTY)
            }
            kAudioStreamPropertyPhysicalFormat => {
                self.settle_a_little();
                let Settings { rate, physical, .. } = self.settings;
                let surprise = self.physical_surprise.filter(|_| self.written);
                Ok(format_bytes(&surprise.unwrap_or(physical.format(rate))))
            }
            kAudioStreamPropertyVirtualFormat => Ok(format_bytes(&self.read_callback_format())),
            kAudioStreamPropertyLatency => Ok(STREAM_LATENCY.to_ne_bytes().to_vec()),
            kAudioStreamPropertyAvailablePhysicalFormats => Ok(self.published_formats()),
            _ => Err(UNKNOWN_PROPERTY),
        }
    }

    #[expect(
        non_upper_case_globals,
        reason = "os nomes são os do cabeçalho da Apple"
    )]
    fn read_device(&mut self, selector: u32) -> Result<Vec<u8>, OSStatus> {
        match selector {
            kAudioDevicePropertyVolumeScalar
            | kAudioDevicePropertyVolumeDecibels
            | kAudioDevicePropertyMute
            | kAudioDevicePropertyStereoPan => self.read_volume(selector),
            kAudioObjectPropertyName => Ok(retained_string(self.name)),
            kAudioDevicePropertyDeviceUID => Ok(retained_string(&format!("uid-{}", self.id))),
            kAudioDevicePropertyStreams => Ok(self.stream.to_ne_bytes().to_vec()),
            kAudioDevicePropertyAvailableNominalSampleRates => {
                let mut out = Vec::new();
                for range in self.published_ranges() {
                    out.extend(range_bytes(range));
                }
                Ok(out)
            }
            kAudioDevicePropertyNominalSampleRate => {
                self.settle_a_little();
                Ok(self.settings.rate.to_ne_bytes().to_vec())
            }
            kAudioDevicePropertyBufferFrameSize if self.has(Fault::BlockUnreadable) => {
                Err(UNKNOWN_PROPERTY)
            }
            kAudioDevicePropertyBufferFrameSize => Ok(BLOCK.to_ne_bytes().to_vec()),
            kAudioDevicePropertyUsesVariableBufferFrameSizes
                if self.has(Fault::LargestBlockUnreadable) =>
            {
                Err(ILLEGAL_OPERATION)
            }
            kAudioDevicePropertyUsesVariableBufferFrameSizes => {
                let largest = self.largest_block.ok_or(UNKNOWN_PROPERTY)?;
                Ok(largest.to_ne_bytes().to_vec())
            }
            kAudioDevicePropertySafetyOffset if self.has(Fault::NoSafetyOffset) => {
                Err(UNKNOWN_PROPERTY)
            }
            kAudioDevicePropertySafetyOffset => Ok(SAFETY_OFFSET.to_ne_bytes().to_vec()),
            kAudioDevicePropertyLatency if self.has(Fault::LatencyUnreadable) => {
                Err(UNKNOWN_PROPERTY)
            }
            kAudioDevicePropertyLatency if self.has(Fault::LatencyAbsurd) => {
                Ok(u32::MAX.to_ne_bytes().to_vec())
            }
            kAudioDevicePropertyLatency => Ok(self.latency.to_ne_bytes().to_vec()),
            kAudioDevicePropertyDeviceIsAlive => Ok(1u32.to_ne_bytes().to_vec()),
            kAudioDevicePropertyHogMode if self.has(Fault::HogUnreadable) => Err(UNKNOWN_PROPERTY),
            kAudioDevicePropertyHogMode => Ok(self.hog_owner().to_ne_bytes().to_vec()),
            kAudioDevicePropertyTransportType => published(self.transport),
            kAudioDevicePropertyDataSource => published(self.source),
            _ => Err(UNKNOWN_PROPERTY),
        }
    }

    /// O que muda a força do som em cada lado.
    #[expect(
        non_upper_case_globals,
        reason = "os nomes são os do cabeçalho da Apple"
    )]
    fn read_volume(&self, selector: u32) -> Result<Vec<u8>, OSStatus> {
        let volume = self
            .settings
            .volume
            .filter(|_| !self.has(Fault::VolumeUnreadable) && !self.has(Fault::VolumeGone));
        let level = match selector {
            kAudioDevicePropertyVolumeScalar => self.volume_in_cache().or(volume),
            kAudioDevicePropertyVolumeDecibels if self.has(Fault::DecibelsUnreadable) => None,
            kAudioDevicePropertyVolumeDecibels => {
                let full = if self.has(Fault::GainAtFull) {
                    6.0
                } else {
                    0.0
                };
                volume.map(|scalar| full - 63.5 * (1.0 - scalar))
            }
            kAudioDevicePropertyStereoPan if self.has(Fault::BalanceUnreadable) => None,
            kAudioDevicePropertyStereoPan => self.balance,
            kAudioDevicePropertyMute => {
                let readable = !self.has(Fault::MuteUnreadable);
                return published(self.mute.filter(|_| readable));
            }
            _ => None,
        };
        let level = level.ok_or(UNKNOWN_PROPERTY)?;
        Ok(level.to_ne_bytes().to_vec())
    }

    /// Menos que os 30 ms que o player espera antes de conferir.
    fn volume_in_cache(&self) -> Option<f32> {
        const CACHED_FOR: Duration = Duration::from_millis(28);
        let (volume, written_at) = self.cached_volume?;
        (written_at.elapsed() < CACHED_FOR).then_some(volume)
    }

    fn hog_owner(&self) -> pid_t {
        const NOBODY: pid_t = -1;
        /// O launchd, que existe em todo Mac e nunca é este processo.
        const OTHER_APP: pid_t = 1;
        if self.other_app {
            OTHER_APP
        } else if self.settings.hogged {
            std::process::id().cast_signed()
        } else {
            NOBODY
        }
    }

    /// Aplica uma escrita do player, ou responde com o defeito que o device tem.
    pub(crate) fn write(&mut self, request: &Request) -> Result<(), OSStatus> {
        if !self.alive {
            return Err(BAD_OBJECT);
        }
        self.written = true;
        match *request {
            Request::Hog => self.write_hog(),
            Request::Rate(rate) => self.write_rate(rate),
            Request::PhysicalFormat(format) => self.write_physical_format(&format),
            Request::CallbackFormat(format) => {
                accept(same_format(&format, &self.format_for_callback()))
            }
            Request::Volume(scalar) => self.write_volume(scalar),
        }
    }

    fn write_hog(&mut self) -> Result<(), OSStatus> {
        if self.has(Fault::HogRefused) {
            return Err(ILLEGAL_OPERATION);
        }
        if self.has(Fault::HogWonByOtherApp) {
            self.other_app = true;
        }
        if !self.has(Fault::HogIgnored) && !self.other_app {
            self.settings.hogged = !self.settings.hogged;
        }
        Ok(())
    }

    fn write_rate(&mut self, rate: f64) -> Result<(), OSStatus> {
        let changes = !same_rate(rate, self.settings.rate);
        // Todo device daqui começa no primeiro rate da lista.
        let original = same_rate(rate, self.rates[0]);
        accept(!(changes && self.has(Fault::RateRefused)))?;
        accept(!(changes && original && self.has(Fault::OriginalRateRefused)))?;
        if self.has(Fault::RateIgnored) {
            return Ok(());
        }
        accept(self.rates.iter().any(|&known| same_rate(known, rate)))?;
        let Settings { physical, .. } = self.settled();
        self.adopt(rate, physical);
        Ok(())
    }

    /// Recusa o formato de um rate que o device ainda não assumiu.
    fn write_physical_format(&mut self, format: &Format) -> Result<(), OSStatus> {
        let mut published = None;
        for &layout in &self.layouts {
            if same_format(&layout.format(format.mSampleRate), format) {
                published = Some(layout);
            }
        }
        let layout = published.ok_or(UNSUPPORTED_FORMAT)?;
        let changes = layout != self.settings.physical;
        let original = layout == self.original;
        accept(!(changes && self.has(Fault::PhysicalFormatRefused)))?;
        accept(!(original && self.has(Fault::OriginalFormatRefused)))?;
        accept(same_rate(format.mSampleRate, self.settings.rate))?;
        if self.has(Fault::PhysicalFormatIgnored)
            || original && self.has(Fault::OriginalFormatIgnored)
        {
            return Ok(());
        }
        if self.has(Fault::PhysicalFormatSettlesOnVolume) {
            self.upcoming = Some(Upcoming {
                rate: self.settings.rate,
                physical: layout,
                reads_left: u32::MAX,
            });
            return Ok(());
        }
        let rate = if self.has(Fault::RateFallsBack) {
            self.rates[0]
        } else {
            self.settings.rate
        };
        self.adopt(rate, layout);
        Ok(())
    }

    fn read_callback_format(&mut self) -> Format {
        self.callback_format_reads += 1;
        if let Some(outdated) = self.outdated_callback.as_mut()
            && outdated.reads_left > 0
        {
            outdated.reads_left -= 1;
            return outdated.format;
        }
        self.format_for_callback()
    }

    fn adopt(&mut self, rate: f64, physical: Layout) {
        const READS_TO_SETTLE: u32 = 2;
        if self.has(Fault::CallbackSettlesLate) {
            // A da aquisição vê o formato velho, e a da conferência já veria o novo.
            self.outdated_callback = Some(Outdated {
                format: self.format_for_callback(),
                reads_left: 1,
            });
        }
        if self.has(Fault::SettlesLate) {
            self.upcoming = Some(Upcoming {
                rate,
                physical,
                reads_left: READS_TO_SETTLE,
            });
            return;
        }
        self.settings.rate = rate;
        self.settings.physical = physical;
    }

    fn settle_a_little(&mut self) {
        let Some(upcoming) = self.upcoming.as_mut() else {
            return;
        };
        if upcoming.reads_left > 0 {
            upcoming.reads_left -= 1;
            return;
        }
        self.settings = self.settled();
        self.upcoming = None;
    }

    fn write_volume(&mut self, scalar: f32) -> Result<(), OSStatus> {
        if self.has(Fault::PhysicalFormatSettlesOnVolume) {
            self.settings = self.settled();
            self.upcoming = None;
        }
        if self.has(Fault::GoneOnVolume) {
            self.alive = false;
            return Err(BAD_OBJECT);
        }
        if self.has(Fault::FirstVolumeOnlyCached) {
            self.recover_from(Fault::FirstVolumeOnlyCached);
            self.cached_volume = Some((scalar, Instant::now()));
            return Ok(());
        }
        if self.has(Fault::FirstVolumeIgnored) {
            self.faults
                .retain(|fault| *fault != Fault::FirstVolumeIgnored);
            return Ok(());
        }
        let volume = self
            .settings
            .volume
            .filter(|_| !self.has(Fault::VolumeGone))
            .ok_or(UNKNOWN_PROPERTY)?;
        let stuck = scalar > volume && self.has(Fault::VolumeNeverRises);
        if !stuck && !self.has(Fault::VolumeIgnored) {
            let coarse = self.has(Fault::CoarseVolume);
            self.settings.volume = Some(if coarse {
                (scalar * 10.0).round() / 10.0
            } else {
                scalar
            });
        }
        Ok(())
    }
}

/// O que o player pode escrever num device.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Request {
    /// Sem o valor: o HAL o ignora e alterna a posse.
    Hog,
    Rate(f64),
    PhysicalFormat(Format),
    CallbackFormat(Format),
    Volume(f32),
}

fn published(code: Option<u32>) -> Result<Vec<u8>, OSStatus> {
    let code = code.ok_or(UNKNOWN_PROPERTY)?;
    Ok(code.to_ne_bytes().to_vec())
}

fn accept(supported: bool) -> Result<(), OSStatus> {
    supported.then_some(()).ok_or(UNSUPPORTED_FORMAT)
}

fn same_rate(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.5
}

fn same_format(a: &Format, b: &Format) -> bool {
    format_bytes(a) == format_bytes(b)
}

/// Campo a campo, na ordem da struct em C, que não tem bytes de preenchimento.
fn format_bytes(format: &Format) -> Vec<u8> {
    let Format {
        mSampleRate: rate,
        mFormatID,
        mFormatFlags,
        mBytesPerPacket,
        mFramesPerPacket,
        mBytesPerFrame,
        mChannelsPerFrame,
        mBitsPerChannel,
        mReserved,
    } = *format;
    let mut out = rate.to_ne_bytes().to_vec();
    for field in [
        mFormatID,
        mFormatFlags,
        mBytesPerPacket,
        mFramesPerPacket,
        mBytesPerFrame,
        mChannelsPerFrame,
        mBitsPerChannel,
        mReserved,
    ] {
        out.extend(field.to_ne_bytes());
    }
    out
}

/// Um `AudioValueRange`: o mínimo e o máximo.
fn range_bytes((minimum, maximum): (f64, f64)) -> Vec<u8> {
    [minimum.to_ne_bytes(), maximum.to_ne_bytes()].concat()
}

/// O ponteiro de uma `CFString` já retida: quem lê a propriedade é quem libera, como no HAL.
fn retained_string(text: &str) -> Vec<u8> {
    let text = CString::new(text).expect("o nome do device não tem byte nulo");
    // SAFETY: `text` vive até a chamada voltar e termina em nulo. O alocador nulo é o padrão.
    let string = unsafe {
        CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), kCFStringEncodingUTF8)
    };
    string.expose_provenance().to_ne_bytes().to_vec()
}
