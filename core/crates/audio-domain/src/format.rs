//! Núcleo puro da decisão de formato. Nenhuma dependência de Core Audio, para que a regra
//! que determina se a reprodução é bit-perfect possa ser testada sem tocar em hardware.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SampleType {
    Integer,
    Float,
}

/// Um formato físico oferecido pelo device. `index` aponta para a posição do
/// `AudioStreamBasicDescription` correspondente na lista que a camada HAL enumerou: o núcleo
/// decide qual usar, a camada HAL sabe como aplicá-lo.
///
/// Interfaces profissionais publicam formatos com faixa contínua em vez de uma taxa fixa.
/// Quando `sample_rate_maximum` excede o mínimo, qualquer taxa dentro da faixa serve; com os
/// dois zerados, apenas `sample_rate` vale.
#[derive(Clone, Copy, Debug)]
pub struct PhysicalFormatDesc {
    pub index: i32,
    pub sample_rate: f64,
    pub sample_type: SampleType,
    pub bits_per_channel: u32,
    pub channels: u32,
    /// Num formato misturável o HAL põe o mixer na frente, e o callback recebe float32. Nos outros, o
    /// callback recebe o próprio formato físico.
    pub mixable: bool,
    pub sample_rate_minimum: f64,
    pub sample_rate_maximum: f64,
}

impl PhysicalFormatDesc {
    /// O tipo da amostra que o callback vai receber, e os bits dela.
    fn callback_sample(&self) -> (SampleType, u32) {
        if self.mixable {
            (SampleType::Float, FLOAT32_BITS)
        } else {
            (self.sample_type, self.bits_per_channel)
        }
    }
}

/// Devices podem publicar rates discretos (minimum == maximum) ou faixas contínuas.
#[derive(Clone, Copy, Debug)]
pub struct SampleRateRange {
    pub minimum: f64,
    pub maximum: f64,
}

/// A resolução do arquivo. A faixa com perda não tem profundidade de bits: o decodificador
/// entrega float32, e o app não pode alterá-lo (ADR 0004).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Resolution {
    Lossless { sample_type: SampleType, bits: u32 },
    Lossy { bitrate_kbps: Option<u32> },
}

#[derive(Clone, Copy, Debug)]
pub struct FileFormat {
    pub sample_rate: f64,
    pub resolution: Resolution,
    pub channels: u32,
}

impl FileFormat {
    pub fn bit_depth(&self) -> Option<u32> {
        match self.resolution {
            Resolution::Lossless {
                sample_type: _,
                bits,
            } => Some(bits),
            Resolution::Lossy { .. } => None,
        }
    }

    pub fn bitrate_kbps(&self) -> Option<u32> {
        match self.resolution {
            Resolution::Lossless { .. } => None,
            Resolution::Lossy { bitrate_kbps } => bitrate_kbps,
        }
    }

    /// A faixa como sai de quem trabalha em float32: de um inteiro maior, sobram os bits que o float32
    /// guarda exatos.
    #[must_use]
    pub fn through_float32(&self) -> Self {
        let resolution = match self.resolution {
            Resolution::Lossless {
                sample_type: SampleType::Integer,
                bits,
            } => Resolution::Lossless {
                sample_type: SampleType::Integer,
                bits: bits.min(FLOAT_EXACT_BITS),
            },
            Resolution::Lossless {
                sample_type: SampleType::Float,
                bits: _,
            }
            | Resolution::Lossy { bitrate_kbps: _ } => self.resolution,
        };
        Self {
            resolution,
            ..*self
        }
    }
}

/// Por onde a faixa vai do decodificador ao device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Ninguém mexe nela: o callback tem de receber as amostras do arquivo.
    Direct,
    /// O filtro do modo afinado (ADR 0003) ou o mixer do compartilhado (ADR 0005), que trabalham em float32.
    ThroughFloat32,
}

#[derive(Clone, Debug, Default)]
pub struct DeviceCaps {
    pub rates: Vec<SampleRateRange>,
    pub physical_formats: Vec<PhysicalFormatDesc>,
}

#[derive(Clone, Debug)]
pub struct Decision {
    pub play: bool,
    pub sample_rate: f64,
    pub physical_format_index: i32,
    pub duplicate_mono_to_stereo: bool,
    pub reason: String,
}

impl Default for Decision {
    fn default() -> Self {
        Self {
            play: false,
            sample_rate: 0.0,
            physical_format_index: -1,
            duplicate_mono_to_stereo: false,
            reason: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FormatCheck {
    pub ok: bool,
    pub reason: String,
}

// Rates são valores inteiros na prática (44100, 96000...), separados por milhares.
pub fn same_rate(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.5
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "um rate cabe de sobra num `i64`"
)]
fn rate_text(rate: f64) -> String {
    format!("{}", rate.round() as i64)
}

fn supported_rates_text(rates: &[SampleRateRange]) -> String {
    let mut out = String::new();
    for r in rates {
        if !out.is_empty() {
            out.push_str(", ");
        }
        if same_rate(r.minimum, r.maximum) {
            out.push_str(&rate_text(r.minimum));
        } else {
            #[expect(
                clippy::format_push_string,
                reason = "`write!` devolveria um `Result` que não tem como falhar"
            )]
            out.push_str(&format!(
                "{}-{}",
                rate_text(r.minimum),
                rate_text(r.maximum)
            ));
        }
    }
    if out.is_empty() {
        "nenhum".to_string()
    } else {
        out
    }
}

fn rate_is_supported(rate: f64, rates: &[SampleRateRange]) -> bool {
    rates
        .iter()
        .any(|r| rate >= r.minimum - 0.5 && rate <= r.maximum + 0.5)
}

// float32 tem 24 bits de mantissa: inteiros de até 24 bits sobrevivem à ida e volta sem
// perda. Acima disso a conversão deixaria de ser exata e o formato é recusado.
const FLOAT_EXACT_BITS: u32 = 24;

/// O float que o decodificador entrega na faixa com perda, e o único do arquivo sem perda que toca.
const FLOAT32_BITS: u32 = 32;

// O float32, do decodificador na faixa com perda (ADR 0004) ou do próprio arquivo, só chega intacto a outro
// float32, no físico e no callback: num inteiro ele seria arredondado, e os picos acima de 0 dB, cortados.
fn preserves_every_bit(
    sample_type: SampleType,
    bits_per_channel: u32,
    resolution: Resolution,
) -> bool {
    match (delivered_sample(resolution), sample_type) {
        ((SampleType::Integer, bits), SampleType::Float) => {
            bits <= FLOAT_EXACT_BITS && bits_per_channel >= FLOAT32_BITS
        }
        ((SampleType::Integer, bits), SampleType::Integer) => bits_per_channel >= bits,
        ((SampleType::Float, bits), SampleType::Float) => {
            bits == FLOAT32_BITS && bits_per_channel == FLOAT32_BITS
        }
        ((SampleType::Float, _), SampleType::Integer) => false,
    }
}

