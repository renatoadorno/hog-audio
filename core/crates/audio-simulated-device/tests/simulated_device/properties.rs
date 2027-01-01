//! As leituras do HAL por baixo do player. A resposta de outro tamanho é recusada: aceita, seria um valor feito de
//! bytes que ninguém escreveu.

use audio_hal::device::{OutputDevice, query_default_output_device};
use audio_hal::ffi::{get_property, get_property_array, property_address};
use coreaudio_sys::*;

use crate::device::Device;
use crate::hal;
use crate::mac::SimulatedMac;

const WRONG_SIZE: OSStatus = kAudioHardwareBadPropertySizeError.cast_signed();

fn default_output() -> OutputDevice {
    query_default_output_device().expect("a saída simulada")
}

#[test]
fn o_valor_mais_curto_que_o_tipo_e_recusado() {
    let _mac = SimulatedMac::with(Device::headphones());
    let device = default_output();
    let four_bytes = property_address(
        kAudioDevicePropertyBufferFrameSize,
        kAudioObjectPropertyScopeGlobal,
    );

    let read = get_property::<f64>(device.id, &four_bytes);

    assert_eq!(read, Err(WRONG_SIZE));
    assert!(get_property::<u32>(device.id, &four_bytes).is_ok());
}

/// Um formato tem 40 bytes, que não são um número inteiro de faixas de rate, de 16. Aceito, o HAL escreveria os 8
/// últimos fora da lista.
#[test]
fn a_lista_com_um_pedaco_sobrando_e_recusada() {
    let _mac = SimulatedMac::with(Device::headphones());
    let device = default_output();
    let format = property_address(
        kAudioStreamPropertyPhysicalFormat,
        kAudioObjectPropertyScopeGlobal,
    );

    let read = get_property_array::<AudioValueRange>(device.stream_id, &format);

    assert_eq!(read.map(|ranges| ranges.len()), Err(WRONG_SIZE));
}

#[test]
fn a_lista_que_encolhe_entre_as_duas_perguntas_nao_ganha_itens_vazios() {
    let _mac = SimulatedMac::with(Device::headphones());
    let device = default_output();
    let rates = property_address(
        kAudioDevicePropertyAvailableNominalSampleRates,
        kAudioObjectPropertyScopeGlobal,
    );
    let read = || get_property_array::<AudioValueRange>(device.id, &rates).expect("os rates");
    let before = read();

    hal::forget_a_rate_after_the_size();
    let after = read();

    assert_eq!(after.len(), before.len() - 1);
    assert!(after.iter().all(|range| range.mMinimum > 0.0));
}
