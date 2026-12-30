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

pub fn get_property<T>(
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
    if status == 0 {
        // SAFETY: com status 0 o HAL preencheu o valor, desde que `T` seja o tipo que o cabeçalho
        // da Apple dá para o seletor: quem chama responde por isso, e o tamanho devolvido não é
        // conferido aqui. Os tipos usados são números, ponteiros e structs de números, em que
        // qualquer combinação de bits é um valor válido.
        Ok(unsafe { value.assume_init() })
    } else {
        Err(status)
    }
}

pub fn set_property<T>(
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

pub fn get_property_array<T: Clone + Default>(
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

    let count = size as usize / size_of::<T>();
    let mut out = vec![T::default(); count];
    if count == 0 {
        return Ok(out);
    }

    // SAFETY: o HAL escreve no máximo `size` bytes. Quando `T` é o tipo do elemento da
    // propriedade, `size` é um número inteiro de elementos e `out` tem exatamente esse tamanho;
    // quem chama responde pelo `T`.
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
    if status == 0 { Ok(out) } else { Err(status) }
}

/// Lê uma propriedade `CFString` e a devolve como `String`, já liberando a referência.
pub fn get_string_property(
    object: AudioObjectID,
    address: &AudioObjectPropertyAddress,
) -> Result<String, OSStatus> {
    let reference = get_property::<CFStringRef>(object, address)?;
    // SAFETY: o HAL entrega a `CFString` já retida; a posse passa para `cf_string_into_owned`,
    // que faz o `CFRelease`.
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