/// O que o decodificador entrega de cada faixa: o tipo da amostra e os bits dela.
fn delivered_sample(resolution: Resolution) -> (SampleType, u32) {
    match resolution {
        Resolution::Lossless { sample_type, bits } => (sample_type, bits),
        Resolution::Lossy { bitrate_kbps: _ } => (SampleType::Float, FLOAT32_BITS),
    }
}

// Um formato serve à taxa pedida se a declara diretamente ou se publica uma faixa contínua
// que a contém — o caso das interfaces profissionais, que anunciam a faixa em vez de listar
// cada taxa.
fn format_covers_rate(fmt: &PhysicalFormatDesc, rate: f64) -> bool {
    if fmt.sample_rate_maximum > fmt.sample_rate_minimum {
        return rate >= fmt.sample_rate_minimum - 0.5 && rate <= fmt.sample_rate_maximum + 0.5;
    }
    same_rate(fmt.sample_rate, rate)
}

/// O que impede um formato do device de receber a faixa. O maior é o do formato que chegou mais perto.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Obstacle {
    Rate,
    Channels,
    Bits,
    /// Guarda a faixa, mas o callback receberia uma amostra que não ocupa bytes inteiros.
    CallbackLayout,
    /// Guarda a faixa, mas o callback, que vem antes dele, não.
    CallbackBits,
}

fn obstacle(fmt: &PhysicalFormatDesc, file: &FileFormat, route: Route) -> Option<Obstacle> {
    if !format_covers_rate(fmt, file.sample_rate) {
        return Some(Obstacle::Rate);
    }
    if fmt.channels < file.channels {
        return Some(Obstacle::Channels);
    }
    if !preserves_every_bit(fmt.sample_type, fmt.bits_per_channel, file.resolution) {
        return Some(Obstacle::Bits);
    }
    let (sample_type, bits) = fmt.callback_sample();
    if !fills_whole_bytes(bits) {
        return Some(Obstacle::CallbackLayout);
    }
    let delivered = match route {
        Route::Direct => *file,
        Route::ThroughFloat32 => file.through_float32(),
    };
    if !preserves_every_bit(sample_type, bits, delivered.resolution) {
        return Some(Obstacle::CallbackBits);
    }
    None
}

/// Fora disso o lugar da amostra no container fica ambíguo, e o palpite errado vira ruído.
fn fills_whole_bytes(bits: u32) -> bool {
    bits.is_multiple_of(8)
}

/// Por que nenhum formato do device serve. `obstacles` traz o de cada um.
fn refusal(file: &FileFormat, obstacles: &[Obstacle]) -> String {
    let rate = rate_text(file.sample_rate);
    let channels = file.channels;
    let mut nearest = Obstacle::Rate;
    for &found in obstacles {
        nearest = nearest.max(found);
    }
    match nearest {
        Obstacle::Channels => {
            return format!(
                "nenhum formato físico do device em {rate} Hz leva os {channels} canais do arquivo"
            );
        }
        Obstacle::CallbackLayout => {
            return format!(
                "o formato físico do device em {rate} Hz que serviria à faixa não tem bits múltiplos de \
                 8, e o player não sabe entregar nele"
            );
        }
        Obstacle::CallbackBits => {
            return format!(
                "o device tem formato físico para a faixa em {rate} Hz, mas o macOS só chega a ele por \
                 float32, que guarda {FLOAT_EXACT_BITS} bits de um inteiro; tocar assim arredondaria o \
                 arquivo"
            );
        }
        Obstacle::Rate | Obstacle::Bits => {}
    }
    // Um formato com menos canais pode ter os bits que faltaram nos outros.
    let place = if obstacles.contains(&Obstacle::Channels) {
        format!("{rate} Hz e com {channels} canais ou mais")
    } else {
        format!("{rate} Hz")
    };
    match file.resolution {
        Resolution::Lossless {
            sample_type: SampleType::Float,
            bits: FLOAT32_BITS,
        } => format!(
            "nenhum formato físico do device em {place} é float32; entregar em inteiro \
             arredondaria o arquivo e cortaria os picos acima de 0 dB"
        ),
        Resolution::Lossless {
            sample_type: _,
            bits,
        } => format!("nenhum formato físico do device em {place} comporta {bits} bits sem perda"),
        Resolution::Lossy { .. } => format!(
            "nenhum formato físico do device em {place} é float32; entregar em inteiro \
             arredondaria o que o decodificador produziu"
        ),
    }
}

/// Os canais do formato que ficariam mudos. O mono sai igual em dois.
fn silent_channels(fmt: &PhysicalFormatDesc, file: &FileFormat) -> u32 {
    fmt.channels.saturating_sub(file.channels.max(2))
}

// Entre os formatos íntegros: menos canais mudos ganha, inteiro ganha de float, e o menor bit
// depth suficiente ganha dos maiores — trocar bits de largura não perde informação, mas o menor é
// o mais direto.
fn is_better(
    candidate: &PhysicalFormatDesc,
    current: &PhysicalFormatDesc,
    file: &FileFormat,
) -> bool {
    let silent = silent_channels(candidate, file);
    let current_silent = silent_channels(current, file);
    if silent != current_silent {
        return silent < current_silent;
    }
    if candidate.sample_type != current.sample_type {
        return candidate.sample_type == SampleType::Integer;
    }
    candidate.bits_per_channel < current.bits_per_channel
}

