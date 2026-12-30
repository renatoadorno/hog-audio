//! Camada HAL: consulta do device, modo exclusivo, lock de rate e formato, volume, IOProc e
//! restauração do estado original.

use coreaudio_sys::*;

use crate::ffi::{
    get_property, get_property_array, get_string_property, has_property, is_property_settable,
    os_status_text, property_address, set_property, size_of_u32,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::device_watch::{WatchState, Watched};
use crate::playback::{Playback, io_proc};
use audio_domain::bit_perfect::Output;
use audio_domain::format::{
    Assumed, DeviceCaps, FileFormat, FormatFamily, PcmFormat, PhysicalFormatDesc, SampleRateRange,
    SampleType, check_assumed,
};
use audio_domain::recovery::{Baseline, LiveSignals, PhysicalFormat, SharedBaseline};

const SCOPE_GLOBAL: u32 = kAudioObjectPropertyScopeGlobal;
const SCOPE_OUTPUT: u32 = kAudioObjectPropertyScopeOutput;

/// O device de saída e tudo que ele aceita. `physical_formats` é paralelo a
/// `caps.physical_formats`: o núcleo escolhe um índice, aqui está o descritor correspondente.
///
/// `Clone` existe para `Engine::load` poder reutilizar o device já retido em vez de perguntar
/// ao sistema de novo — sob hog mode, a resposta do sistema é outro hardware (ver o
/// comentário lá).
#[derive(Clone, Debug)]
pub struct OutputDevice {
    pub id: AudioObjectID,
    pub stream_id: AudioObjectID,
    pub name: String,
    /// Estável entre reinícios do `coreaudiod`, ao contrário do id.
    pub uid: String,
    pub caps: DeviceCaps,
    pub physical_formats: Vec<AudioStreamBasicDescription>,
    pub nominal_rate: f64,
    pub volume: f32, // negativo quando o device não expõe volume
    /// Falso também quando o volume só se ajusta no próprio aparelho.
    pub volume_adjustable: bool,
    /// O formato físico em uso agora, sem o rate: é o único que o compartilhado negocia.
    pub current_family: Option<FormatFamily>,
}

fn same_rate(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.5
}

/// O device saiu do sistema: insistir numa escrita ou numa espera só gasta o teto inteiro.
fn device_gone(status: OSStatus) -> bool {
    status == kAudioHardwareBadObjectError.cast_signed()
        || status == kAudioHardwareBadDeviceError.cast_signed()
}

/// Só se restaura rate, formato e volume de um device vivo e ainda nosso. Escrever num device
/// que outro processo tomou mexeria no áudio dele; num device que sumiu, cada escrita só
/// espera o teto.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "são fatos lidos do device, separados para a regra ter teste sem hardware"
)]
fn give_back_decision(
    hogged: bool,
    alive: bool,
    owner: Option<pid_t>,
    me: pid_t,
) -> GiveBackDecision {
    if !hogged || !alive {
        return GiveBackDecision::Forget;
    }
    match owner {
        Some(owner) if owner == me => GiveBackDecision::Now,
        Some(_) => GiveBackDecision::Forget,
        None => GiveBackDecision::Later,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GiveBackDecision {
    Now,
    /// Não há o que devolver, ou não é mais nosso.
    Forget,
    /// O device não diz o dono. Escrever nele agora poderia mexer no de outro app, e esquecê-lo o deixaria preso.
    Later,
}

/// No compartilhado, a soltura final só devolve o rate original a um device vivo, sem dono do
/// hog e ainda no rate que o player pôs: quem trocou o rate depois, como uma DAW, fez de
/// propósito.
fn may_restore_shared_rate(
    alive: bool,
    owner: Option<pid_t>,
    live_rate: f64,
    imposed_rate: f64,
    original_rate: f64,
) -> bool {
    alive
        && owner == Some(-1)
        && same_rate(live_rate, imposed_rate)
        && !same_rate(original_rate, imposed_rate)
}

/// A soltura final do modo compartilhado: devolve o rate de antes do player, se ainda couber.
/// Formato e volume nunca são restaurados no compartilhado.
pub fn restore_shared_rate(
    device: AudioObjectID,
    original_rate: f64,
    imposed_rate: f64,
) -> Result<(), String> {
    let address = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
    let live_rate = get_property::<f64>(device, &address).unwrap_or(0.0);
    if !may_restore_shared_rate(
        crate::device_watch::is_alive(device),
        hog_owner(device),
        live_rate,
        imposed_rate,
        original_rate,
    ) {
        return Ok(());
    }
    if set_property(device, &address, &original_rate) != 0
        || !wait_for_rate(device, original_rate, None)
    {
        return Err("não consegui devolver o sample rate original ao device".to_string());
    }
    Ok(())
}

/// O erro de quando outro app já tem o device em modo exclusivo.
fn hog_busy_message(owner: pid_t, app: Option<&str>) -> String {
    format!(
        "o device está em uso exclusivo por {} (pid {owner})",
        app.unwrap_or("outro app")
    )
}

/// Confere que o hog é deste processo. `unowned` é a causa quando não é de ninguém.
fn confirm_hog(device: AudioObjectID, unowned: &str) -> Result<(), String> {
    match hog_owner(device) {
        Some(owner) if owner == std::process::id().cast_signed() => Ok(()),
        Some(owner) if owner > 0 => Err(hog_busy_message(owner, process_name(owner).as_deref())),
        Some(_) => Err(unowned.to_string()),
        None => Err("não consegui ler quem usa o device em modo exclusivo".to_string()),
    }
}

/// Quanto uma escrita de volume feita logo depois de reconfigurar o formato precisa esperar
/// antes de ser conferida. Ver `write_volume_confirmed`.
const VOLUME_SETTLE: Duration = Duration::from_millis(30);

/// O que falta dos `VOLUME_SETTLE` desde a escrita. Zero se o trabalho feito nesse meio-tempo
/// já cobriu a espera.
fn settle_remaining(written_at: Instant, now: Instant) -> Duration {
    VOLUME_SETTLE.saturating_sub(now.saturating_duration_since(written_at))
}

/// O resultado de uma conferência dentro de `wait_until`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    Ready,
    NotYet,
    /// O device sumiu: esperar mais só gastaria o prazo inteiro.
    Gone,
}

/// O relógio de uma espera. No teste ele é simulado, para o resultado não depender de quão ocupado o Mac está.
trait Clock {
    fn now(&self) -> Instant;
    fn sleep(&self, pause: Duration);
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, pause: Duration) {
        std::thread::sleep(pause);
    }
}

/// Confere `check` até ele ficar pronto ou `limit` passar. Entre uma conferência e outra
/// espera `interval` ou, com listener, a próxima notificação de `what`, o que vier primeiro.
fn wait_until(
    check: impl FnMut() -> Check,
    wake: Option<(&WatchState, Watched)>,
    interval: Duration,
    limit: Duration,
) -> bool {
    wait_until_by(&SystemClock, check, wake, interval, limit)
}

/// `wait_until` no relógio de `clock`. A espera pela notificação corre sempre no do sistema.
fn wait_until_by(
    clock: &impl Clock,
    mut check: impl FnMut() -> Check,
    wake: Option<(&WatchState, Watched)>,
    interval: Duration,
    limit: Duration,
) -> bool {
    let deadline = clock.now() + limit;
    loop {
        // A geração é lida antes da conferência: uma notificação que chegue entre as duas
        // acorda a espera seguinte na hora, em vez de se perder.
        let seen = wake.map(|(watch, what)| watch.generation(what));
        match check() {
            Check::Ready => return true,
            Check::Gone => return false,
            Check::NotYet => {}
        }
        let remaining = deadline.saturating_duration_since(clock.now());
        if remaining.is_zero() {
            return false;
        }
        let pause = interval.min(remaining);
        match (wake, seen) {
            (Some((watch, what)), Some(seen)) => {
                watch.wait_for_change(what, seen, pause);
            }
            _ => clock.sleep(pause),
        }
    }
}

/// O HAL aceita a troca de rate de forma assíncrona: o set retorna sucesso antes de o
/// hardware assumir. Configurar o formato físico antes disso escreveria sobre um estado que
/// ainda vai mudar, então esperamos o device confirmar. Com listener, a notificação do rate
/// acorda a espera; o intervalo de 10 ms fica como reserva.
fn wait_for_rate(device: AudioObjectID, target: f64, watch: Option<&WatchState>) -> bool {
    let address = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
    wait_until(
        || match get_property::<f64>(device, &address) {
            Ok(current) if same_rate(current, target) => Check::Ready,
            Err(status) if device_gone(status) => Check::Gone,
            _ => Check::NotYet,
        },
        watch.map(|watch| (watch, Watched::NominalRate)),
        Duration::from_millis(10),
        Duration::from_secs(2),
    )
}

/// Como o rate, o formato físico pode ser aplicado depois de o set voltar, ou nunca. `false` se ele não
/// assentou em `target` dentro do prazo.
fn wait_for_physical_format(
    stream: AudioObjectID,
    target: &PhysicalFormat,
    watch: Option<&WatchState>,
) -> bool {
    wait_for_stream_format(
        stream,
        kAudioStreamPropertyPhysicalFormat,
        watch.map(|watch| (watch, Watched::PhysicalFormat)),
        |current| physical_format(current).same_as(target),
    )
}

/// O callback pode chegar ao formato físico depois dele. Só o não misturável promete chegar; sem listener
/// para isso, a espera confere no intervalo.
fn wait_for_callback_format(stream: AudioObjectID, target: &AudioStreamBasicDescription) -> bool {
    let target = physical_format(&without_mixing_flag(target));
    wait_for_stream_format(stream, kAudioStreamPropertyVirtualFormat, None, |current| {
        physical_format(&without_mixing_flag(current)).same_as(&target)
    })
}

fn wait_for_stream_format(
    stream: AudioObjectID,
    selector: AudioObjectPropertySelector,
    wake: Option<(&WatchState, Watched)>,
    reached: impl Fn(&AudioStreamBasicDescription) -> bool,
) -> bool {
    let address = property_address(selector, SCOPE_GLOBAL);
    wait_until(
        || match get_property::<AudioStreamBasicDescription>(stream, &address) {
            Ok(current) if reached(&current) => Check::Ready,
            Err(status) if device_gone(status) => Check::Gone,
            _ => Check::NotYet,
        },
        wake,
        Duration::from_millis(10),
        Duration::from_millis(250),
    )
}

/// O mesmo formato, sem a marca que diz ao HAL para não misturar: ela não muda como as amostras estão
/// guardadas.
pub fn without_mixing_flag(format: &AudioStreamBasicDescription) -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mFormatFlags: format.mFormatFlags & !kAudioFormatFlagIsNonMixable,
        ..*format
    }
}

