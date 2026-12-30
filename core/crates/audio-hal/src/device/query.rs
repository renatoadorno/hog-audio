//! O que o device é e aceita, lido do HAL, e a tradução do formato do Core Audio para o do núcleo.

use coreaudio_sys::*;

use super::volume::has_adjustable_volume;
use super::{SCOPE_GLOBAL, SCOPE_OUTPUT};
use crate::ffi::{
    get_property, get_property_array, get_string_property, os_status_text, property_address,
};
use audio_domain::bit_perfect::Output;
use audio_domain::format::{
    DeviceCaps, FormatFamily, PcmFormat, PhysicalFormatDesc, SampleRateRange, SampleType,
};
use audio_domain::recovery::{LiveSignals, PhysicalFormat};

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

/// O mesmo formato, sem a marca que diz ao HAL para não misturar: ela não muda como as amostras estão
/// guardadas.
pub fn without_mixing_flag(format: &AudioStreamBasicDescription) -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mFormatFlags: format.mFormatFlags & !kAudioFormatFlagIsNonMixable,
        ..*format
    }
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

pub(super) fn format_family(format: &AudioStreamBasicDescription) -> FormatFamily {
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
pub(super) fn pcm_format(format: &AudioStreamBasicDescription) -> Option<PcmFormat> {
    (format.mFormatID == kAudioFormatLinearPCM).then(|| PcmFormat {
        sample_rate: format.mSampleRate,
        family: format_family(format),
    })
}

/// A cópia de leitura que a regra da perda compara. Quem volta ao device é o original, que o `HoggedDevice` guarda.
pub(super) fn physical_format(format: &AudioStreamBasicDescription) -> PhysicalFormat {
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

pub(super) fn live_physical(stream: AudioObjectID) -> Option<PhysicalFormat> {
    get_property::<AudioStreamBasicDescription>(
        stream,
        &property_address(kAudioStreamPropertyPhysicalFormat, SCOPE_GLOBAL),
    )
    .ok()
    .map(|format| physical_format(&format))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