/// Decide se o arquivo pode ser reproduzido sem resample, sem perda de bits e com todos os canais, e
/// com qual formato físico. Nunca escolhe um formato que exija conversão destrutiva, nem um que a
/// partida recusaria num device que obedece (`check_assumed` e `validate_interleaved_format`): quando não
/// há caminho íntegro, devolve `play == false` com o motivo preenchido.
pub fn negotiate(file: &FileFormat, route: Route, caps: &DeviceCaps) -> Decision {
    let mut d = Decision::default();

    if file.channels == 0 {
        d.reason = "arquivo sem canais de áudio".to_string();
        return d;
    }
    if caps.physical_formats.is_empty() {
        d.reason = "o device não publica nenhum formato físico em PCM".to_string();
        return d;
    }
    let mut offered = 0;
    for fmt in &caps.physical_formats {
        offered = offered.max(fmt.channels);
    }
    if file.channels > offered {
        d.reason = format!(
            "arquivo tem {} canais; o device oferece {offered}",
            file.channels
        );
        return d;
    }

    if !rate_is_supported(file.sample_rate, &caps.rates) {
        d.reason = format!(
            "arquivo em {} Hz; o device suporta: {}. Reproduzir exigiria resample.",
            rate_text(file.sample_rate),
            supported_rates_text(&caps.rates)
        );
        return d;
    }

    let mut best: Option<&PhysicalFormatDesc> = None;
    let mut obstacles = Vec::new();
    for fmt in &caps.physical_formats {
        if let Some(found) = obstacle(fmt, file, route) {
            obstacles.push(found);
            continue;
        }
        best = match best {
            None => Some(fmt),
            Some(current) if is_better(fmt, current, file) => Some(fmt),
            other => other,
        };
    }

    let Some(best) = best else {
        d.reason = refusal(file, &obstacles);
        return d;
    };

    d.play = true;
    d.sample_rate = file.sample_rate;
    d.physical_format_index = best.index;
    // Com mais canais, o decodificador põe o mono só no primeiro.
    d.duplicate_mono_to_stereo = file.channels == 1 && best.channels == 2;
    d.reason = format!(
        "{} Hz / {} bits {}",
        rate_text(file.sample_rate),
        best.bits_per_channel,
        if best.sample_type == SampleType::Float {
            "float"
        } else {
            "inteiro"
        }
    );
    d
}

/// O tipo da amostra, os bits e os canais de um formato, sem o rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatFamily {
    pub sample_type: SampleType,
    pub bits_per_channel: u32,
    pub channels: u32,
}

impl std::fmt::Display for FormatFamily {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            sample_type,
            bits_per_channel,
            channels,
        } = *self;
        let sample = match sample_type {
            SampleType::Integer => "inteiro",
            SampleType::Float => "float",
        };
        let plural = if channels == 1 { "canal" } else { "canais" };
        write!(
            f,
            "{sample} de {bits_per_channel} bits, {channels} {plural}"
        )
    }
}

/// A negociação do modo compartilhado, em que o device fica no formato físico em que está, `current`.
/// `exclusive_route` é por onde a faixa iria no exclusivo.
pub fn negotiate_shared(
    file: &FileFormat,
    exclusive_route: Route,
    caps: &DeviceCaps,
    current: FormatFamily,
) -> Decision {
    let shared = negotiate(file, Route::ThroughFloat32, &shared_caps(caps, current));
    if shared.play {
        return shared;
    }
    // Se nenhum formato do device serve ao mixer, o que falta é do device, e não do modo.
    let in_any_format = negotiate(file, Route::ThroughFloat32, caps);
    if !in_any_format.play {
        return in_any_format;
    }
    let advice = if negotiate(file, exclusive_route, caps).play {
        "; no modo exclusivo ela toca"
    } else {
        ""
    };
    Decision {
        reason: format!(
            "esta faixa não toca com o device em {current}, e o modo compartilhado não troca o formato \
             físico{advice}"
        ),
        ..shared
    }
}

/// No modo compartilhado o formato físico não é tocado: a negociação só vê os formatos da
/// família atual, em cada rate que o device oferece. Os índices ficam como estão, porque
/// apontam para a lista que a camada HAL enumerou.
fn shared_caps(caps: &DeviceCaps, current: FormatFamily) -> DeviceCaps {
    DeviceCaps {
        rates: caps.rates.clone(),
        physical_formats: caps
            .physical_formats
            .iter()
            .filter(|fmt| {
                fmt.sample_type == current.sample_type
                    && fmt.bits_per_channel == current.bits_per_channel
                    && fmt.channels == current.channels
            })
            .copied()
            .collect(),
    }
}

/// Um formato em PCM linear, sem o layout dos bytes.
#[derive(Clone, Copy, Debug)]
pub struct PcmFormat {
    pub sample_rate: f64,
    pub family: FormatFamily,
}

impl std::fmt::Display for PcmFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            sample_rate,
            family,
        } = *self;
        let rate = rate_text(sample_rate);
        write!(f, "{rate} Hz, {family}")
    }
}

/// O que o device assumiu depois de configurado. `None` é um formato que não é PCM linear.
#[derive(Clone, Copy, Debug)]
pub struct Assumed {
    pub nominal_rate: f64,
    pub physical: Option<PcmFormat>,
    pub callback: Option<PcmFormat>,
}

/// Confere se o device, como ficou, recebe a faixa sem perder um bit: nem no decodificador, que entrega no
/// formato do callback, nem no macOS, que leva dali ao físico. `Err` traz o que a faixa pede e o que o device
/// assumiu.
pub fn check_assumed(file: &FileFormat, assumed: &Assumed) -> Result<(), String> {
    let Assumed {
        nominal_rate,
        physical,
        callback,
    } = *assumed;
    let (sample_type, bits_per_channel) = delivered_sample(file.resolution);
    let asked = PcmFormat {
        sample_rate: file.sample_rate,
        family: FormatFamily {
            sample_type,
            bits_per_channel,
            channels: file.channels,
        },
    };
    let refusal = |what: String| {
        Err(format!(
            "o device não assumiu o que a faixa pede, e tocar assim a alteraria: ela pede {asked}, e {what}"
        ))
    };
    if !same_rate(nominal_rate, file.sample_rate) {
        let rate = rate_text(nominal_rate);
        return refusal(format!("o sample rate ficou em {rate} Hz"));
    }
    for (name, format) in [
        ("o formato físico", physical),
        ("o formato do callback", callback),
    ] {
        let Some(format) = format else {
            return refusal(format!("{name} não ficou em PCM linear"));
        };
        let FormatFamily {
            sample_type,
            bits_per_channel,
            channels,
        } = format.family;
        let preserved = same_rate(format.sample_rate, file.sample_rate)
            && preserves_every_bit(sample_type, bits_per_channel, file.resolution)
            && channels >= file.channels;
        if !preserved {
            return refusal(format!("{name} ficou em {format}"));
        }
    }
    Ok(())
}