/// Uma escrita de volume da aquisição à espera da conferência.
#[derive(Debug)]
pub struct PendingVolume {
    target: f32,
    written_at: Instant,
}

impl PendingVolume {
    pub fn target(&self) -> f32 {
        self.target
    }
}

/// Entre as duas leituras da saída padrão que precisam bater. A volta dela depois de um hog
/// solto não depende desta folga: quem soltou espera a volta com `wait_for_default_output`.
const DEFAULT_OUTPUT_SETTLE: Duration = Duration::from_millis(150);

/// A saída padrão que muda sem parar por mais que isto não tem para onde seguir.
const DEFAULT_OUTPUT_LIMIT: Duration = Duration::from_secs(1);

/// Quanto a troca para o compartilhado espera o macOS devolver a saída padrão ao device solto.
/// Medido em 31/10/2026 no MacBook Air M1: ela já voltou quando a soltura do hog termina.
pub const DEFAULT_OUTPUT_RETURN_LIMIT: Duration = Duration::from_secs(1);

fn default_output_id() -> Result<AudioObjectID, OSStatus> {
    get_property(
        kAudioObjectSystemObject,
        &property_address(kAudioHardwarePropertyDefaultOutputDevice, SCOPE_GLOBAL),
    )
}

/// A saída padrão depois de assentar: a mesma em duas leituras seguidas, com
/// `DEFAULT_OUTPUT_SETTLE` entre elas. Uma notificação no meio adianta a leitura seguinte.
/// `None` se ela não assentou dentro do prazo.
pub fn settled_default_output(watch: Option<&WatchState>) -> Option<AudioObjectID> {
    settle(&SystemClock, || default_output_id().ok(), watch)
}

/// A regra de `settled_default_output`, com o relógio e a leitura de quem chama.
fn settle(
    clock: &impl Clock,
    mut read: impl FnMut() -> Option<AudioObjectID>,
    watch: Option<&WatchState>,
) -> Option<AudioObjectID> {
    let mut last = None;
    let mut settled = None;
    wait_until_by(
        clock,
        || {
            let now = read().filter(|&id| id != kAudioObjectUnknown);
            if now.is_some() && now == last {
                settled = now;
                return Check::Ready;
            }
            last = now;
            Check::NotYet
        },
        watch.map(|watch| (watch, Watched::DefaultOutput)),
        DEFAULT_OUTPUT_SETTLE,
        DEFAULT_OUTPUT_LIMIT,
    );
    settled
}

/// Depois de um hog solto, o macOS devolve a saída padrão ao device. Espera até ela voltar a
/// `device`, até `limit`; `false` se não voltou.
pub fn wait_for_default_output(
    device: AudioObjectID,
    watch: Option<&WatchState>,
    limit: Duration,
) -> bool {
    wait_until(
        || match default_output_id() {
            Ok(id) if id == device => Check::Ready,
            _ => Check::NotYet,
        },
        watch.map(|watch| (watch, Watched::DefaultOutput)),
        Duration::from_millis(10),
        limit,
    )
}

/// Descreve o device de saída padrão.
pub fn query_default_output_device() -> Result<OutputDevice, String> {
    let id = default_output_id().map_err(|s| {
        format!(
            "não encontrei o device de saída padrão: {}",
            os_status_text(s)
        )
    })?;

    if id == kAudioObjectUnknown {
        return Err("não encontrei o device de saída padrão".to_string());
    }
    query_output_device(id)
}

/// Descreve um device de saída: o que ele aceita e como está agora.
pub fn query_output_device(id: AudioObjectID) -> Result<OutputDevice, String> {
    let name = get_string_property(
        id,
        &property_address(kAudioObjectPropertyName, SCOPE_GLOBAL),
    )
    .unwrap_or_default();
    let uid = get_string_property(
        id,
        &property_address(kAudioDevicePropertyDeviceUID, SCOPE_GLOBAL),
    )
    .unwrap_or_default();

    let stream_id = first_output_stream(id)?;
    let rates = available_rates(id)?;
    let (described, physical_formats) = linear_formats(stream_id)?;

    let nominal_rate = get_property::<f64>(
        id,
        &property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL),
    )
    .unwrap_or(0.0);
    let volume = get_property::<f32>(
        id,
        &property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT),
    )
    .unwrap_or(-1.0);
    let current_family = get_property::<AudioStreamBasicDescription>(
        stream_id,
        &property_address(kAudioStreamPropertyPhysicalFormat, SCOPE_GLOBAL),
    )
    .ok()
    .filter(|format| format.mFormatID == kAudioFormatLinearPCM)
    .map(|format| format_family(&format));

    Ok(OutputDevice {
        id,
        stream_id,
        name,
        uid,
        caps: DeviceCaps {
            rates,
            physical_formats: described,
        },
        physical_formats,
        nominal_rate,
        volume,
        volume_adjustable: has_adjustable_volume(id),
        current_family,
    })
}

fn first_output_stream(device: AudioObjectID) -> Result<AudioObjectID, String> {
    let address = property_address(kAudioDevicePropertyStreams, SCOPE_OUTPUT);
    let streams: Vec<AudioStreamID> = get_property_array(device, &address)
        .map_err(|s| format!("o device não expõe stream de saída: {}", os_status_text(s)))?;
    let Some(&stream) = streams.first() else {
        return Err("o device não expõe stream de saída".to_string());
    };
    Ok(stream)
}

fn available_rates(device: AudioObjectID) -> Result<Vec<SampleRateRange>, String> {
    let selector = kAudioDevicePropertyAvailableNominalSampleRates;
    let ranges: Vec<AudioValueRange> =
        get_property_array(device, &property_address(selector, SCOPE_GLOBAL))
            .map_err(|s| format!("não consegui listar os sample rates: {}", os_status_text(s)))?;
    let mut rates = Vec::new();
    for range in ranges {
        rates.push(SampleRateRange {
            minimum: range.mMinimum,
            maximum: range.mMaximum,
        });
    }
    Ok(rates)
}

/// Os formatos físicos em PCM linear, na mesma ordem nas duas listas: a descrição que o núcleo negocia e o
/// original, que volta ao device.
fn linear_formats(
    stream: AudioObjectID,
) -> Result<(Vec<PhysicalFormatDesc>, Vec<AudioStreamBasicDescription>), String> {
    let address = property_address(kAudioStreamPropertyAvailablePhysicalFormats, SCOPE_GLOBAL);
    let formats: Vec<AudioStreamRangedDescription> =
        get_property_array(stream, &address).map_err(|s| {
            format!(
                "não consegui listar os formatos físicos: {}",
                os_status_text(s)
            )
        })?;

    let mut described = Vec::new();
    let mut originals = Vec::new();
    for ranged in &formats {
        let format = ranged.mFormat;
        if format.mFormatID != kAudioFormatLinearPCM {
            continue; // ignora passthrough tipo AC-3
        }
        let FormatFamily {
            sample_type,
            bits_per_channel,
            channels,
        } = format_family(&format);
        described.push(PhysicalFormatDesc {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_possible_wrap,
                reason = "um device publica dezenas de formatos"
            )]
            index: originals.len() as i32,
            sample_rate: if format.mSampleRate > 0.0 {
                format.mSampleRate
            } else {
                ranged.mSampleRateRange.mMinimum
            },
            sample_type,
            bits_per_channel,
            channels,
            mixable: format.mFormatFlags & kAudioFormatFlagIsNonMixable == 0,
            // Formatos de faixa contínua trazem mSampleRate zerado e a faixa aqui. Colapsá-la
            // no mínimo faria o device recusar toda taxa válida que não fosse o extremo.
            sample_rate_minimum: ranged.mSampleRateRange.mMinimum,
            sample_rate_maximum: ranged.mSampleRateRange.mMaximum,
        });
        originals.push(format);
    }
    Ok((described, originals))
}

fn format_family(format: &AudioStreamBasicDescription) -> FormatFamily {
    FormatFamily {
        sample_type: if format.mFormatFlags & kAudioFormatFlagIsFloat != 0 {
            SampleType::Float
        } else {
            SampleType::Integer
        },
        bits_per_channel: format.mBitsPerChannel,
        channels: format.mChannelsPerFrame,
    }
}

/// `None` se o formato não é PCM linear.
fn pcm_format(format: &AudioStreamBasicDescription) -> Option<PcmFormat> {
    (format.mFormatID == kAudioFormatLinearPCM).then(|| PcmFormat {
        sample_rate: format.mSampleRate,
        family: format_family(format),
    })
}

/// A cópia de leitura que a regra da perda compara. O original fica aqui, e é ele que volta ao device.
fn physical_format(format: &AudioStreamBasicDescription) -> PhysicalFormat {
    PhysicalFormat {
        sample_rate: format.mSampleRate,
        format_id: format.mFormatID,
        flags: format.mFormatFlags,
        bits_per_channel: format.mBitsPerChannel,
        channels: format.mChannelsPerFrame,
        bytes_per_frame: format.mBytesPerFrame,
    }
}

/// Quem tem o hog do device agora: −1 é ninguém; `None`, leitura que falhou.
pub fn hog_owner(device: AudioObjectID) -> Option<pid_t> {
    get_property::<pid_t>(
        device,
        &property_address(kAudioDevicePropertyHogMode, SCOPE_GLOBAL),
    )
    .ok()
}

