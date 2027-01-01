//! Helpers sobre a API de propriedades do Core Audio. Toda travessia de FFI passa por aqui,
//! para que o resto do código não repita o padrão de ponteiro e tamanho.

use coreaudio_sys::*;
use std::mem::{MaybeUninit, size_of};

/// O que os crates de cima usam do Core Audio. No player, só este crate depende do `coreaudio-sys`, e a lista é
/// explícita para cada nome novo ser uma decisão.
pub use coreaudio_sys::{
    AudioObjectID, AudioStreamBasicDescription, kAudioDevicePropertyHogMode,
    kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyVolumeScalar,
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, kAudioFormatFlagIsNonMixable,
    kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger, kAudioFormatFlagsNativeEndian,
    kAudioFormatLinearPCM, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeOutput,
    kAudioObjectUnknown, pid_t,
};

/// O tamanho de `T` no tipo que o Core Audio usa.
#[expect(
    clippy::cast_possible_truncation,
    reason = "os valores trocados com o Core Audio têm dezenas de bytes"
)]
pub(crate) const fn size_of_u32<T>() -> u32 {
    size_of::<T>() as u32
}

pub fn property_address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// Um valor que se troca com o HAL como bytes crus. É uma lista fechada de tipos do Core Audio, para nenhum outro
/// ser lido de uma propriedade.
///
/// # Safety
///
/// Qualquer combinação de bits é um valor válido do tipo, e ele não tem bytes de enchimento.
pub unsafe trait PropertyValue: Copy {}

// SAFETY: um número aceita qualquer combinação de bits.
unsafe impl PropertyValue for u32 {}
// SAFETY: como `u32`. É também o `pid_t`.
unsafe impl PropertyValue for i32 {}
// SAFETY: como `u32`.
unsafe impl PropertyValue for f32 {}
// SAFETY: como `u32`.
unsafe impl PropertyValue for f64 {}
// SAFETY: um `f64` e oito `u32`, sem enchimento.
unsafe impl PropertyValue for AudioStreamBasicDescription {}
// SAFETY: dois `f64`.
unsafe impl PropertyValue for AudioValueRange {}
// SAFETY: as duas structs acima, uma depois da outra.
unsafe impl PropertyValue for AudioStreamRangedDescription {}
// SAFETY: como endereço, qualquer combinação de bits vale. Quem o segue responde por ele.
unsafe impl PropertyValue for CFStringRef {}
// SAFETY: como `CFStringRef`.
#[cfg(test)]
unsafe impl PropertyValue for CFRunLoopRef {}

/// Um valor que também se escreve no HAL. Ponteiro não entra: o HAL o seguiria, e nada garante que ele aponte para
/// alguma coisa.
pub trait WritableValue: PropertyValue {}

impl WritableValue for u32 {}
impl WritableValue for i32 {}
impl WritableValue for f32 {}
impl WritableValue for f64 {}
impl WritableValue for AudioStreamBasicDescription {}

/// O que as leituras devolvem quando o HAL responde com um tamanho que não é o do tipo pedido.
const WRONG_SIZE: OSStatus = kAudioHardwareBadPropertySizeError.cast_signed();

pub fn get_property<T: PropertyValue>(
    object: AudioObjectID,
    address: &AudioObjectPropertyAddress,
) -> Result<T, OSStatus> {
    let mut value = MaybeUninit::<T>::uninit();
    let mut size = size_of_u32::<T>();
    // SAFETY: `address`, `size` e `value` vivem até a chamada voltar, e o HAL escreve no máximo
    // `size` bytes, que é o tamanho de `value`.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            address,
            0,
            std::ptr::null(),
            &raw mut size,
            value.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return Err(status);
    }
    if size != size_of_u32::<T>() {
        return Err(WRONG_SIZE);
    }
    // SAFETY: o HAL preencheu os `size` bytes, que são o valor inteiro, e qualquer combinação de bits é um `T`
    // válido (`PropertyValue`).
    Ok(unsafe { value.assume_init() })
}

pub fn set_property<T: WritableValue>(
    object: AudioObjectID,
    address: &AudioObjectPropertyAddress,
    value: &T,
) -> OSStatus {
    // SAFETY: `address` e `value` são referências vivas, que o HAL só lê, e o tamanho passado é o
    // de `value`.
    unsafe {
        AudioObjectSetPropertyData(
            object,
            address,
            0,
            std::ptr::null(),
            size_of_u32::<T>(),
            std::ptr::from_ref::<T>(value).cast(),
        )
    }
}