/// Confere se um formato intercalado é internamente consistente antes de alimentar o device.
/// Um descasamento entre o que o decodificador produz e o que o DAC espera não soa como
/// distorção leve: soa como ruído branco em volume total.
pub fn validate_interleaved_format(
    bits_per_channel: u32,
    bytes_per_frame: u32,
    channels: u32,
) -> FormatCheck {
    let fail = |reason: String| FormatCheck { ok: false, reason };

    if channels == 0 {
        return fail("formato sem canais".to_string());
    }
    if bits_per_channel == 0 {
        return fail("formato sem profundidade de bits".to_string());
    }
    if bytes_per_frame == 0 {
        return fail("formato sem tamanho de frame".to_string());
    }
    if !fills_whole_bytes(bits_per_channel) {
        return fail(format!(
            "profundidade de {bits_per_channel} bits não é múltipla de 8; o layout no buffer seria ambíguo"
        ));
    }
    if !bytes_per_frame.is_multiple_of(channels) {
        return fail(format!(
            "frame de {bytes_per_frame} bytes não divide entre {channels} canais"
        ));
    }

    // O container por canal pode ser maior que a amostra (int24 dentro de 32 bits), nunca menor.
    let bytes_per_channel = bytes_per_frame / channels;
    if bytes_per_channel * 8 < bits_per_channel {
        return fail(format!(
            "container de {bytes_per_channel} bytes por canal não comporta amostras de {bits_per_channel} bits"
        ));
    }

    FormatCheck {
        ok: true,
        reason: String::new(),
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::assert_is_empty,
        clippy::unreadable_literal,
        reason = "os rates aparecem como na ficha do device, e o `assert!` confere só que há motivo"
    )]

    use super::*;

    /// No exclusivo e sem afinação, que é o caso de quase todos os testes.
    fn negotiate(file: &FileFormat, caps: &DeviceCaps) -> Decision {
        super::negotiate(file, Route::Direct, caps)
    }

    fn int_format(index: i32, rate: f64, bits: u32) -> PhysicalFormatDesc {
        PhysicalFormatDesc {
            index,
            sample_rate: rate,
            sample_type: SampleType::Integer,
            bits_per_channel: bits,
            channels: 2,
            mixable: true,
            sample_rate_minimum: 0.0,
            sample_rate_maximum: 0.0,
        }
    }

    fn float_format(index: i32, rate: f64) -> PhysicalFormatDesc {
        PhysicalFormatDesc {
            index,
            sample_rate: rate,
            sample_type: SampleType::Float,
            bits_per_channel: 32,
            channels: 2,
            mixable: true,
            sample_rate_minimum: 0.0,
            sample_rate_maximum: 0.0,
        }
    }

    fn non_mixable(format: PhysicalFormatDesc) -> PhysicalFormatDesc {
        PhysicalFormatDesc {
            mixable: false,
            ..format
        }
    }

    fn discrete(rate: f64) -> SampleRateRange {
        SampleRateRange {
            minimum: rate,
            maximum: rate,
        }
    }

    // Um DAC built-in típico do Apple Silicon: rates discretos, 24-bit inteiro em cada um.
    fn built_in_like() -> DeviceCaps {
        DeviceCaps {
            rates: vec![
                discrete(44100.0),
                discrete(48000.0),
                discrete(88200.0),
                discrete(96000.0),
            ],
            physical_formats: vec![
                int_format(0, 44100.0, 24),
                int_format(1, 48000.0, 24),
                int_format(2, 88200.0, 24),
                int_format(3, 96000.0, 24),
            ],
        }
    }

    fn file(rate: f64, bits: u32, channels: u32) -> FileFormat {
        FileFormat {
            sample_rate: rate,
            resolution: Resolution::Lossless {
                sample_type: SampleType::Integer,
                bits,
            },
            channels,
        }
    }

    fn float_file(rate: f64, bits: u32) -> FileFormat {
        FileFormat {
            sample_rate: rate,
            resolution: Resolution::Lossless {
                sample_type: SampleType::Float,
                bits,
            },
            channels: 2,
        }
    }

    #[test]
    fn a_faixa_sem_perda_tem_bits_e_a_com_perda_tem_kbps() {
        let lossless = file(44_100.0, 24, 2);
        assert_eq!(lossless.bit_depth(), Some(24));
        assert_eq!(lossless.bitrate_kbps(), None);

        for bitrate_kbps in [Some(256), None] {
            let lossy = FileFormat {
                resolution: Resolution::Lossy { bitrate_kbps },
                ..lossless
            };
            assert_eq!(lossy.bit_depth(), None);
            assert_eq!(lossy.bitrate_kbps(), bitrate_kbps);
        }
    }

    #[test]
    fn meio_hertz_de_diferenca_ja_e_outro_rate() {
        assert!(!same_rate(44_100.0, 44_100.5));
        assert!(same_rate(44_100.0, 44_100.25));
    }

    fn lossy(rate: f64) -> FileFormat {
        FileFormat {
            sample_rate: rate,
            resolution: Resolution::Lossy {
                bitrate_kbps: Some(256),
            },
            channels: 2,
        }
    }

    // O fone e as caixas do MacBook Air M1: só float32, em quatro rates discretos.
    fn mac_air_like() -> DeviceCaps {
        DeviceCaps {
            rates: vec![
                discrete(44100.0),
                discrete(48000.0),
                discrete(88200.0),
                discrete(96000.0),
            ],
            physical_formats: vec![
                float_format(0, 44100.0),
                float_format(1, 48000.0),
                float_format(2, 88200.0),
                float_format(3, 96000.0),
            ],
        }
    }

    #[test]
    fn rate_exatamente_suportado_e_aceito() {
        let d = negotiate(&file(96000.0, 24, 2), &built_in_like());

        assert!(d.play);
        assert_eq!(d.sample_rate, 96000.0);
        assert_eq!(d.physical_format_index, 3);
        assert!(!d.duplicate_mono_to_stereo);
    }

    #[test]
    fn rate_dentro_de_range_continuo_e_aceito() {
        let caps = DeviceCaps {
            rates: vec![SampleRateRange {
                minimum: 32000.0,
                maximum: 192000.0,
            }],
            physical_formats: vec![int_format(0, 176400.0, 24)],
        };

        let d = negotiate(&file(176400.0, 24, 2), &caps);

        assert!(d.play);
        assert_eq!(d.sample_rate, 176400.0);
    }

    // Interfaces profissionais publicam o formato físico com faixa contínua em vez de uma taxa
    // fixa. Recusar só porque a taxa do arquivo não é o extremo da faixa seria um falso negativo.
    #[test]
    fn formato_fisico_de_faixa_continua_aceita_taxa_interna() {
        let mut continuo = int_format(0, 44100.0, 24);
        continuo.sample_rate_minimum = 44100.0;
        continuo.sample_rate_maximum = 192000.0;
        let caps = DeviceCaps {
            rates: vec![SampleRateRange {
                minimum: 44100.0,
                maximum: 192000.0,
            }],
            physical_formats: vec![continuo],
        };

        let d = negotiate(&file(96000.0, 24, 2), &caps);

        assert!(d.play);
        assert_eq!(d.sample_rate, 96000.0);
        assert_eq!(d.physical_format_index, 0);
    }

    #[test]
    fn formato_fisico_de_faixa_continua_recusa_taxa_fora_da_faixa() {
        let mut continuo = int_format(0, 44100.0, 24);
        continuo.sample_rate_minimum = 44100.0;
        continuo.sample_rate_maximum = 96000.0;
        let caps = DeviceCaps {
            rates: vec![SampleRateRange {
                minimum: 44100.0,
                maximum: 192000.0,
            }],
            physical_formats: vec![continuo],
        };

        let d = negotiate(&file(192000.0, 24, 2), &caps);

        assert!(!d.play);
    }

    #[test]
    fn rate_nao_suportado_aborta() {
        let d = negotiate(&file(192000.0, 24, 2), &built_in_like());

        assert!(!d.play);
        assert_eq!(d.physical_format_index, -1);
        assert!(d.reason.contains("192000"));
        assert!(d.reason.contains("96000"));
    }

    #[test]
    fn arquivo_16_bits_usa_formato_de_24_quando_e_o_unico() {
        let d = negotiate(&file(44100.0, 16, 2), &built_in_like());

        assert!(d.play);
        assert_eq!(d.physical_format_index, 0);
    }

    #[test]
    fn escolhe_o_menor_bit_depth_que_comporta_o_arquivo() {
        let caps = DeviceCaps {
            rates: vec![discrete(44100.0)],
            physical_formats: vec![
                int_format(0, 44100.0, 32),
                int_format(1, 44100.0, 16),
                int_format(2, 44100.0, 24),
            ],
        };

        let d = negotiate(&file(44100.0, 24, 2), &caps);

        assert!(d.play);
        // 24 comporta 24; 16 não; 32 é maior que o necessário.
        assert_eq!(d.physical_format_index, 2);
    }

    #[test]
    fn nao_escolhe_bit_depth_menor_que_o_do_arquivo() {
        let caps = DeviceCaps {
            rates: vec![discrete(44100.0)],
            physical_formats: vec![int_format(0, 44100.0, 16)],
        };

        let d = negotiate(&file(44100.0, 24, 2), &caps);

        assert!(!d.play);
        assert!(d.reason.contains("24"));
    }

    #[test]
    fn float32_e_aceito_para_arquivo_de_ate_24_bits() {
        let caps = DeviceCaps {
            rates: vec![discrete(96000.0)],
            physical_formats: vec![float_format(0, 96000.0)],
        };

        let d = negotiate(&file(96000.0, 24, 2), &caps);

        assert!(d.play);
        assert_eq!(d.physical_format_index, 0);
    }

    // float32 tem 24 bits de mantissa: um inteiro de 32 bits não sobrevive à ida e volta.
    #[test]
    fn float32_nao_comporta_arquivo_de_32_bits_inteiros() {
        let caps = DeviceCaps {
            rates: vec![discrete(96000.0)],
            physical_formats: vec![float_format(0, 96000.0)],
        };

        let d = negotiate(&file(96000.0, 32, 2), &caps);

        assert!(!d.play);
        assert_eq!(d.physical_format_index, -1);
    }

    fn caps_at_96k(physical_formats: Vec<PhysicalFormatDesc>) -> DeviceCaps {
        DeviceCaps {
            rates: vec![discrete(96000.0)],
            physical_formats,
        }
    }

    #[test]
    fn arquivo_float32_so_toca_em_float32() {
        let float64 = PhysicalFormatDesc {
            bits_per_channel: 64,
            ..float_format(1, 96000.0)
        };
        let int32 = int_format(0, 96000.0, 32);
        let file = float_file(96000.0, 32);

        let both = negotiate(
            &file,
            &caps_at_96k(vec![int32, float64, float_format(2, 96000.0)]),
        );
        assert!(both.play, "{}", both.reason);
        assert_eq!(both.physical_format_index, 2);

        for other in [int32, float64] {
            let refused = negotiate(&file, &caps_at_96k(vec![other]));
            assert!(!refused.play, "{other:?}");
            assert_eq!(
                refused.reason,
                "nenhum formato físico do device em 96000 Hz é float32; entregar em inteiro \
                 arredondaria o arquivo e cortaria os picos acima de 0 dB"
            );
        }
    }

    #[test]
    fn arquivo_float_de_outra_largura_nao_toca_em_lugar_nenhum() {
        for bits in [16, 64] {
            for sample_type in [SampleType::Integer, SampleType::Float] {
                for physical_bits in [24, 32, 64] {
                    let physical = PhysicalFormatDesc {
                        sample_type,
                        ..int_format(0, 96000.0, physical_bits)
                    };
                    let d = negotiate(&float_file(96000.0, bits), &caps_at_96k(vec![physical]));

                    assert!(!d.play, "float de {bits} em {physical:?}");
                    let expected = format!("comporta {bits} bits sem perda");
                    assert!(d.reason.contains(&expected), "{}", d.reason);
                }
            }
        }
    }

    #[test]
    fn prefere_inteiro_a_float_no_mesmo_rate() {
        let caps = DeviceCaps {
            rates: vec![discrete(96000.0)],
            physical_formats: vec![float_format(0, 96000.0), int_format(1, 96000.0, 24)],
        };

        let d = negotiate(&file(96000.0, 24, 2), &caps);

        assert!(d.play);
        assert_eq!(d.physical_format_index, 1);
    }

    #[test]
    fn mono_e_duplicado_para_estereo() {
        let d = negotiate(&file(44100.0, 16, 1), &built_in_like());

        assert!(d.play);
        assert!(d.duplicate_mono_to_stereo);
    }

    #[test]
    fn arquivo_sem_canais_aborta() {
        let d = negotiate(&file(48000.0, 24, 0), &built_in_like());

        assert!(!d.play);
        assert!(d.reason.contains("sem canais"), "{}", d.reason);
    }

    #[test]
    fn mais_canais_que_o_device_aborta() {
        let d = negotiate(&file(48000.0, 24, 6), &built_in_like());

        assert!(!d.play);
        assert_eq!(d.reason, "arquivo tem 6 canais; o device oferece 2");
    }

    /// Com o callback em float32 quem converte para os 20 bits é o HAL, e a conta é exata.
    #[test]
    fn os_20_bits_so_servem_num_formato_misturavel() {
        let twenty = int_format(0, 96000.0, 20);
        let twenty_four = non_mixable(int_format(1, 96000.0, 24));
        for bits in [16, 20] {
            let track = file(96000.0, bits, 2);
            for (formats, index) in [
                (vec![twenty, twenty_four], 0),
                (vec![non_mixable(twenty), twenty_four], 1),
            ] {
                let d = negotiate(&track, &caps_at_96k(formats));

                assert!(d.play, "{}", d.reason);
                assert_eq!(d.physical_format_index, index);
            }

            let refused = negotiate(&track, &caps_at_96k(vec![non_mixable(twenty)]));
            assert!(!refused.play);
            assert!(
                refused.reason.contains("não tem bits múltiplos de 8"),
                "{}",
                refused.reason
            );
        }
    }

    /// Os dois têm 32 bits, e nenhum guarda o outro.
    #[test]
    fn com_float_e_inteiro_de_32_cada_faixa_vai_para_o_seu() {
        let int32 = non_mixable(int_format(0, 96000.0, 32));
        let float32 = non_mixable(float_format(1, 96000.0));
        for formats in [vec![int32, float32], vec![float32, int32]] {
            let caps = caps_at_96k(formats);
            for (file, index) in [(file(96000.0, 32, 2), 0), (float_file(96000.0, 32), 1)] {
                assert_eq!(negotiate(&file, &caps).physical_format_index, index);
            }
        }
    }

    /// A mantissa do float de 16 guarda 11 bits.
    #[test]
    fn um_float_menor_que_32_nao_guarda_uma_faixa_inteira() {
        let float16 = PhysicalFormatDesc {
            bits_per_channel: 16,
            ..float_format(0, 96000.0)
        };
        for bits in [16, 24] {
            let d = negotiate(&file(96000.0, bits, 2), &caps_at_96k(vec![float16]));

            assert!(!d.play);
            assert_eq!(
                d.reason,
                format!(
                    "nenhum formato físico do device em 96000 Hz comporta {bits} bits sem perda"
                )
            );
        }
    }

    /// O físico guarda os 32 bits, mas quem chega a ele por float32 leva 24. O filtro e o mixer já levam só
    /// 24, e o físico continua tendo de guardar o arquivo.
    #[test]
    fn o_inteiro_de_32_bits_quer_os_32_no_callback_so_na_rota_direta() {
        let track = file(96000.0, 32, 2);
        let mixable = int_format(0, 96000.0, 32);
        let both = caps_at_96k(vec![mixable, non_mixable(int_format(1, 96000.0, 32))]);
        let only_mixable = caps_at_96k(vec![mixable]);
        let float32 = caps_at_96k(vec![float_format(0, 96000.0)]);

        for (route, caps, index) in [
            (Route::Direct, &both, 1),
            (Route::Direct, &only_mixable, -1),
            (Route::ThroughFloat32, &both, 0),
            (Route::ThroughFloat32, &only_mixable, 0),
            (Route::ThroughFloat32, &float32, -1),
        ] {
            let d = super::negotiate(&track, route, caps);
            assert_eq!(d.physical_format_index, index, "{route:?} {}", d.reason);
        }
    }

    /// Inteiros e floats em 1, 2 e 8 canais, misturáveis ou não.
    fn every_format() -> Vec<PhysicalFormatDesc> {
        let mut formats = Vec::new();
        for channels in [1, 2, 8] {
            for mixable in [true, false] {
                for (sample_type, bits_per_channel) in [
                    (SampleType::Integer, 16),
                    (SampleType::Integer, 20),
                    (SampleType::Integer, 24),
                    (SampleType::Integer, 32),
                    (SampleType::Float, 16),
                    (SampleType::Float, 32),
                    (SampleType::Float, 64),
                ] {
                    formats.push(PhysicalFormatDesc {
                        sample_type,
                        channels,
                        mixable,
                        ..int_format(0, 96000.0, bits_per_channel)
                    });
                }
            }
        }
        formats
    }

    /// A partida num device que obedece: ele assume `fmt`, e o HAL põe o callback em float32 se der para
    /// misturar.
    fn start_accepts(delivered: &FileFormat, fmt: &PhysicalFormatDesc) -> bool {
        let physical = pcm(fmt.sample_type, fmt.bits_per_channel, fmt.channels);
        let callback = if fmt.mixable {
            pcm(SampleType::Float, 32, fmt.channels)
        } else {
            physical
        };
        let FormatFamily {
            sample_type: _,
            bits_per_channel,
            channels,
        } = callback.family;
        let bytes_per_frame = bits_per_channel.div_ceil(8) * channels;
        check_assumed(delivered, &assumed(physical, callback)).is_ok()
            && validate_interleaved_format(bits_per_channel, bytes_per_frame, channels).ok
    }

    /// Cada faixa com cada device de dois formatos.
    fn for_each_file_and_device(mut check: impl FnMut(&FileFormat, &DeviceCaps)) {
        let mut files = vec![lossy(96000.0), float_file(96000.0, 32)];
        for bits in [16, 20, 24, 32] {
            for channels in [1, 2, 6] {
                files.push(file(96000.0, bits, channels));
            }
        }
        for file in &files {
            for first in every_format() {
                for second in every_format() {
                    let second = PhysicalFormatDesc { index: 1, ..second };
                    check(file, &caps_at_96k(vec![first, second]));
                }
            }
        }
    }

    #[test]
    fn o_que_a_negociacao_escolhe_a_partida_aceita() {
        let mut chosen = 0;
        for_each_file_and_device(|file, caps| {
            for (route, delivered) in [
                (Route::Direct, *file),
                (Route::ThroughFloat32, file.through_float32()),
            ] {
                let d = super::negotiate(file, route, caps);
                let Ok(index) = usize::try_from(d.physical_format_index) else {
                    continue;
                };
                let fmt = &caps.physical_formats[index];
                assert!(start_accepts(&delivered, fmt), "{route:?} {file:?} {fmt:?}");
                chosen += 1;
            }
        });
        assert!(chosen > 10_000, "só {chosen} escolhas");
    }

    /// Só na rota direta: no filtro e no mixer, a partida cobra menos do que a negociação, que quer os bits do
    /// arquivo também no físico.
    #[test]
    fn a_negociacao_so_recusa_o_que_a_partida_recusaria() {
        let mut refused = 0;
        for_each_file_and_device(|file, caps| {
            if negotiate(file, caps).play {
                return;
            }
            for fmt in &caps.physical_formats {
                assert!(!start_accepts(file, fmt), "{file:?} {fmt:?}");
            }
            refused += 1;
        });
        assert!(refused > 1_000, "só {refused} recusas");
    }

    fn with_channels(format: PhysicalFormatDesc, channels: u32) -> PhysicalFormatDesc {
        PhysicalFormatDesc { channels, ..format }
    }

    /// Um receiver HDMI: 2 e 8 canais, em dois rates.
    fn hdmi_like() -> DeviceCaps {
        DeviceCaps {
            rates: vec![discrete(48000.0), discrete(192000.0)],
            physical_formats: vec![
                int_format(0, 48000.0, 24),
                with_channels(int_format(1, 48000.0, 16), 8),
                with_channels(int_format(2, 48000.0, 24), 8),
                int_format(3, 192000.0, 24),
            ],
        }
    }

    #[test]
    fn o_formato_escolhido_leva_todos_os_canais_da_faixa() {
        for (bits, channels, index) in [(16, 6, 1), (24, 6, 2), (24, 8, 2), (16, 2, 0), (16, 1, 0)]
        {
            let d = negotiate(&file(48000.0, bits, channels), &hdmi_like());

            assert!(d.play, "{}", d.reason);
            assert_eq!(
                d.physical_format_index, index,
                "{bits} bits, {channels} canais"
            );
            assert_eq!(d.duplicate_mono_to_stereo, channels == 1);
        }
    }

    /// O mono sai igual em dois canais. Num formato de um só, quem decide onde ele toca é o device; num de
    /// oito, ele sai no primeiro.
    #[test]
    fn o_mono_so_e_duplicado_se_o_formato_escolhido_tiver_dois_canais() {
        for channels in [1, 2, 8] {
            let caps = caps_at_96k(vec![with_channels(int_format(0, 96000.0, 24), channels)]);

            let d = negotiate(&file(96000.0, 24, 1), &caps);

            assert!(d.play, "{}", d.reason);
            assert_eq!(d.duplicate_mono_to_stereo, channels == 2, "{channels}");
        }
    }

    #[test]
    fn a_recusa_diz_se_faltou_canal_no_device_no_rate_ou_nos_bits() {
        for (file, reason) in [
            (
                file(48000.0, 24, 10),
                "arquivo tem 10 canais; o device oferece 8",
            ),
            (
                file(192000.0, 24, 6),
                "nenhum formato físico do device em 192000 Hz leva os 6 canais do arquivo",
            ),
            (
                file(48000.0, 32, 6),
                "nenhum formato físico do device em 48000 Hz e com 6 canais ou mais comporta 32 bits \
                 sem perda",
            ),
            (
                file(48000.0, 32, 2),
                "nenhum formato físico do device em 48000 Hz comporta 32 bits sem perda",
            ),
        ] {
            let d = negotiate(&file, &hdmi_like());

            assert!(!d.play);
            assert_eq!(d.reason, reason);
        }
    }

    #[test]
    fn rate_suportado_mas_sem_formato_fisico_no_rate_aborta() {
        let caps = DeviceCaps {
            rates: vec![discrete(44100.0), discrete(96000.0)],
            physical_formats: vec![int_format(0, 44100.0, 24)],
        };

        let d = negotiate(&file(96000.0, 24, 2), &caps);

        assert!(!d.play);
        assert_eq!(d.physical_format_index, -1);
    }

    #[test]
    fn device_sem_formato_algum_aborta() {
        let caps = DeviceCaps {
            rates: vec![discrete(44100.0)],
            physical_formats: vec![],
        };

        let d = negotiate(&file(44100.0, 24, 2), &caps);

        assert!(!d.play);
        assert_eq!(
            d.reason,
            "o device não publica nenhum formato físico em PCM"
        );
    }

    // --- faixa com perda (ADR 0004) ------------------------------------------

    #[test]
    fn com_perda_toca_em_float32_no_rate_do_arquivo() {
        let d = negotiate(&lossy(48000.0), &mac_air_like());

        assert!(d.play, "{}", d.reason);
        assert_eq!(d.sample_rate, 48000.0);
        assert_eq!(d.physical_format_index, 1);
    }

    #[test]
    fn com_perda_escolhe_float_mesmo_com_inteiro_no_rate() {
        let caps = DeviceCaps {
            rates: vec![discrete(48000.0)],
            physical_formats: vec![int_format(0, 48000.0, 24), float_format(1, 48000.0)],
        };

        let d = negotiate(&lossy(48000.0), &caps);

        assert!(d.play);
        assert_eq!(d.physical_format_index, 1);
    }

    // Arredondar o float do decodificador para inteiro seria perda acrescentada pelo app.
    #[test]
    fn com_perda_em_device_so_inteiro_e_recusada() {
        let d = negotiate(&lossy(44100.0), &built_in_like());

        assert!(!d.play);
        assert_eq!(d.physical_format_index, -1);
        assert_eq!(
            d.reason,
            "nenhum formato físico do device em 44100 Hz é float32; entregar em inteiro \
             arredondaria o que o decodificador produziu"
        );
    }

    #[test]
    fn com_perda_nao_aceita_float_de_outra_largura() {
        let mut float64 = float_format(0, 44100.0);
        float64.bits_per_channel = 64;
        let caps = DeviceCaps {
            rates: vec![discrete(44100.0)],
            physical_formats: vec![float64],
        };

        assert!(!negotiate(&lossy(44100.0), &caps).play);
    }

    // MP3 e AAC antigos em 22,05 kHz: a mesma recusa do FLAC de 192 kHz, até o resample existir.
    #[test]
    fn com_perda_em_rate_nao_suportado_e_recusada_por_resample() {
        let d = negotiate(&lossy(22050.0), &mac_air_like());

        assert!(!d.play);
        assert_eq!(
            d.reason,
            "arquivo em 22050 Hz; o device suporta: 44100, 48000, 88200, 96000. Reproduzir \
             exigiria resample."
        );
    }

    #[test]
    fn sem_perda_continua_tocando_no_device_so_float32() {
        let d = negotiate(&file(44100.0, 16, 2), &mac_air_like());

        assert!(d.play);
        assert_eq!(d.physical_format_index, 0);
    }

    // --- validação do formato de entrega ---------------------------------------------
    // Um descasamento entre o que o decodificador produz e o que o device espera não degrada
    // o som: vira ruído branco em volume total, capaz de danificar fone e audição.

    fn family(sample_type: SampleType, bits_per_channel: u32) -> FormatFamily {
        FormatFamily {
            sample_type,
            bits_per_channel,
            channels: 2,
        }
    }

    #[test]
    fn no_compartilhado_so_a_familia_do_formato_atual_entra_na_negociacao() {
        let mut caps = built_in_like();
        caps.physical_formats.push(float_format(4, 96000.0));

        let compartilhado = shared_caps(&caps, family(SampleType::Float, 32));
        let d = negotiate(&file(96000.0, 24, 2), &compartilhado);

        // Com todos os formatos o inteiro ganharia; no compartilhado o device fica em float32.
        assert_eq!(
            negotiate(&file(96000.0, 24, 2), &caps).physical_format_index,
            3
        );
        assert!(d.play, "{}", d.reason);
        assert_eq!(
            d.physical_format_index, 4,
            "o índice aponta para a lista do HAL"
        );
        assert_eq!(compartilhado.rates.len(), caps.rates.len());
    }

    #[test]
    fn no_compartilhado_a_faixa_que_a_familia_atual_nao_comporta_e_recusada() {
        let mut caps = built_in_like();
        caps.physical_formats = vec![int_format(0, 44100.0, 16), int_format(1, 96000.0, 24)];

        let d = negotiate_shared(
            &file(96000.0, 24, 2),
            Route::Direct,
            &caps,
            family(SampleType::Integer, 16),
        );

        assert!(!d.play);
        assert_eq!(d.physical_format_index, -1);
        assert_eq!(
            d.reason,
            "esta faixa não toca com o device em inteiro de 16 bits, 2 canais, e o modo compartilhado \
             não troca o formato físico; no modo exclusivo ela toca"
        );
    }

    /// Prometer o exclusivo a quem ele também recusa mandaria o ouvinte trocar de modo à toa.
    #[test]
    fn no_compartilhado_a_recusa_so_promete_o_exclusivo_se_ele_tocar() {
        // O de 32 bits tocaria com o device noutro formato, pelo mixer. O exclusivo o arredondaria.
        const FORMAT_IN_USE: &str = "esta faixa não toca com o device em inteiro de 16 bits, 2 canais, e o \
                                     modo compartilhado não troca o formato físico";
        let caps = caps_at_96k(vec![int_format(0, 96000.0, 16), int_format(1, 96000.0, 32)]);
        let shared = |file: &FileFormat, route| {
            negotiate_shared(file, route, &caps, family(SampleType::Integer, 16)).reason
        };

        for refused in [
            file(96000.0, 24, 6),
            file(192000.0, 24, 2),
            float_file(96000.0, 32),
            lossy(96000.0),
        ] {
            assert_eq!(
                shared(&refused, Route::Direct),
                negotiate(&refused, &caps).reason
            );
        }

        let of_32 = file(96000.0, 32, 2);
        assert_eq!(shared(&of_32, Route::Direct), FORMAT_IN_USE);
        // Com a afinação ligada, o exclusivo também o toca.
        assert_eq!(
            shared(&of_32, Route::ThroughFloat32),
            format!("{FORMAT_IN_USE}; no modo exclusivo ela toca")
        );
    }

    #[test]
    fn formatos_consistentes_sao_aceitos() {
        assert!(validate_interleaved_format(32, 8, 2).ok); // float32 estéreo
        assert!(validate_interleaved_format(16, 4, 2).ok); // int16 estéreo
        assert!(validate_interleaved_format(24, 6, 2).ok); // int24 packed
        assert!(validate_interleaved_format(24, 8, 2).ok); // int24 em container de 32 bits
        assert!(validate_interleaved_format(32, 4, 1).ok); // float32 mono
    }

    #[test]
    fn container_menor_que_a_amostra_e_recusado() {
        // 32 bits por canal não cabem em 2 bytes por canal.
        let r = validate_interleaved_format(32, 4, 2);

        assert!(!r.ok);
        assert!(!r.reason.is_empty());
    }

    #[test]
    fn bytes_por_frame_indivisivel_pelos_canais_e_recusado() {
        assert!(!validate_interleaved_format(16, 5, 2).ok);
    }

    #[test]
    fn profundidade_fora_do_byte_e_recusada() {
        assert!(!validate_interleaved_format(20, 8, 2).ok);
    }

    #[test]
    fn formato_degenerado_e_recusado() {
        assert!(!validate_interleaved_format(16, 4, 0).ok);
        assert!(!validate_interleaved_format(0, 4, 2).ok);
        assert!(!validate_interleaved_format(16, 0, 2).ok);
    }

    fn pcm(sample_type: SampleType, bits_per_channel: u32, channels: u32) -> PcmFormat {
        PcmFormat {
            sample_rate: 96000.0,
            family: FormatFamily {
                sample_type,
                bits_per_channel,
                channels,
            },
        }
    }

    /// Um device em 96 kHz com estes formatos.
    fn assumed(physical: PcmFormat, callback: PcmFormat) -> Assumed {
        Assumed {
            nominal_rate: 96000.0,
            physical: Some(physical),
            callback: Some(callback),
        }
    }

    #[test]
    fn o_device_que_guarda_a_faixa_com_folga_e_aceito() {
        let float32 = pcm(SampleType::Float, 32, 2);
        for (track, device) in [
            (
                file(96000.0, 24, 2),
                assumed(pcm(SampleType::Integer, 24, 2), float32),
            ),
            (
                file(96000.0, 16, 1),
                assumed(pcm(SampleType::Integer, 24, 2), float32),
            ),
            (
                file(96000.0, 24, 2),
                assumed(
                    pcm(SampleType::Integer, 32, 8),
                    pcm(SampleType::Integer, 32, 8),
                ),
            ),
            (lossy(96000.0), assumed(float32, float32)),
        ] {
            assert_eq!(
                check_assumed(&track, &device),
                Ok(()),
                "{track:?} {device:?}"
            );
        }
    }

    /// O HAL pode devolver o rate com ruído nas casas decimais. Aceitá-lo só é seguro porque o decodificador
    /// recebe o rate da faixa: com o do device, ele reamostraria tudo (`client_format_for`).
    #[test]
    fn a_conferencia_tolera_o_ruido_do_rate_e_so_ele() {
        let format = pcm(SampleType::Integer, 24, 2);
        let device = |rate: f64| Assumed {
            nominal_rate: rate,
            ..assumed(format, format)
        };

        assert_eq!(
            check_assumed(&file(96000.0, 24, 2), &device(96000.2)),
            Ok(())
        );
        assert!(check_assumed(&file(96000.0, 24, 2), &device(95999.0)).is_err());
    }

    /// Na faixa com perda, qualquer inteiro arredonda o que o decodificador produziu (ADR 0004).
    #[test]
    fn a_faixa_com_perda_so_aceita_float32_no_fisico_e_no_callback() {
        let float32 = pcm(SampleType::Float, 32, 2);
        let int32 = pcm(SampleType::Integer, 32, 2);
        for device in [assumed(int32, float32), assumed(float32, int32)] {
            let reason = check_assumed(&lossy(96000.0), &device).expect_err("o inteiro arredonda");

            assert!(
                reason.contains("ela pede 96000 Hz, float de 32 bits, 2 canais"),
                "{reason}"
            );
            assert!(
                reason.contains("ficou em 96000 Hz, inteiro de 32 bits, 2 canais"),
                "{reason}"
            );
        }
    }
}