/// O nome curto do processo, pela libproc. `None` se o processo já não existe.
pub fn process_name(pid: pid_t) -> Option<String> {
    unsafe extern "C" {
        // libproc, parte da libSystem: devolve o tamanho escrito, 0 se o processo não existe.
        fn proc_name(pid: i32, buffer: *mut std::ffi::c_void, buffersize: u32) -> i32;
    }
    let mut buffer = [0u8; 256];
    #[expect(clippy::cast_possible_truncation, reason = "o buffer tem 256 bytes")]
    // SAFETY: o buffer é nosso e o tamanho passado é o dele.
    let written = unsafe { proc_name(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let written = usize::try_from(written).ok().filter(|&n| n > 0)?;
    let name = buffer.get(..written)?;
    Some(String::from_utf8_lossy(name).into_owned())
}

/// Volume e mudo do device agora. `None` onde ele não tem o controle ou a leitura falhou.
pub fn live_volume(device: AudioObjectID) -> (Option<f32>, Option<bool>) {
    let scalar = get_property::<f32>(
        device,
        &property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT),
    )
    .ok();
    let muted = get_property::<u32>(
        device,
        &property_address(kAudioDevicePropertyMute, SCOPE_OUTPUT),
    )
    .ok()
    .map(|muted| muted != 0);
    (scalar, muted)
}

/// Que saída é esta, para o veredito.
pub fn output_kind(device: AudioObjectID) -> Output {
    let read = |selector, scope| {
        get_property::<u32>(device, &property_address(selector, scope)).unwrap_or(0)
    };
    output_from(
        read(kAudioDevicePropertyTransportType, SCOPE_GLOBAL),
        read(kAudioDevicePropertyDataSource, SCOPE_OUTPUT),
    )
}

/// `source` só diz algo na saída embutida. O que não está aqui fica sem veredito, e não com o do DAC: um
/// device virtual ou agregado pode converter o som, e o player não tem como saber.
#[expect(
    non_upper_case_globals,
    reason = "os nomes são os do cabeçalho da Apple"
)]
fn output_from(transport: u32, source: u32) -> Output {
    // O cabeçalho do Core Audio não dá nome a estas duas.
    const HEADPHONES: u32 = u32::from_be_bytes(*b"hdpn");
    const SPEAKERS: u32 = u32::from_be_bytes(*b"ispk");
    match transport {
        kAudioDeviceTransportTypeBuiltIn => match source {
            HEADPHONES => Output::Headphones,
            SPEAKERS => Output::Speakers,
            _ => Output::Unrecognized,
        },
        kAudioDeviceTransportTypeUSB
        | kAudioDeviceTransportTypeHDMI
        | kAudioDeviceTransportTypeDisplayPort
        | kAudioDeviceTransportTypeThunderbolt
        | kAudioDeviceTransportTypeFireWire => Output::External,
        kAudioDeviceTransportTypeBluetooth | kAudioDeviceTransportTypeBluetoothLE => {
            Output::Bluetooth
        }
        kAudioDeviceTransportTypeAirPlay => Output::AirPlay,
        _ => Output::Unrecognized,
    }
}

/// O device tem um volume, o que o player lê e ajusta.
pub fn has_volume_control(device: AudioObjectID) -> bool {
    let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
    has_property(device, &address)
}

/// O player consegue escrever o volume do device. Há DAC em que ele só se ajusta no próprio aparelho.
pub fn has_adjustable_volume(device: AudioObjectID) -> bool {
    let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
    has_property(device, &address) && is_property_settable(device, &address)
}

pub fn has_mute_control(device: AudioObjectID) -> bool {
    let address = property_address(kAudioDevicePropertyMute, SCOPE_OUTPUT);
    has_property(device, &address)
}

/// O device tem volume, mudo ou balanço: alguém pode mudar a força do som sem passar pelo player.
pub fn has_level_control(device: AudioObjectID) -> bool {
    let balance = property_address(kAudioDevicePropertyStereoPan, SCOPE_OUTPUT);
    has_volume_control(device) || has_mute_control(device) || has_property(device, &balance)
}

/// Cada canal tem o próprio volume ou o próprio mudo, que podem ser os únicos do device. O player não os lê
/// nem acompanha.
pub fn has_level_per_channel(device: AudioObjectID, channels: u32) -> bool {
    for channel in 1..=channels {
        for selector in [kAudioDevicePropertyVolumeScalar, kAudioDevicePropertyMute] {
            let address = AudioObjectPropertyAddress {
                mElement: channel,
                ..property_address(selector, SCOPE_OUTPUT)
            };
            if has_property(device, &address) {
                return true;
            }
        }
    }
    false
}

/// O volume do device em decibéis. `None` se ele não os publica ou se a leitura falhou.
pub fn live_decibels(device: AudioObjectID) -> Option<f32> {
    let address = property_address(kAudioDevicePropertyVolumeDecibels, SCOPE_OUTPUT);
    get_property(device, &address).ok()
}

/// O balanço do device, de 0 a 1 e com o centro em 0,5. `None` se ele não tem, e NaN se a leitura falhou.
pub fn live_balance(device: AudioObjectID) -> Option<f32> {
    let address = property_address(kAudioDevicePropertyStereoPan, SCOPE_OUTPUT);
    has_property(device, &address).then(|| get_property(device, &address).unwrap_or(f32::NAN))
}

/// O que o HAL diz agora sobre o device e o stream: vivo, dono do hog, rate e formato físico.
pub fn live_signals(device: AudioObjectID, stream: AudioObjectID) -> LiveSignals {
    let alive = get_property::<u32>(
        device,
        &property_address(kAudioDevicePropertyDeviceIsAlive, SCOPE_GLOBAL),
    )
    .ok()
    .map(|alive| alive != 0);
    let nominal_rate = get_property::<f64>(
        device,
        &property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL),
    )
    .ok();
    LiveSignals {
        alive,
        hog_owner: hog_owner(device),
        nominal_rate,
        physical: live_physical(stream),
    }
}

fn live_physical(stream: AudioObjectID) -> Option<PhysicalFormat> {
    get_property::<AudioStreamBasicDescription>(
        stream,
        &property_address(kAudioStreamPropertyPhysicalFormat, SCOPE_GLOBAL),
    )
    .ok()
    .map(|format| physical_format(&format))
}

/// Um device que ficou no rate ou no formato que o player pôs, porque a volta falhou.
#[derive(Debug)]
pub struct Unrestored {
    stream_id: AudioObjectID,
    /// O formato físico em que ele ficou, que inclui o rate.
    left_in: PhysicalFormat,
    error: String,
}

impl Unrestored {
    /// O erro da volta, enquanto o device continuar como ficou. `None` se alguém já o ajustou ou se ele
    /// sumiu.
    pub fn pending_error(&self) -> Option<&str> {
        let unchanged =
            live_physical(self.stream_id).is_some_and(|format| format.same_as(&self.left_in));
        unchanged.then_some(self.error.as_str())
    }
}

/// Toma o device para uso exclusivo e trava rate e formato físico. O `Drop` devolve tudo ao
/// estado anterior — inclusive quando a aquisição falha no meio do caminho.
#[expect(
    clippy::struct_excessive_bools,
    reason = "cada um é um fato independente sobre a posse do device"
)]
#[derive(Debug)]
pub struct HoggedDevice {
    device_id: AudioObjectID,
    stream_id: AudioObjectID,
    proc_id: AudioDeviceIOProcID,
    /// O que o callback lê, por ponteiro cru e sem contar referência. Fica aqui enquanto houver `proc_id`: parar
    /// não basta, porque `resume` religa o mesmo callback.
    playback: Option<Arc<Playback>>,
    running: bool,
    hogged: bool,
    /// `AudioDeviceStop` e `AudioDeviceDestroyIOProcID` que falharam. Com os dois falhando, o
    /// callback pode continuar vivo, e `playback` não pode ser liberado.
    stop_failed: bool,
    destroy_failed: bool,

    stream_format: AudioStreamBasicDescription,
    virtual_format_locked: bool,

    restore_error: Option<String>,
    original_volume: f32, // negativo enquanto nada foi alterado
    original_rate: f64,
    original_physical: AudioStreamBasicDescription,
    original_virtual: AudioStreamBasicDescription,
    saved_formats: bool,
    /// O device como ficou no fim da partida, lido do HAL: é contra isto que a perda é julgada.
    baseline: Option<Baseline>,
    /// Segura o device no compartilhado, desde o começo de `acquire_shared`. Com isto, `restore`
    /// nunca escreve no device, mesmo se a aquisição parou no meio.
    shared: bool,
    /// O mesmo, no modo compartilhado (`acquire_shared`), em que não há hog nem pid.
    shared_baseline: Option<SharedBaseline>,
    /// No compartilhado, o rate que o device tinha antes desta aquisição, assim que lido.
    shared_rate_before: Option<f64>,
    /// Os listeners do device, para as esperas acordarem na notificação.
    watch: Option<Arc<WatchState>>,
}

impl Default for HoggedDevice {
    fn default() -> Self {
        Self::new()
    }
}

impl HoggedDevice {
    pub fn new() -> Self {
        Self {
            device_id: kAudioObjectUnknown,
            stream_id: kAudioObjectUnknown,
            proc_id: None,
            playback: None,
            running: false,
            hogged: false,
            stop_failed: false,
            destroy_failed: false,
            stream_format: AudioStreamBasicDescription::default(),
            virtual_format_locked: false,
            restore_error: None,
            original_volume: -1.0,
            original_rate: 0.0,
            original_physical: AudioStreamBasicDescription::default(),
            original_virtual: AudioStreamBasicDescription::default(),
            saved_formats: false,
            baseline: None,
            shared: false,
            shared_baseline: None,
            shared_rate_before: None,
            watch: None,
        }
    }

    pub fn with_watch(watch: Option<Arc<WatchState>>) -> Self {
        let mut hogged = Self::new();
        hogged.watch = watch;
        hogged
    }

    /// Um device "retido" que nunca passou por `acquire`: soltá-lo não chama o HAL. Serve aos
    /// testes do engine que simulam a perda sem hardware.
    #[cfg(any(test, feature = "testing"))]
    pub fn with_baseline_for_test(baseline: Baseline) -> Self {
        let mut hogged = Self::new();
        hogged.baseline = Some(baseline);
        hogged
    }

    /// Como `with_baseline_for_test`, para o modo compartilhado.
    #[cfg(any(test, feature = "testing"))]
    pub fn with_shared_baseline_for_test(baseline: SharedBaseline) -> Self {
        let mut held = Self::new();
        held.shared = true;
        held.shared_baseline = Some(baseline);
        held
    }

    pub fn device_id(&self) -> AudioObjectID {
        self.device_id
    }

    pub fn shared_baseline(&self) -> Option<SharedBaseline> {
        self.shared_baseline
    }

    /// Segura o device no compartilhado, sem o hog.
    pub fn is_shared(&self) -> bool {
        self.shared
    }

    pub fn shared_rate_before(&self) -> Option<f64> {
        self.shared_rate_before
    }

    pub fn stream_id(&self) -> AudioObjectID {
        self.stream_id
    }

    pub fn baseline(&self) -> Option<Baseline> {
        self.baseline
    }