pub fn get_property_array<T: PropertyValue + Default>(
    object: AudioObjectID,
    address: &AudioObjectPropertyAddress,
) -> Result<Vec<T>, OSStatus> {
    let mut size: u32 = 0;
    // SAFETY: `address` e `size` vivem até a chamada voltar, e o HAL só escreve em `size`.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(object, address, 0, std::ptr::null(), &raw mut size)
    };
    if status != 0 {
        return Err(status);
    }

    let mut out = vec![T::default(); whole_items::<T>(size)?];
    if out.is_empty() {
        return Ok(out);
    }

    // SAFETY: o HAL escreve no máximo `size` bytes, que são um número inteiro de elementos e exatamente o
    // tamanho de `out`. Qualquer combinação de bits é um `T` válido (`PropertyValue`).
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            address,
            0,
            std::ptr::null(),
            &raw mut size,
            out.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return Err(status);
    }
    // A lista pode ter encolhido entre as duas perguntas.
    out.truncate(whole_items::<T>(size)?);
    Ok(out)
}

/// Quantos `T` há em `size` bytes. Um pedaço sobrando é sinal de que a propriedade é de outro tipo.
fn whole_items<T>(size: u32) -> Result<usize, OSStatus> {
    let size = size as usize;
    if size.is_multiple_of(size_of::<T>()) {
        Ok(size / size_of::<T>())
    } else {
        Err(WRONG_SIZE)
    }
}

/// As propriedades de um device que são texto. A lista é fechada porque o HAL entrega um `CFString`: outra
/// propriedade, lida como texto, daria um endereço inventado.
#[derive(Clone, Copy, Debug)]
pub enum TextProperty {
    Name,
    Uid,
}

/// Lê um texto do device e o devolve como `String`, já liberando a referência.
pub fn get_text(object: AudioObjectID, property: TextProperty) -> Result<String, OSStatus> {
    let selector = match property {
        TextProperty::Name => kAudioObjectPropertyName,
        TextProperty::Uid => kAudioDevicePropertyDeviceUID,
    };
    let address = property_address(selector, kAudioObjectPropertyScopeGlobal);
    let reference = get_property::<CFStringRef>(object, &address)?;
    // SAFETY: as duas propriedades são `CFString`, e o HAL a entrega já retida; a posse passa para
    // `cf_string_into_owned`, que faz o `CFRelease`.
    Ok(unsafe { cf_string_into_owned(reference) })
}

/// Registra `listener` para a propriedade.
///
/// # Safety
///
/// O HAL passa `context` cru ao `listener` a cada notificação, até o listener ser removido.
/// Quem chama garante que `context` continua válido durante todo esse tempo.
pub unsafe fn add_property_listener(
    object: AudioObjectID,
    address: &AudioObjectPropertyAddress,
    listener: AudioObjectPropertyListenerProc,
    context: *mut std::ffi::c_void,
) -> Result<(), OSStatus> {
    // SAFETY: `address` é uma referência viva, e quem chama garante que `context` vale enquanto o
    // listener estiver registrado.
    let status = unsafe { AudioObjectAddPropertyListener(object, address, listener, context) };
    if status == 0 { Ok(()) } else { Err(status) }
}

pub fn has_property(object: AudioObjectID, address: &AudioObjectPropertyAddress) -> bool {
    // SAFETY: `address` é uma referência viva, que o HAL só lê, e `object` é um número.
    unsafe { AudioObjectHasProperty(object, address) != 0 }
}

pub fn is_property_settable(object: AudioObjectID, address: &AudioObjectPropertyAddress) -> bool {
    let mut settable: Boolean = 0;
    // SAFETY: `address` e `settable` vivem até a chamada voltar.
    let status = unsafe { AudioObjectIsPropertySettable(object, address, &raw mut settable) };
    status == 0 && settable != 0
}

/// Formata um `OSStatus` como fourcc legível quando possível, senão como número.
pub fn os_status_text(status: OSStatus) -> String {
    let value = status.cast_unsigned();
    let chars = [
        ((value >> 24) & 0xFF) as u8,
        ((value >> 16) & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        (value & 0xFF) as u8,
    ];
    let legible = chars.iter().all(u8::is_ascii_graphic);
    if legible {
        format!("{} ({})", String::from_utf8_lossy(&chars), status)
    } else {
        format!("{status}")
    }
}

/// Converte uma `CFStringRef` para `String` e a libera.
///
/// # Safety
///
/// `reference` tem de ser nula ou uma `CFStringRef` válida cuja posse passa para esta
/// função: ela chama `CFRelease` na saída. Usar a referência depois disto é uso após
/// liberação.
pub unsafe fn cf_string_into_owned(reference: CFStringRef) -> String {
    if reference.is_null() {
        return String::new();
    }
    let mut buffer = [0i8; 512];
    // SAFETY: `reference` não é nula e, pelo contrato desta função, é válida; o tamanho passado é
    // o do buffer.
    let ok = unsafe {
        CFStringGetCString(
            reference,
            buffer.as_mut_ptr(),
            buffer.len().cast_signed() as CFIndex,
            kCFStringEncodingUTF8,
        )
    };
    // SAFETY: a posse veio de quem chamou, e nada usa `reference` depois daqui.
    unsafe { CFRelease(reference.cast()) };
    if ok == 0 {
        return String::new();
    }
    let bytes: Vec<u8> = buffer
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| c.cast_unsigned())
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}