    #[expect(
        clippy::too_many_lines,
        reason = "a ordem hog, rate e formato se lê de cima a baixo"
    )]
    pub fn acquire(
        &mut self,
        device: &OutputDevice,
        rate: f64,
        physical: &AudioStreamBasicDescription,
    ) -> Result<(), String> {
        // Uma segunda aquisição gravaria o estado já modificado por cima do original, e a
        // restauração passaria a devolver o device ao estado errado.
        if self.saved_formats || self.hogged {
            return Err("este device já foi tomado por esta instância".to_string());
        }

        self.device_id = device.id;
        self.stream_id = device.stream_id;

        // Antes de qualquer escrita: com o hog de outro app, escrever mexeria no áudio dele, e
        // nada aqui pode ficar marcado para restaurar. O nosso próprio pid também é erro —
        // reescrever o hog com o mesmo pid o desliga.
        let hog_address = property_address(kAudioDevicePropertyHogMode, SCOPE_GLOBAL);
        let me = std::process::id().cast_signed();
        match hog_owner(self.device_id) {
            Some(owner) if owner == me => {
                return Err("este processo já tem o device em modo exclusivo".to_string());
            }
            Some(owner) if owner > 0 => {
                return Err(hog_busy_message(owner, process_name(owner).as_deref()));
            }
            Some(_) => {}
            // O dono pode ser este processo, de uma volta que ficou para depois: escrever o soltaria.
            None => {
                return Err("não consegui ler quem usa o device em modo exclusivo".to_string());
            }
        }

        // `device.nominal_rate` pode ter sido lido com o hardware ainda retido por uma sessão
        // anterior: `Engine::load` consulta o device antes de soltá-lo, de propósito, para
        // poder negociar sem apagar a faixa em reprodução se a negociação falhar. Um valor
        // cacheado dessa consulta não é o rate original do hardware — é o rate que a própria
        // sessão anterior impôs. Confiar nele aqui gravaria o restaurar errado e, se coincidir
        // com o rate da faixa nova, também pularia a troca de rate (`same_rate` abaixo) com o
        // hardware já devolvido a outra taxa por baixo. A fonte da verdade tem que ser o
        // hardware agora, com o device já livre — `stop_and_release` sempre roda antes de
        // qualquer `acquire` —, tanto para o que restaurar quanto para decidir a troca.
        let rate_address = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
        let live_rate = get_property::<f64>(self.device_id, &rate_address).map_err(|_| {
            "não consegui ler o sample rate atual do device para poder restaurá-lo depois"
                .to_string()
        })?;
        self.original_rate = live_rate;

        let physical_address = property_address(kAudioStreamPropertyPhysicalFormat, SCOPE_GLOBAL);
        let virtual_address = property_address(kAudioStreamPropertyVirtualFormat, SCOPE_GLOBAL);

        let (Ok(original_physical), Ok(original_virtual)) = (
            get_property::<AudioStreamBasicDescription>(self.stream_id, &physical_address),
            get_property::<AudioStreamBasicDescription>(self.stream_id, &virtual_address),
        ) else {
            return Err(
                "não consegui ler o formato atual do device para poder restaurá-lo depois"
                    .to_string(),
            );
        };
        self.original_physical = original_physical;
        self.original_virtual = original_virtual;

        // O hog vem antes de mexer no formato: só o dono exclusivo troca o formato físico de
        // maneira confiável, e é ele que impede o mixer de somar outros clientes ao stream.
        let status = set_property(self.device_id, &hog_address, &me);
        if status != 0 {
            return Err(format!(
                "não consegui tomar o device em modo exclusivo: {}",
                os_status_text(status)
            ));
        }

        // O set pode devolver sucesso sem que o device seja nosso. Marcado antes de conferir, porque o dono
        // que não se lê pode ser este processo; `restore` confere de novo, e só escreve no que é nosso.
        self.hogged = true;
        self.saved_formats = true;
        confirm_hog(self.device_id, "o device não confirmou o modo exclusivo")?;

        if !same_rate(live_rate, rate) {
            let status = set_property(self.device_id, &rate_address, &rate);
            if status != 0 {
                return Err(format!(
                    "o device recusou o sample rate: {}",
                    os_status_text(status)
                ));
            }
            if !wait_for_rate(self.device_id, rate, self.watch.as_deref()) {
                return Err(
                    "o device não assumiu o sample rate pedido dentro do tempo esperado"
                        .to_string(),
                );
            }
        }

        // Formatos de faixa contínua chegam com a taxa zerada; é aqui que ela vira concreta.
        let mut target = *physical;
        target.mSampleRate = rate;

        let status = set_property(self.stream_id, &physical_address, &target);
        if status != 0 {
            return Err(format!(
                "o device recusou o formato físico: {}",
                os_status_text(status)
            ));
        }
        // O virtual e o formato de entrega só são lidos depois de o físico assentar; lidos antes, o
        // decodificador prepararia o som para o formato velho. Sem falhar no teto: um device que
        // ajustou o pedido nunca assenta nele, e quem julga o que ele assumiu é `confirm_assumed`.
        let requested = physical_format(&target);
        wait_for_physical_format(self.stream_id, &requested, self.watch.as_deref());

        // O ideal é o IOProc ver exatamente o formato físico. Muitos devices recusam e mantêm
        // float32 no formato virtual — o que ainda preserva os bits, porque a conversão de
        // inteiro de até 24 bits para float32 e de volta é exata.
        self.virtual_format_locked = set_property(self.stream_id, &virtual_address, &target) == 0;
        // No misturável o callback fica em float32, e a espera iria sempre até o prazo. Sem falhar no teto,
        // pelo mesmo motivo do físico.
        if target.mFormatFlags & kAudioFormatFlagIsNonMixable != 0 {
            wait_for_callback_format(self.stream_id, &target);
        }

        self.stream_format = get_property(self.stream_id, &virtual_address).map_err(|_| {
            "não consegui ler o formato que o device vai entregar ao callback".to_string()
        })?;

        self.record_baseline()?;
        Ok(())
    }

    /// Guarda como linha de base o rate e o formato físico em que o device ficou, e os devolve: é o que ele
    /// assumiu, não o que pedimos, e é contra isso que uma mudança por fora é julgada depois.
    fn record_baseline(&mut self) -> Result<(f64, AudioStreamBasicDescription), String> {
        let rate = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
        let physical = property_address(kAudioStreamPropertyPhysicalFormat, SCOPE_GLOBAL);
        let (Ok(nominal_rate), Ok(physical)) = (
            get_property::<f64>(self.device_id, &rate),
            get_property::<AudioStreamBasicDescription>(self.stream_id, &physical),
        ) else {
            return Err(
                "não consegui ler o estado final do device depois de configurá-lo".to_string(),
            );
        };
        self.baseline = Some(Baseline {
            pid: std::process::id().cast_signed(),
            nominal_rate,
            physical: physical_format(&physical),
        });
        Ok((nominal_rate, physical))
    }

    /// A última conferência do modo exclusivo, com o volume já no lugar e antes de `start`: o device ainda é
    /// do player, recebe a faixa sem perda, e o callback pede o formato em que o som foi preparado. O `noErr`
    /// das escritas não garante nada disso, e um device lento pode mudar depois da aquisição.
    pub fn confirm_assumed(&mut self, file: &FileFormat) -> Result<(), String> {
        confirm_hog(
            self.device_id,
            "o device saiu do modo exclusivo durante a partida; tente de novo",
        )?;
        let (nominal_rate, physical) = self.record_baseline()?;
        let callback = property_address(kAudioStreamPropertyVirtualFormat, SCOPE_GLOBAL);
        let callback = get_property::<AudioStreamBasicDescription>(self.stream_id, &callback)
            .map_err(|_| "não consegui reler o formato do callback antes de tocar".to_string())?;
        let assumed = Assumed {
            nominal_rate,
            physical: pcm_format(&physical),
            callback: pcm_format(&callback),
        };
        check_assumed(file, &assumed)?;
        let delivered = physical_format(&self.stream_format);
        if !physical_format(&callback).same_as(&delivered) {
            return Err(
                "o device mudou o formato do callback durante a partida, e o som já preparado \
                 sairia como ruído; tente de novo"
                    .to_string(),
            );
        }
        Ok(())
    }

    /// Segura o device no modo compartilhado (ADR 0005): troca só o rate, sem tomar o
    /// hog e sem gravar formato nenhum. `physical` é o formato que a negociação escolheu, e o
    /// device tem de estar nele. Sem o hog, `restore` não escreve nada: a soltura deste device
    /// só para e destrói o IOProc.
    #[expect(
        clippy::too_many_lines,
        reason = "a ordem das conferências antes de alimentar o device se lê de cima a baixo"
    )]
    pub fn acquire_shared(
        &mut self,
        device: &OutputDevice,
        rate: f64,
        physical: &AudioStreamBasicDescription,
    ) -> Result<(), String> {
        if self.device_id != kAudioObjectUnknown {
            return Err("este device já foi tomado por esta instância".to_string());
        }
        self.device_id = device.id;
        self.stream_id = device.stream_id;
        self.shared = true;

        // Antes de qualquer escrita: nenhuma cai num device que outro processo segura.
        let me = std::process::id().cast_signed();
        match hog_owner(self.device_id) {
            Some(owner) if owner == me => {
                return Err("este processo já tem o device em modo exclusivo".to_string());
            }
            Some(owner) if owner > 0 => {
                return Err(hog_busy_message(owner, process_name(owner).as_deref()));
            }
            Some(_) => {}
            None => {
                return Err("não consegui ler quem usa o device em modo exclusivo".to_string());
            }
        }

        let rate_address = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
        let live_rate = get_property::<f64>(self.device_id, &rate_address).map_err(|_| {
            "não consegui ler o sample rate atual do device para poder restaurá-lo depois"
                .to_string()
        })?;
        self.shared_rate_before = Some(live_rate);

        if !same_rate(live_rate, rate) {
            let status = set_property(self.device_id, &rate_address, &rate);
            if status != 0 {
                return Err(format!(
                    "o device recusou o sample rate: {}",
                    os_status_text(status)
                ));
            }
            if !wait_for_rate(self.device_id, rate, self.watch.as_deref()) {
                return Err(
                    "o device não assumiu o sample rate pedido dentro do tempo esperado"
                        .to_string(),
                );
            }
        }

        // O formato físico acompanha o rate de forma assíncrona: lido antes de assentar, um
        // device certo pareceria errado. A conferência é a do que preserva os bits, a família no
        // rate da faixa; o que o callback recebe é o formato virtual, lido logo abaixo.
        let expected = format_family(physical);
        let physical_address = property_address(kAudioStreamPropertyPhysicalFormat, SCOPE_GLOBAL);
        let settled = wait_until(
            || match get_property::<AudioStreamBasicDescription>(self.stream_id, &physical_address)
            {
                Ok(current)
                    if current.mFormatID == kAudioFormatLinearPCM
                        && format_family(&current) == expected
                        && same_rate(current.mSampleRate, rate) =>
                {
                    Check::Ready
                }
                Err(status) if device_gone(status) => Check::Gone,
                _ => Check::NotYet,
            },
            self.watch
                .as_deref()
                .map(|watch| (watch, Watched::PhysicalFormat)),
            Duration::from_millis(10),
            Duration::from_millis(250),
        );
        if !settled {
            return Err(
                "o formato físico do device não é o que a negociação escolheu; não vou \
                 alimentá-lo"
                    .to_string(),
            );
        }

        let virtual_address = property_address(kAudioStreamPropertyVirtualFormat, SCOPE_GLOBAL);
        self.stream_format = get_property(self.stream_id, &virtual_address).map_err(|_| {
            "não consegui ler o formato que o device vai entregar ao callback".to_string()
        })?;

        let (Ok(nominal_rate), Ok(physical)) = (
            get_property::<f64>(self.device_id, &rate_address),
            get_property::<AudioStreamBasicDescription>(self.stream_id, &physical_address),
        ) else {
            return Err(
                "não consegui ler o estado final do device depois de configurá-lo".to_string(),
            );
        };
        self.shared_baseline = Some(SharedBaseline {
            nominal_rate,
            physical: physical_format(&physical),
        });
        Ok(())
    }

    pub fn stream_format(&self) -> AudioStreamBasicDescription {
        self.stream_format
    }

    /// Dos frames que o callback entrega, quantos o device ainda não tocou, no pior caso: o buffer que
    /// ele pede adiantado, a margem de segurança, e as latências dele e do stream, que se somam
    /// (`AudioHardwareBase.h`).
    pub fn frames_in_flight(&self) -> u64 {
        /// O mínimo que se supõe quando uma das leituras falha. O fone do Mac guarda 15 ms, e as
        /// caixas, 28 (medido em 29/12/2026).
        const UNKNOWN_SECONDS: f64 = 0.2;
        /// Acima disto o valor é absurdo: o device que guardasse horas nunca deixaria a faixa acabar.
        /// A folga é para uma saída sem fio, que pode guardar segundos (nenhuma foi medida). No fim da
        /// faixa quem conta é o callback, e a espera não trava nada; a pausa tem o prazo dela, em
        /// `drain_limit`.
        const MOST_SECONDS: f64 = 5.0;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "são poucos segundos de frames; um rate negativo vira zero"
        )]
        let frames_in = |seconds: f64| (self.stream_format.mSampleRate * seconds) as u64;

        let mut supposed = 0;
        let mut read = |object, address: &AudioObjectPropertyAddress| {
            if let Ok(frames) = get_property::<u32>(object, address) {
                return u64::from(frames);
            }
            supposed = frames_in(UNKNOWN_SECONDS);
            0
        };

        let (device, stream) = (self.device_id, self.stream_id);
        let block = property_address(kAudioDevicePropertyBufferFrameSize, SCOPE_GLOBAL);
        let mut block = read(device, &block);
        // No device de bloco variável, o tamanho acima é o do menor bloco, e este, o do maior
        // (`AudioHardware.h`). Os outros não o publicam, e isso não é falha de leitura.
        let largest = kAudioDevicePropertyUsesVariableBufferFrameSizes;
        let largest = property_address(largest, SCOPE_GLOBAL);
        if has_property(device, &largest) {
            block = block.max(read(device, &largest));
        }
        let safety = property_address(kAudioDevicePropertySafetyOffset, SCOPE_OUTPUT);
        let device_latency = property_address(kAudioDevicePropertyLatency, SCOPE_OUTPUT);
        let stream_latency = property_address(kAudioStreamPropertyLatency, SCOPE_GLOBAL);
        let known = block
            + read(device, &safety)
            + read(device, &device_latency)
            + read(stream, &stream_latency);
        known.max(supposed).min(frames_in(MOST_SECONDS))
    }

    pub fn virtual_format_locked(&self) -> bool {
        self.virtual_format_locked
    }

    /// Converte pela curva de volume do device. Só existe neste sentido: a conversão
    /// inversa publicada pelo HAL não corresponde ao que o device de fato aplica.
    pub fn decibels_to_scalar(&self, decibels: f64) -> Option<f32> {
        let address = property_address(kAudioDevicePropertyVolumeDecibelsToScalar, SCOPE_OUTPUT);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "o HAL recebe e devolve volume em `f32`"
        )]
        let mut value = decibels as f32;
        let mut size = size_of_u32::<f32>();
        // SAFETY: `address`, `size` e `value` vivem até a chamada voltar, e `size` é o tamanho de
        // `value`, que entra em decibéis e sai em escalar.
        let status = unsafe {
            AudioObjectGetPropertyData(
                self.device_id,
                &raw const address,
                0,
                std::ptr::null(),
                &raw mut size,
                (&raw mut value).cast(),
            )
        };
        (status == 0).then_some(value)
    }

    /// Estado real do volume depois de aplicado: escalar e decibéis lidos do hardware. Os decibéis são NaN no
    /// device que não os diz: o escalar dele continua valendo.
    pub fn read_volume(&self) -> Option<(f32, f64)> {
        let scalar = get_property::<f32>(
            self.device_id,
            &property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT),
        )
        .ok()?;
        let decibels = live_decibels(self.device_id).map_or(f64::NAN, f64::from);
        Some((scalar, decibels))
    }

    /// Escreve o volume e confirma lendo de volta. O HAL descarta a primeira escrita logo
    /// após uma reconfiguração de formato — devolvendo noErr e, pior, um valor de cache que
    /// faz a conferência imediata passar. Sem isto, o volume pedido pode simplesmente não
    /// valer, e o som sai no volume anterior.
    ///
    /// Por isso a espera de 30 ms antes de cada conferência: é o que torna a leitura capaz de
    /// discordar. Custa caro, então só o caminho de aquisição usa esta versão — uma vez por
    /// device tomado. Para as escritas do slider, ver `write_volume_now`.
    fn write_volume_confirmed(&self, target: f32) -> bool {
        let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
        for _ in 0..20 {
            if device_gone(set_property(self.device_id, &address, &target)) {
                return false;
            }
            // A confirmação precisa vir depois de uma pausa: ler imediatamente devolve o
            // valor que acabamos de escrever, mesmo quando o device não o assumiu.
            std::thread::sleep(Duration::from_millis(30));
            match get_property::<f32>(self.device_id, &address) {
                Ok(current) if (current - target).abs() < 0.005 => return true,
                Err(status) if device_gone(status) => return false,
                _ => {}
            }
        }
        false
    }

    /// Escreve o volume com o device já estável e confere na hora, sem espera.
    ///
    /// O cache que obriga `write_volume_confirmed` a dormir aparece logo após reconfigurar o
    /// formato. Com o device estável o comportamento medido é outro: em 20 escritas isoladas,
    /// lidas só 250 ms depois — tarde demais para qualquer cache curto mascarar um descarte —,
    /// nenhuma foi perdida; e uma rajada de 30 escritas seguidas deixou o hardware no último
    /// valor pedido. A leitura de conferência custa 0,17 ms; a espera que ela substitui,
    /// 30 ms. Como o slider escreve a cada quadro do arrasto, essa diferença é a diferença
    /// entre o som acompanhar o controle e chegar segundos depois.
    fn write_volume_now(&self, target: f32) -> bool {
        let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
        set_property(self.device_id, &address, &target);
        match get_property::<f32>(self.device_id, &address) {
            Ok(current) => (current - target).abs() < 0.005,
            Err(_) => false,
        }
    }

    /// Checagens comuns aos dois caminhos de escrita, incluindo guardar o volume anterior.
    fn prepare_volume_write(&mut self, scalar: f32) -> Result<f32, String> {
        let scalar = scalar.clamp(0.0, 1.0);
        let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);

        if !has_property(self.device_id, &address) {
            return Err("este device não expõe controle de volume".to_string());
        }
        if !is_property_settable(self.device_id, &address) {
            return Err("o volume deste device não é ajustável por software".to_string());
        }

        if self.original_volume < 0.0 {
            // Só a primeira mudança define o que restaurar.
            let current = get_property::<f32>(self.device_id, &address).map_err(|_| {
                "não consegui ler o volume atual para poder restaurá-lo depois".to_string()
            })?;
            self.original_volume = current;
        }
        Ok(scalar)
    }

    /// Ajusta o volume e guarda o anterior para devolvê-lo junto com o resto do estado.
    /// Chamar antes de `start`: depois, som já teria saído no volume antigo.
    ///
    /// Esta é a escrita da aquisição, logo depois de reconfigurar o formato — a única
    /// condição em que o HAL descarta a escrita em silêncio, então é aqui que a conferência
    /// cara se paga.
    pub fn set_volume(&mut self, scalar: f32) -> Result<(), String> {
        let pending = self.begin_volume(scalar)?;
        if !self.confirm_volume(&pending) {
            return Err(
                "o device não assumiu o volume pedido; não vou tocar sem essa garantia".to_string(),
            );
        }
        Ok(())
    }

    /// A primeira metade de `set_volume`: escreve e marca quando. Escrever aqui, logo depois
    /// do formato, mantém a ordem hog → rate → formato → volume; a conferência fica para
    /// `confirm_volume`, depois de o resto da partida ter corrido.
    pub fn begin_volume(&mut self, scalar: f32) -> Result<PendingVolume, String> {
        let scalar = self.prepare_volume_write(scalar)?;
        let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
        if device_gone(set_property(self.device_id, &address, &scalar)) {
            return Err("o device de saída sumiu durante a partida".to_string());
        }
        Ok(PendingVolume {
            target: scalar,
            written_at: Instant::now(),
        })
    }

    /// Espera o que faltar dos 30 ms desde a escrita e confere. Se o device descartou a
    /// escrita, volta ao laço de `write_volume_confirmed`.
    pub fn confirm_volume(&self, pending: &PendingVolume) -> bool {
        std::thread::sleep(settle_remaining(pending.written_at, Instant::now()));
        let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
        match get_property::<f32>(self.device_id, &address) {
            Ok(current) if (current - pending.target).abs() < 0.005 => true,
            Err(status) if device_gone(status) => false,
            _ => self.write_volume_confirmed(pending.target),
        }
    }

    /// Ajusta o volume durante a reprodução, com o device já configurado e estável — o
    /// caminho do slider. Confere na hora em vez de esperar; ver `write_volume_now`.
    pub fn set_volume_interactive(&mut self, scalar: f32) -> Result<(), String> {
        let scalar = self.prepare_volume_write(scalar)?;
        if !self.write_volume_now(scalar) {
            return Err("o device não assumiu o volume pedido".to_string());
        }
        Ok(())
    }

    /// A troca de modo nunca muda o volume que se ouve (ADR 0005): a soltura deixa o
    /// volume como está, em vez de devolver o de antes do hog. Rate, formato e hog voltam como
    /// sempre.
    pub fn keep_current_volume(&mut self) {
        self.original_volume = -1.0;
    }

    /// Registra o callback, que passa a ler de `playback`, e abre o fluxo. Só uma vez: um segundo registro
    /// soltaria o `Playback` do primeiro, com o callback dele ainda vivo. Para religar, `resume`.
    pub fn start(&mut self, playback: Arc<Playback>) -> Result<(), String> {
        if self.proc_id.is_some() {
            return Err("este device já tem um callback registrado".to_string());
        }
        let context = Arc::as_ptr(&playback) as *mut std::ffi::c_void;
        let mut proc_id: AudioDeviceIOProcID = None;
        // SAFETY: `context` aponta para o `Playback` deste `Arc`, que `self.playback` guarda até o
        // callback ser destruído; se o registro falha, ninguém o lê. `proc_id` vive até a chamada
        // voltar.
        let status = unsafe {
            AudioDeviceCreateIOProcID(self.device_id, Some(io_proc), context, &raw mut proc_id)
        };
        if status != 0 || proc_id.is_none() {
            return Err(format!(
                "não consegui registrar o callback de áudio: {}",
                os_status_text(status)
            ));
        }
        self.proc_id = proc_id;
        self.playback = Some(playback);

        // SAFETY: `proc_id` acabou de ser registrado neste device.
        let status = unsafe { AudioDeviceStart(self.device_id, self.proc_id) };
        if status != 0 {
            return Err(format!(
                "não consegui iniciar a reprodução: {}",
                os_status_text(status)
            ));
        }
        self.running = true;
        Ok(())
    }

    pub fn stop(&mut self) {
        if !self.running {
            return;
        }
        // SAFETY: `running` só fica verdadeiro com um `proc_id` registrado neste device, e ele só é
        // destruído depois de parar.
        let status = unsafe { AudioDeviceStop(self.device_id, self.proc_id) };
        self.stop_failed = status != 0;
        self.running = false;
    }

    /// Retoma sem recriar o IOProc. Chamar `start` de novo registraria um callback adicional
    /// e o anterior continuaria vivo, com os dois consumindo o mesmo ring buffer.
    pub fn resume(&mut self) -> Result<(), String> {
        if self.running {
            return Ok(());
        }
        if self.proc_id.is_none() {
            return Err("não há callback registrado para retomar".to_string());
        }
        // SAFETY: `proc_id` continua registrado neste device: destruí-lo o zera. O contexto que o
        // callback lê também vive: `self.playback` só o solta depois disso.
        let status = unsafe { AudioDeviceStart(self.device_id, self.proc_id) };
        if status != 0 {
            return Err(format!(
                "não consegui retomar a reprodução: {}",
                os_status_text(status)
            ));
        }
        self.running = true;
        Ok(())
    }

    /// Devolve o device ao estado original agora, em vez de esperar o `Drop`, e informa o que
    /// falhou. Chamar de novo (ou pelo `Drop`) não repete o trabalho, e só tenta o que `owner_unknown` deixou.
    pub fn finish(&mut self) -> Result<(), String> {
        self.restore();
        match self.restore_error.take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Depois de `finish`: o device não disse o dono, e não foi devolvido. Guarde-o e chame `finish` de novo.
    pub fn owner_unknown(&self) -> bool {
        self.hogged
    }

    /// Como o device ficou depois de `finish` falhar com `error`. `None` se o formato voltou e o que falhou
    /// foi outra coisa, ou se ele sumiu.
    pub fn unrestored(&self, error: String) -> Option<Unrestored> {
        let left_in = live_physical(self.stream_id)?;
        if left_in.same_as(&physical_format(&self.original_physical)) {
            return None;
        }
        Some(Unrestored {
            stream_id: self.stream_id,
            left_in,
            error,
        })
    }

    fn restore(&mut self) {
        if self.device_id == kAudioObjectUnknown {
            return;
        }

        self.stop();
        if self.proc_id.is_some() {
            // SAFETY: `proc_id` foi registrado neste device e é zerado logo abaixo: ninguém o usa de
            // novo.
            let status = unsafe { AudioDeviceDestroyIOProcID(self.device_id, self.proc_id) };
            self.destroy_failed = status != 0;
            self.proc_id = None;
            // Se nem o stop nem o destroy funcionaram, o callback pode continuar vivo, e o `Playback`
            // que ele lê fica vazado de propósito.
            let playback = self.playback.take();
            if self.stop_failed && self.destroy_failed {
                std::mem::forget(playback);
            }
        }

        // No compartilhado o rate, o formato e o volume são do sistema: a soltura só para o
        // IOProc. O rate original volta na soltura final, pelo engine (ADR 0005).
        if self.shared {
            self.original_volume = -1.0;
            return;
        }

        let me = std::process::id().cast_signed();
        // O dono antes de perguntar se está vivo: o device que some no meio não responde nenhum dos dois, e não
        // pode parecer um que só não diz o dono.
        let owner = hog_owner(self.device_id);
        let alive = crate::device_watch::is_alive(self.device_id);
        match give_back_decision(self.hogged, alive, owner, me) {
            GiveBackDecision::Now => {}
            GiveBackDecision::Forget => {
                // Sem erro: não há o que o usuário possa fazer, e a perda já foi relatada.
                self.saved_formats = false;
                self.original_volume = -1.0;
                self.hogged = false;
                return;
            }
            GiveBackDecision::Later => {
                self.restore_error = Some(
                    "o device não diz quem o usa e pode continuar em modo exclusivo; o player \
                     tenta devolvê-lo no próximo Play ou ao fechar"
                        .to_string(),
                );
                return;
            }
        }

        if self.saved_formats {
            self.restore_rate_and_formats();
            self.saved_formats = false;
        }

        // Depois dos formatos, porque a reconfiguração deles descarta escritas de volume; e
        // ainda sob posse exclusiva, para que a escrita não dispute o device com outro
        // processo.
        if self.original_volume >= 0.0 {
            if !self.write_volume_confirmed(self.original_volume) {
                self.restore_error =
                    Some("não consegui devolver o volume original ao device".to_string());
            }
            self.original_volume = -1.0;
        }

        if self.hogged {
            let release: pid_t = -1;
            let hog_address = property_address(kAudioDevicePropertyHogMode, SCOPE_GLOBAL);
            if set_property(self.device_id, &hog_address, &release) != 0 {
                self.restore_error =
                    Some("não consegui liberar o modo exclusivo do device".to_string());
            }
            self.hogged = false;
        }
    }

    /// Espelha a ordem de `acquire`: o rate primeiro, confirmado, e só então os formatos. Aplicar formato
    /// enquanto o device ainda está no rate negociado escreveria sobre um estado prestes a mudar.
    fn restore_rate_and_formats(&mut self) {
        let rate_address = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
        if set_property(self.device_id, &rate_address, &self.original_rate) != 0
            || !wait_for_rate(self.device_id, self.original_rate, self.watch.as_deref())
        {
            self.restore_error =
                Some("não consegui devolver o sample rate original ao device".to_string());
        }

        let physical_address = property_address(kAudioStreamPropertyPhysicalFormat, SCOPE_GLOBAL);
        let original = physical_format(&self.original_physical);
        if set_property(self.stream_id, &physical_address, &self.original_physical) != 0
            || !wait_for_physical_format(self.stream_id, &original, self.watch.as_deref())
        {
            self.restore_error =
                Some("não consegui devolver o formato físico original ao device".to_string());
        }
        let virtual_address = property_address(kAudioStreamPropertyVirtualFormat, SCOPE_GLOBAL);
        set_property(self.stream_id, &virtual_address, &self.original_virtual);
    }
}

impl Drop for HoggedDevice {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(any(test, feature = "testing"))]
pub mod testing {
    /// Todo teste de hardware da lib começa por aqui; os de `tests/` chamam direto
    /// `settled_default_output`. Depois que o teste anterior solta o hog, a saída padrão pode
    /// demorar a voltar ao device (até 7 ms, medido em 27/12/2026 com um monitor ligado); quem a
    /// lê nesse intervalo testa outro hardware, com outros rates. Garante só que ela parou de
    /// mudar, não qual device é.
    pub fn wait_for_settled_output() {
        assert!(
            super::settled_default_output(None).is_some(),
            "a saída padrão não assentou"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    // Requerem hardware e tomam o device por 1-2 segundos: rodar com `mise run hw-test`. Em
    // paralelo eles disputam o mesmo device e reprovam sem que haja defeito nenhum — daí o perfil
    // `hardware` do nextest, que os roda em série.

    /// Lê o rate direto do device que o teste tem na mão.
    ///
    /// Nunca via `query_default_output_device()`: sob hog mode o macOS aponta o "default
    /// output" para OUTRO hardware, e a leitura volta o rate do device errado. Foi assim que
    /// `toma_o_device_e_restaura` passou a reprovar sem que houvesse defeito — ele conferia o
    /// rate das caixas embutidas enquanto segurava o fone.
    fn hardware_rate(id: AudioObjectID) -> f64 {
        get_property::<f64>(
            id,
            &property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL),
        )
        .expect("ler o nominal rate do device")
    }

    /// Mesmo motivo de `hardware_rate`, para o volume.
    fn hardware_volume(id: AudioObjectID) -> f32 {
        get_property::<f32>(
            id,
            &property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT),
        )
        .expect("ler o volume do device")
    }

    /// Outra saída que o macOS aceita como padrão, além de `current`.
    fn other_output(current: AudioObjectID) -> Option<AudioObjectID> {
        let devices: Vec<AudioObjectID> = get_property_array(
            kAudioObjectSystemObject,
            &property_address(kAudioHardwarePropertyDevices, SCOPE_GLOBAL),
        )
        .ok()?;
        devices.into_iter().filter(|&id| id != current).find(|&id| {
            get_property::<u32>(
                id,
                &property_address(kAudioDevicePropertyDeviceCanBeDefaultDevice, SCOPE_OUTPUT),
            )
            .is_ok_and(|allowed| allowed != 0)
        })
    }

    const HEADPHONES: Option<AudioObjectID> = Some(71);
    const DAC: Option<AudioObjectID> = Some(82);

    /// Só anda quando a espera dorme.
    struct SimulatedClock {
        started: Instant,
        slept: Cell<Duration>,
    }

    impl Clock for SimulatedClock {
        fn now(&self) -> Instant {
            self.started + self.slept.get()
        }

        fn sleep(&self, pause: Duration) {
            self.slept.set(self.slept.get() + pause);
        }
    }

    /// Lê `outputs` em ordem, repetindo a lista se a espera pedir mais. Devolve a saída que valeu e quando foi cada
    /// leitura.
    fn settle_over(outputs: &[Option<AudioObjectID>]) -> (Option<AudioObjectID>, Vec<Duration>) {
        let clock = SimulatedClock {
            started: Instant::now(),
            slept: Cell::new(Duration::ZERO),
        };
        let mut read_at = Vec::new();
        let settled = settle(
            &clock,
            || {
                let output = outputs[read_at.len() % outputs.len()];
                read_at.push(clock.slept.get());
                output
            },
            None,
        );
        (settled, read_at)
    }

    /// A primeira leitura nunca vale sozinha, porque a saída pode estar mudando.
    #[test]
    fn a_saida_padrao_so_vale_na_segunda_leitura_igual() {
        let (assentada, leituras) = settle_over(&[DAC]);

        assert_eq!(assentada, DAC);
        assert_eq!(leituras, [Duration::ZERO, DEFAULT_OUTPUT_SETTLE]);
    }

    #[test]
    fn a_saida_padrao_que_muda_ou_some_recomeca_a_contagem() {
        let ninguem = Some(kAudioObjectUnknown);
        for (saidas, valeu) in [
            (vec![HEADPHONES, DAC, DAC], DAC),
            (vec![DAC, None, DAC, DAC], DAC),
            (vec![ninguem, ninguem, HEADPHONES, HEADPHONES], HEADPHONES),
        ] {
            let (assentada, leituras) = settle_over(&saidas);
            assert_eq!(assentada, valeu, "{saidas:?}");
            assert_eq!(leituras.len(), saidas.len(), "{saidas:?}");
        }
    }

    #[test]
    fn a_saida_padrao_que_nunca_assenta_desiste_no_prazo() {
        let (assentada, leituras) = settle_over(&[HEADPHONES, DAC]);

        assert_eq!(assentada, None);
        assert_eq!(leituras.last(), Some(&DEFAULT_OUTPUT_LIMIT));
    }

    #[test]
    #[ignore = "precisa de duas saídas de áudio; troca a saída padrão por um instante, sem som"]
    fn a_saida_padrao_trocada_avisa_e_assenta_no_device_novo() {
        testing::wait_for_settled_output();
        let watch = crate::device_watch::default_output_watch().expect("deveria registrar");
        let original = settled_default_output(Some(&watch)).expect("a saída padrão");
        let Some(outra) = other_output(original) else {
            eprintln!("pulando: só há uma saída de áudio");
            return;
        };
        let endereco = property_address(kAudioHardwarePropertyDefaultOutputDevice, SCOPE_GLOBAL);
        let vista = watch.generation(Watched::DefaultOutput);

        let trocou = set_property(kAudioObjectSystemObject, &endereco, &outra);
        let avisou = watch.wait_for_change(Watched::DefaultOutput, vista, Duration::from_secs(2));
        let assentou = settled_default_output(Some(&watch));
        set_property(kAudioObjectSystemObject, &endereco, &original);
        let voltou = settled_default_output(Some(&watch));

        assert_eq!(trocou, 0, "o macOS recusou a troca da saída padrão");
        assert!(avisou, "a troca da saída padrão não gerou notificação");
        assert_eq!(assentou, Some(outra));
        assert_eq!(voltou, Some(original), "a saída padrão deveria ter voltado");
    }

    #[test]
    fn a_espera_do_volume_desconta_o_trabalho_feito_depois_da_escrita() {
        let escrita = Instant::now();
        assert_eq!(settle_remaining(escrita, escrita), VOLUME_SETTLE);
        assert_eq!(
            settle_remaining(escrita, escrita + Duration::from_millis(12)),
            Duration::from_millis(18)
        );
        assert_eq!(
            settle_remaining(escrita, escrita + Duration::from_millis(45)),
            Duration::ZERO
        );
    }

    #[test]
    fn a_espera_acorda_na_notificacao_sem_esperar_o_intervalo() {
        let watch = Arc::new(WatchState::new());
        let pronto = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let notificador = {
            let watch = Arc::clone(&watch);
            let pronto = Arc::clone(&pronto);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                pronto.store(true, std::sync::atomic::Ordering::SeqCst);
                watch.record(Watched::NominalRate);
                watch.wake_waiters();
            })
        };
        let inicio = Instant::now();

        let assumiu = wait_until(
            || {
                if pronto.load(std::sync::atomic::Ordering::SeqCst) {
                    Check::Ready
                } else {
                    Check::NotYet
                }
            },
            Some((&watch, Watched::NominalRate)),
            Duration::from_secs(1),
            Duration::from_secs(5),
        );

        notificador
            .join()
            .expect("o notificador não deveria entrar em pânico");
        assert!(assumiu);
        assert!(
            inicio.elapsed() < Duration::from_millis(500),
            "{:?}",
            inicio.elapsed()
        );
    }

    #[test]
    fn a_espera_sem_listener_confere_no_intervalo_ate_o_prazo() {
        let mut conferencias = 0;
        let inicio = Instant::now();

        let assumiu = wait_until(
            || {
                conferencias += 1;
                Check::NotYet
            },
            None,
            Duration::from_millis(10),
            Duration::from_millis(60),
        );

        assert!(!assumiu);
        assert!(inicio.elapsed() >= Duration::from_millis(60));
        // Sob carga o `sleep` passa do pedido: o que importa é conferir mais de uma vez e parar
        // no prazo.
        assert!(
            (2..=8).contains(&conferencias),
            "{conferencias} conferências"
        );
    }

    #[test]
    fn a_espera_desiste_na_hora_se_o_device_sumiu() {
        let inicio = Instant::now();
        let assumiu = wait_until(
            || Check::Gone,
            None,
            Duration::from_millis(10),
            Duration::from_secs(2),
        );
        assert!(!assumiu);
        assert!(inicio.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn so_objeto_ou_device_invalido_contam_como_device_que_sumiu() {
        assert!(device_gone(kAudioHardwareBadObjectError.cast_signed()));
        assert!(device_gone(kAudioHardwareBadDeviceError.cast_signed()));
        assert!(!device_gone(0));
        assert!(!device_gone(
            kAudioHardwareUnknownPropertyError.cast_signed()
        ));
    }

    #[test]
    fn so_devolve_device_vivo_e_nosso_e_espera_o_que_nao_diz_o_dono() {
        let eu: pid_t = 4242;
        for (hogged, alive, owner, expected, case) in [
            (true, true, Some(eu), GiveBackDecision::Now, "ainda nosso"),
            (true, false, Some(eu), GiveBackDecision::Forget, "sumiu"),
            (true, false, None, GiveBackDecision::Forget, "sumiu calado"),
            (true, true, Some(99), GiveBackDecision::Forget, "de outro"),
            (true, true, Some(-1), GiveBackDecision::Forget, "de ninguém"),
            (true, true, None, GiveBackDecision::Later, "dono ilegível"),
            (
                false,
                true,
                Some(eu),
                GiveBackDecision::Forget,
                "nunca tomado",
            ),
            (
                false,
                true,
                None,
                GiveBackDecision::Forget,
                "nem tomado nem lido",
            ),
        ] {
            let decision = give_back_decision(hogged, alive, owner, eu);
            assert_eq!(decision, expected, "{case}");
        }
    }

    #[test]
    fn o_rate_original_so_volta_se_o_device_ainda_esta_no_rate_do_player() {
        let pode =
            |alive, owner, live| may_restore_shared_rate(alive, owner, live, 96_000.0, 44_100.0);
        assert!(pode(true, Some(-1), 96_000.0));
        assert!(!pode(true, Some(-1), 48_000.0), "outro app trocou o rate");
        assert!(!pode(true, Some(99), 96_000.0), "outro app tem o hog");
        assert!(!pode(true, None, 96_000.0), "dono ilegível");
        assert!(!pode(false, Some(-1), 96_000.0), "device que sumiu");
        assert!(
            !may_restore_shared_rate(true, Some(-1), 44_100.0, 44_100.0, 44_100.0),
            "o player não trocou o rate"
        );
    }

    #[test]
    fn hog_ocupado_diz_o_app_e_o_pid() {
        let com_nome = hog_busy_message(99, Some("Spotifast"));
        let sem_nome = hog_busy_message(99, None);
        assert!(
            com_nome.contains("Spotifast") && com_nome.contains("99"),
            "{com_nome}"
        );
        assert!(sem_nome.contains("99"), "{sem_nome}");
    }

    #[test]
    fn o_nome_do_processo_vem_da_libproc() {
        let proprio = process_name(std::process::id().cast_signed());
        assert!(
            proprio.as_deref().is_some_and(|nome| !nome.is_empty()),
            "{proprio:?}"
        );
        assert_eq!(process_name(i32::MAX), None);
    }

    #[test]
    fn objeto_desconhecido_nao_esta_vivo() {
        let sinais = live_signals(kAudioObjectUnknown, kAudioObjectUnknown);
        assert_ne!(sinais.alive, Some(true));
        assert_eq!(sinais.hog_owner, None);
    }

    #[test]
    #[ignore = "toma o device de saída por um instante"]
    fn toma_o_device_e_restaura() {
        testing::wait_for_settled_output();
        let device = query_default_output_device().expect("device");
        let rate_antes = device.nominal_rate;
        let alvo = if same_rate(rate_antes, 44100.0) {
            48000.0
        } else {
            44100.0
        };
        let idx = device
            .caps
            .physical_formats
            .iter()
            .position(|f| same_rate(f.sample_rate, alvo))
            .expect("device deveria oferecer formato no rate alvo");

        {
            let mut hogged = HoggedDevice::new();
            hogged
                .acquire(&device, alvo, &device.physical_formats[idx])
                .expect("acquire deveria funcionar");

            let agora = hardware_rate(device.id);
            assert!(
                same_rate(agora, alvo),
                "device deveria estar travado em {alvo}, está em {agora}"
            );
        } // Drop restaura

        std::thread::sleep(Duration::from_millis(500));
        let depois = hardware_rate(device.id);
        assert!(
            same_rate(depois, rate_antes),
            "rate deveria voltar a {rate_antes}, está em {depois}"
        );
    }

    #[test]
    #[ignore = "toma o device de saída por um instante"]
    #[expect(
        clippy::too_many_lines,
        reason = "a sequência toda é o cenário do defeito, e só faz sentido inteira"
    )]
    fn acquire_ignora_nominal_rate_cacheado_e_le_o_hardware_ao_vivo() {
        testing::wait_for_settled_output();
        // Reproduz, no nível onde a correção mora, o bug mais grave da onda: `Engine::load()`
        // consulta o device *antes* de `stop_and_release` devolvê-lo (de propósito, para
        // poder negociar sem apagar a faixa em reprodução se a negociação falhar) — então,
        // com uma faixa ainda tocando, essa consulta pode trazer um `OutputDevice.nominal_rate`
        // que é, na verdade, o rate que a própria sessão em curso impôs, não o rate original.
        // Uma reprodução fiel via `Engine` inteiro não é confiável neste hardware: com fone
        // conectado, o macOS aponta o "device de saída padrão" para as caixas embutidas
        // enquanto o fone está retido (o mesmo efeito descrito no README, seção Volume) — a
        // consulta feita durante o hog acerta outro device físico, não o mesmo device com um
        // rate desatualizado. Este teste isola só o mecanismo que `acquire()` de fato controla:
        // simula o `OutputDevice` "stale" que `load()` produziria, sem depender de qual device
        // o macOS resolve chamar de "padrão" nesse meio-tempo.
        let device = query_default_output_device().expect("device");
        let rate_original = device.nominal_rate;

        let rate_a = if same_rate(rate_original, 44100.0) {
            48000.0
        } else {
            44100.0
        };
        let rate_b = if same_rate(rate_a, 96000.0) || same_rate(rate_original, 96000.0) {
            88200.0
        } else {
            96000.0
        };
        assert!(
            !same_rate(rate_a, rate_b),
            "rate_a e rate_b precisam diferir para o teste fazer sentido"
        );

        let idx_a = device
            .caps
            .physical_formats
            .iter()
            .position(|f| same_rate(f.sample_rate, rate_a))
            .expect("device deveria oferecer formato no rate_a");
        let idx_b = device
            .caps
            .physical_formats
            .iter()
            .position(|f| same_rate(f.sample_rate, rate_b))
            .expect("device deveria oferecer formato no rate_b");

        // Sessão A: toma o device em rate_a e solta — o hardware volta a rate_original.
        {
            let mut hog_a = HoggedDevice::new();
            hog_a
                .acquire(&device, rate_a, &device.physical_formats[idx_a])
                .expect("acquire A deveria funcionar");
        } // Drop restaura

        std::thread::sleep(Duration::from_millis(500));
        let depois_de_a = hardware_rate(device.id);
        assert!(
            same_rate(depois_de_a, rate_original),
            "pré-condição do teste falhou: deveria estar em {rate_original} depois da sessão \
             A, está em {depois_de_a}"
        );

        // Simula o `OutputDevice` que `load()` produziria se consultasse o device ainda retido
        // pela sessão A: mesmo id/stream/caps, mas `nominal_rate` travado no valor que a sessão
        // A impôs — o hardware real já voltou a `rate_original`, só este campo ficou
        // desatualizado, exatamente como uma consulta feita com o device ainda hogado faria.
        let mut device_stale = query_output_device(device.id).expect("device");
        device_stale.nominal_rate = rate_a;

        // Sessão B: adquire com o `OutputDevice` stale, pedindo um rate diferente de ambos.
        let mut hog_b = HoggedDevice::new();
        hog_b
            .acquire(&device_stale, rate_b, &device.physical_formats[idx_b])
            .expect("acquire B deveria funcionar");

        // A prova direta: `restore()` depois de setar o rate errado também seta o formato
        // físico salvo em `original_physical` — que É lido ao vivo, sem passar pelo campo
        // problemático —, e em muitos devices isso arrasta o rate nominal junto, mascarando o
        // sintoma observável no hardware. Por isso a checagem que não pode ser mascarada é no
        // campo privado que a correção passou a preencher com uma leitura ao vivo, não com
        // `device_stale.nominal_rate` (o valor propositalmente desatualizado, rate_a).
        // Acessível porque `tests` é submódulo de `device`, do mesmo jeito que
        // `engine::tests` acessa o campo privado `EngineInner::source`.
        assert!(
            same_rate(hog_b.original_rate, rate_original),
            "original_rate deveria ser o rate lido ao vivo do hardware ({rate_original} Hz), \
             não o nominal_rate cacheado passado em `device` ({rate_a} Hz); ficou em {}",
            hog_b.original_rate
        );

        drop(hog_b); // Drop restaura
        std::thread::sleep(Duration::from_millis(500));
        let rate_final = hardware_rate(device.id);
        assert!(
            same_rate(rate_final, rate_original),
            "o device deveria voltar a {rate_original} Hz (o original de antes de qualquer \
             hog), está em {rate_final} Hz"
        );
    }

    #[test]
    #[ignore = "toma o device de saída por um instante"]
    fn a_linha_de_base_continua_valendo_depois_de_o_device_assentar() {
        testing::wait_for_settled_output();
        // Uma linha de base lida antes de o formato assentar viraria perda falsa: o player
        // pararia sozinho no meio da faixa.
        let device = query_default_output_device().expect("device");
        let alvo = if same_rate(device.nominal_rate, 44100.0) {
            48000.0
        } else {
            44100.0
        };
        let idx = device
            .caps
            .physical_formats
            .iter()
            .position(|f| same_rate(f.sample_rate, alvo))
            .expect("device deveria oferecer formato no rate alvo");

        let mut hogged = HoggedDevice::new();
        hogged
            .acquire(&device, alvo, &device.physical_formats[idx])
            .expect("acquire deveria funcionar");
        let base = hogged
            .baseline()
            .expect("o acquire deveria gravar a linha de base");
        std::thread::sleep(Duration::from_millis(500));
        let depois = live_signals(device.id, device.stream_id);

        assert_eq!(
            audio_domain::recovery::verdict(&depois, &base),
            None,
            "{depois:?} x {base:?}"
        );
    }

    /// O compartilhado reaproveita o `HoggedDevice` do exclusivo. A soltura dele entre faixas
    /// não pode devolver nada: o volume é o do sistema, e o rate original só volta na soltura
    /// final, pelo engine.
    #[test]
    #[ignore = "usa o device de saída por um instante; troca o rate e o volume"]
    fn a_soltura_do_compartilhado_nao_devolve_volume_nem_rate() {
        testing::wait_for_settled_output();
        let device = query_default_output_device().expect("device");
        if device.volume < 0.0 {
            eprintln!("pulando: device sem controle de volume");
            return;
        }
        let familia = device.current_family.expect("o formato atual do device");
        let alvo = if same_rate(device.nominal_rate, 44100.0) {
            48000.0
        } else {
            44100.0
        };
        let idx = device
            .caps
            .physical_formats
            .iter()
            .position(|f| {
                same_rate(f.sample_rate, alvo)
                    && f.sample_type == familia.sample_type
                    && f.bits_per_channel == familia.bits_per_channel
                    && f.channels == familia.channels
            })
            .expect("o formato atual deveria existir no rate alvo");
        let volume_alvo = if device.volume > 0.1 {
            device.volume - 0.05
        } else {
            device.volume + 0.05
        };

        let mut compartilhado = HoggedDevice::new();
        compartilhado
            .acquire_shared(&device, alvo, &device.physical_formats[idx])
            .expect("acquire_shared deveria funcionar");
        assert_eq!(
            hog_owner(device.id),
            Some(-1),
            "o compartilhado não toma o hog"
        );
        compartilhado
            .set_volume(volume_alvo)
            .expect("o volume deveria ser escrito");
        compartilhado.finish().expect("a soltura não escreve nada");
        drop(compartilhado);
        std::thread::sleep(Duration::from_millis(300));
        let rate_depois = hardware_rate(device.id);
        let volume_depois = hardware_volume(device.id);

        let rate_address = property_address(kAudioDevicePropertyNominalSampleRate, SCOPE_GLOBAL);
        let volume_address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
        set_property(device.id, &rate_address, &device.nominal_rate);
        set_property(device.id, &volume_address, &device.volume);
        std::thread::sleep(Duration::from_millis(300));

        assert!(same_rate(rate_depois, alvo), "o rate voltou: {rate_depois}");
        assert!(
            (volume_depois - volume_alvo).abs() < 0.01,
            "o volume voltou: era {volume_alvo}, está em {volume_depois}"
        );
    }

    #[test]
    #[ignore = "toma o device de saída por um instante"]
    fn ajusta_e_restaura_o_volume() {
        testing::wait_for_settled_output();
        let device = query_default_output_device().expect("device");
        if device.volume < 0.0 {
            eprintln!("pulando: device sem controle de volume");
            return;
        }
        let original = device.volume;
        let idx = device
            .caps
            .physical_formats
            .iter()
            .position(|f| same_rate(f.sample_rate, device.nominal_rate))
            .expect("formato no rate atual");

        {
            let mut hogged = HoggedDevice::new();
            hogged
                .acquire(&device, device.nominal_rate, &device.physical_formats[idx])
                .expect("acquire");
            hogged.set_volume(0.2).expect("set_volume");

            let (scalar, _) = hogged.read_volume().expect("read_volume");
            assert!(
                (scalar - 0.2).abs() < 0.005,
                "volume deveria ser 0.2, é {scalar}"
            );
        }

        std::thread::sleep(Duration::from_millis(500));
        let depois = hardware_volume(device.id);
        assert!(
            (depois - original).abs() < 0.01,
            "volume deveria voltar a {original}, está em {depois}"
        );
    }

    /// A troca de modo solta o exclusivo com o volume que se ouvia, e não com o de antes do hog.
    #[test]
    #[ignore = "precisa de um device de saída real; toma o device e baixa o volume por um instante"]
    fn a_soltura_que_mantem_o_volume_nao_devolve_o_de_antes_do_hog() {
        testing::wait_for_settled_output();
        let device = query_default_output_device().expect("device");
        if device.volume < 0.02 {
            eprintln!("pulando: device sem controle de volume ou já no mínimo");
            return;
        }
        let original = device.volume;
        let alvo = original / 2.0;
        let idx = device
            .caps
            .physical_formats
            .iter()
            .position(|f| same_rate(f.sample_rate, device.nominal_rate))
            .expect("formato no rate atual");

        {
            let mut hogged = HoggedDevice::new();
            hogged
                .acquire(&device, device.nominal_rate, &device.physical_formats[idx])
                .expect("acquire");
            hogged.set_volume(alvo).expect("set_volume");
            hogged.keep_current_volume();
            hogged.finish().expect("a soltura deveria funcionar");
            assert_eq!(hog_owner(device.id), Some(-1), "o hog saiu");
        }

        std::thread::sleep(Duration::from_millis(500));
        let depois = hardware_volume(device.id);
        let endereco = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
        set_property(device.id, &endereco, &original);
        assert!(
            (depois - alvo).abs() < 0.01,
            "o volume deveria ficar em {alvo}, está em {depois} (antes do hog: {original})"
        );
    }
}
