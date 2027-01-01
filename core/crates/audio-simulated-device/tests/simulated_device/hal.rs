//! O Core Audio do teste: as dez funções com que o core fala com um device, definidas neste binário.
//! O linker usa estas em vez das do sistema, e `isolation` confere que usou.
//!
//! O que o simulador copia do HAL de verdade:
//! - escrever o hog mode ignora o valor e alterna a posse (`AudioHardware.h`);
//! - com o hog tomado, a saída padrão do sistema aponta para outro device;
//! - o volume, o balanço, a fonte, a latência e a margem de segurança do device só existem no escopo de saída;
//! - ligar o device com um callback nulo dá certo e não chama ninguém (`AudioHardware.h`);
//! - parar o device espera o callback que estiver correndo.
//!
//! O que ele supõe: entre a ordem de parar e a parada, o device pede mais um bloco, que ninguém ouve. É o
//! pior caso da pausa, em que a música desse bloco se perderia.
//!
//! Na troca de modo tocando, o pior caso é outro, e daqui não se vê: o bloco soa e se repete, porque a
//! posição foi lida antes de parar. Ler a posição só depois da parada também não serve: sem o bloco que
//! ninguém ouviu, falta música. Nos dois casos serve o que a pausa faz: calar o callback, esperar o device
//! tocar o que recebeu e só então ler a posição.
//!
//! O que ele não imita: fora esse bloco, o callback só corre ao mesmo tempo que um comando em
//! `listen_during` e `listen_in_real_time`.

use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, PoisonError};

use coreaudio_sys::*;

use crate::device::{
    BAD_OBJECT, Device, Fault, Format, ILLEGAL_OPERATION, Request, Sample, Settings,
    UNKNOWN_PROPERTY,
};
use crate::mac::request_in_vain;

/// Uma chamada que mexe no device, na ordem em que chegou. O `Sample` é `None` num formato que
/// nenhum device daqui publica.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Write {
    TakeHog,
    ReleaseHog,
    Rate(f64),
    PhysicalFormat(Option<Sample>),
    CallbackFormat(Option<Sample>),
    Volume(f32),
    RegisterCallback,
    Start,
    Stop,
    DestroyCallback,
}

#[derive(Clone, Copy)]
pub(crate) struct Callback {
    device: AudioObjectID,
    pub(crate) io_proc: AudioDeviceIOProc,
    pub(crate) context: Pointer,
    running: bool,
    /// Já tocou e parou.
    stopped_before: bool,
}

/// Um ponteiro que o player entregou ao registrar um callback ou um listener.
#[derive(Clone, Copy)]
pub(crate) struct Pointer(pub(crate) *mut c_void);

// SAFETY: o ponteiro é um `Playback` ou um `WatchState`, os dois `Sync`, e só é usado enquanto o
// registro existe: o `HoggedDevice` mantém o `Playback` vivo até destruir o callback, e o core nunca
// libera o `WatchState`.
unsafe impl Send for Pointer {}

/// O Mac de um teste.
struct World {
    devices: Vec<Device>,
    callbacks: Vec<Callback>,
    writes: Vec<Write>,
    /// O que corre logo depois da próxima escrita igual a esta.
    after: Option<(Write, Action)>,
    /// O que corre quando o player reler o volume que acabou de escrever.
    on_volume_check: Option<Action>,
    /// O que corre logo depois da próxima leitura de uma destas propriedades de um device.
    after_read: Option<(&'static [u32], Action)>,
}

type Action = Box<dyn FnOnce() + Send>;

impl World {
    /// O device de id `object`, ou o dono do stream de id `object`.
    fn device(&mut self, object: AudioObjectID) -> Result<&mut Device, OSStatus> {
        self.devices
            .iter_mut()
            .find(|device| device.id == object || device.stream == object)
            .ok_or(BAD_OBJECT)
    }
}

struct Listener {
    object: AudioObjectID,
    selector: u32,
    notify: AudioObjectPropertyListenerProc,
    context: Pointer,
}

static WORLD: Mutex<Option<World>> = Mutex::new(None);

/// Fora do `World`: o core registra o listener da saída padrão uma vez por processo, e ele serve a
/// todos os testes que o dividirem.
static LISTENERS: Mutex<Vec<Listener>> = Mutex::new(Vec::new());

/// Segurado enquanto o callback corre.
static CYCLE: Mutex<()> = Mutex::new(());

pub(crate) fn cycle() -> MutexGuard<'static, ()> {
    CYCLE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn world() -> MutexGuard<'static, Option<World>> {
    WORLD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Troca os devices do Mac. O primeiro é a saída que o usuário escolheu.
pub(crate) fn install(devices: Vec<Device>) {
    *world() = Some(World {
        devices,
        callbacks: Vec::new(),
        writes: Vec::new(),
        after: None,
        on_volume_check: None,
        after_read: None,
    });
}

/// Corre `action` quando o player tomar o device: o arquivo da faixa já está aberto, e ninguém leu
/// música dele ainda.
pub(crate) fn when_hog_is_taken(action: impl FnOnce() + Send + 'static) {
    after(Write::TakeHog, action);
}

/// Corre `action` quando o player trocar o rate, que nos dois modos é parte da aquisição.
pub(crate) fn when_rate_is_changed(rate: f64, action: impl FnOnce() + Send + 'static) {
    after(Write::Rate(rate), action);
}

/// Corre `action` quando o player soltar o device: ao pular de faixa, o arquivo da nova já foi negociado,
/// e a partida ainda vai reabri-lo.
pub(crate) fn when_hog_is_released(action: impl FnOnce() + Send + 'static) {
    after(Write::ReleaseHog, action);
}

/// Corre `action` quando o player ligar o device, antes do primeiro bloco.
pub(crate) fn when_device_starts(action: impl FnOnce() + Send + 'static) {
    after(Write::Start, action);
}

/// Corre `action` quando o player destruir o callback, o último passo da soltura antes de devolver o device.
pub(crate) fn when_callback_is_destroyed(action: impl FnOnce() + Send + 'static) {
    after(Write::DestroyCallback, action);
}

fn after(write: Write, action: impl FnOnce() + Send + 'static) {
    let mut guard = world();
    let world = guard.as_mut().expect("o Mac simulado está instalado");
    world.after = Some((write, Box::new(action)));
}

/// Corre `action` quando o player conferir o volume que escreveu. Vem depois do pré-buffer e antes da
/// conferência do formato.
pub(crate) fn when_volume_is_checked(action: impl FnOnce() + Send + 'static) {
    let mut guard = world();
    let world = guard.as_mut().expect("o Mac simulado está instalado");
    world.on_volume_check = Some(Box::new(action));
}

/// Corre `action` quando o player acabar de perguntar se o device ainda serve: o formato físico é a última
/// leitura que ele faz para isso.
pub(crate) fn when_device_was_checked(action: impl FnOnce() + Send + 'static) {
    after_read(&[kAudioStreamPropertyPhysicalFormat], action);
}

/// Corre `action` com o volume da partida já decidido e a música ainda por preparar: é quando o player lê a
/// latência.
pub(crate) fn when_volume_is_settled(action: impl FnOnce() + Send + 'static) {
    after_read(&[kAudioDevicePropertyLatency], action);
}

/// O device perde um rate logo depois de dizer quantos bytes a lista deles tem.
pub(crate) fn forget_a_rate_after_the_size() {
    after_read(&[kAudioDevicePropertyAvailableNominalSampleRates], || {
        let mut guard = world();
        let world = guard.as_mut().expect("o Mac simulado está instalado");
        world.devices[0].forget_last_rate();
    });
}

/// Corre `action` quando o player perguntar de quem é o device.
pub(crate) fn when_owner_is_read(action: impl FnOnce() + Send + 'static) {
    after_read(&[kAudioDevicePropertyHogMode], action);
}

/// Corre `action` entre as duas perguntas que decidem a volta: de quem é o device e se ele está vivo.
pub(crate) fn between_owner_and_life(action: impl FnOnce() + Send + 'static) {
    let either = &[
        kAudioDevicePropertyHogMode,
        kAudioDevicePropertyDeviceIsAlive,
    ];
    after_read(either, action);
}

fn after_read(selectors: &'static [u32], action: impl FnOnce() + Send + 'static) {
    let mut guard = world();
    let world = guard.as_mut().expect("o Mac simulado está instalado");
    world.after_read = Some((selectors, Box::new(action)));
}

/// O ouvinte tira o device da tomada. O hog e os callbacks dele se perdem.
pub(crate) fn unplug() {
    lose_hog();
    let mut guard = world();
    let world = guard.as_mut().expect("o Mac simulado está instalado");
    let device = &mut world.devices[0];
    device.alive = false;
    let gone = device.id;
    world.callbacks.retain(|callback| callback.device != gone);
}

/// O mesmo device de volta, como estava.
pub(crate) fn plug_back() {
    turn(&[], |device| device.alive = true);
}

/// O ouvinte escolhe outra saída. Daqui em diante, o device do ouvinte é `device`.
pub(crate) fn switch_output_to(device: Device) {
    let mut guard = world();
    let world = guard.as_mut().expect("o Mac simulado está instalado");
    world.devices.insert(0, device);
}

/// Ele volta à saída de antes, que ficou como estava.
pub(crate) fn switch_output_back() {
    let mut guard = world();
    let world = guard.as_mut().expect("o Mac simulado está instalado");
    world.devices.remove(0);
}

/// O volume do device do ouvinte deixa de responder desta forma, ou volta a responder.
pub(crate) fn lose_volume(fault: Fault) {
    turn(&[], |device| device.develop(fault));
}

pub(crate) fn recover_volume(fault: Fault) {
    turn(&[], |device| device.recover_from(fault));
}

/// Corre `command` com o device do ouvinte sem responder a nada. Ele volta como estava, ainda de quem era.
pub(crate) fn while_not_answering(command: impl FnOnce()) {
    turn(&[], |device| device.alive = false);
    command();
    plug_back();
}

/// O device do ouvinte deixa de dizer quem é o dono dele.
pub(crate) fn hide_hog_owner() {
    turn(&[], |device| device.develop(Fault::HogUnreadable));
}

/// Ele volta a dizer.
pub(crate) fn show_hog_owner() {
    turn(&[], |device| device.recover_from(Fault::HogUnreadable));
}

/// O device do ouvinte deixa de ter dono, como num reinício do `coreaudiod`.
pub(crate) fn lose_hog() {
    let mut guard = world();
    let world = guard.as_mut().expect("o Mac simulado está instalado");
    let device = &mut world.devices[0];
    let settings = Settings {
        hogged: false,
        ..device.settled()
    };
    device.adjust_by_hand(settings);
}

/// O device do ouvinte passa a entregar ao callback neste formato.
pub(crate) fn change_callback_format(format: Format) {
    let mut guard = world();
    let world = guard.as_mut().expect("o Mac simulado está instalado");
    let device = world.devices[0].clone();
    world.devices[0] = device.with_surprise_format(format);
}

/// Sem um Mac instalado, toda chamada ao HAL é recusada.
pub(crate) fn uninstall() {
    // Cai já sem a trava: o gancho que nunca correu pode ser o último dono do player, e soltar o device a pede.
    let world = world().take();
    drop(world);
}

fn inspect<T>(look: impl FnOnce(&World) -> T) -> T {
    let guard = world();
    look(guard.as_ref().expect("o Mac simulado está instalado"))
}

/// Outro app toma o hog do device que o usuário escolheu, e o HAL avisa.
pub(crate) fn take_by_other_app() {
    turn(&[kAudioDevicePropertyHogMode], |device| {
        device.other_app = true;
    });
}

/// O outro app solta o device, e ele volta a ser a saída padrão. O hog que o player tinha antes não volta.
pub(crate) fn give_back_by_other_app() {
    {
        let mut guard = world();
        let world = guard.as_mut().expect("o Mac simulado está instalado");
        world.devices[0].other_app = false;
    }
    lose_hog();
}

/// Outro app escolhe o rate, e o device o assume na hora.
pub(crate) fn change_rate_by_other_app(rate: f64) {
    adjust_by_hand(Settings { rate, ..settings() });
}

/// O mesmo, e o HAL avisa.
pub(crate) fn announce_rate_by_other_app(rate: f64) {
    let settings = Settings { rate, ..settings() };
    turn(&[kAudioDevicePropertyNominalSampleRate], |device| {
        device.adjust_by_hand(settings);
    });
}

/// O ouvinte liga outra saída, que vira a padrão, e o HAL avisa.
pub(crate) fn plug_in(device: Device) {
    switch_output_to(device);
    notify_default_output();
}

/// O usuário deixa o device dele assim, na Configuração de Áudio e MIDI.
pub(crate) fn adjust_by_hand(settings: Settings) {
    let mut guard = world();
    let world = guard.as_mut().expect("o Mac simulado está instalado");
    world.devices[0].adjust_by_hand(settings);
}

/// O ouvinte mexe no volume do device dele por fora do player, e o HAL avisa.
pub(crate) fn turn_volume(volume: f32, muted: bool) {
    turn(
        &[kAudioDevicePropertyVolumeScalar, kAudioDevicePropertyMute],
        |device| device.turn_volume(volume, muted),
    );
}

/// O mesmo com o balanço, nos Ajustes do Sistema.
pub(crate) fn turn_balance(balance: f32) {
    turn(&[kAudioDevicePropertyStereoPan], |device| {
        device.balance = Some(balance);
    });
}

/// O mudo do device dele para de responder, e o HAL avisa que algo mudou nele.
pub(crate) fn hide_mute() {
    turn(&[kAudioDevicePropertyMute], |device| {
        device.develop(Fault::MuteUnreadable);
    });
}

/// Corre `command` com o device respondendo `noErr` ao volume sem mudá-lo.
pub(crate) fn while_ignoring_volume(command: impl FnOnce()) {
    turn(&[], |device| device.develop(Fault::VolumeIgnored));
    command();
    turn(&[], |device| device.recover_from(Fault::VolumeIgnored));
}

fn turn(selectors: &[u32], change: impl FnOnce(&mut Device)) {
    let device = {
        let mut guard = world();
        let world = guard.as_mut().expect("o Mac simulado está instalado");
        change(&mut world.devices[0]);
        world.devices[0].id
    };
    for &selector in selectors {
        notify(
            device,
            AudioObjectPropertyAddress {
                mSelector: selector,
                mScope: kAudioObjectPropertyScopeOutput,
                mElement: kAudioObjectPropertyElementMain,
            },
        );
    }
}

/// Como está o device que o usuário escolheu.
pub(crate) fn settings() -> Settings {
    inspect(|world| world.devices[0].settled())
}

pub(crate) fn callback_format_reads() -> u32 {
    inspect(|world| world.devices[0].callback_format_reads)
}

pub(crate) fn writes() -> Vec<Write> {
    inspect(|world| world.writes.clone())
}

/// Quantas vezes o device já parou.
pub(crate) fn stops() -> usize {
    let mut stops = 0;
    for write in writes() {
        if write == Write::Stop {
            stops += 1;
        }
    }
    stops
}

pub(crate) fn registered_callbacks() -> usize {
    inspect(|world| world.callbacks.len())
}

/// Um callback registrado e o que o device dele diz agora.
pub(crate) struct Registration {
    pub(crate) callback: Callback,
    pub(crate) format: Format,
    /// Os frames que o device guarda sem ter tocado.
    pub(crate) in_flight: u32,
}

/// `None` com tudo parado.
pub(crate) fn running_callback() -> Option<Registration> {
    find_callback(true)
}

/// O callback que a pausa deixa registrado, com o device parado.
pub(crate) fn stopped_callback() -> Option<Registration> {
    find_callback(false)
}

fn find_callback(running: bool) -> Option<Registration> {
    inspect(|world| {
        let mut found = None;
        for callback in &world.callbacks {
            if callback.running != running {
                continue;
            }
            assert!(found.is_none(), "dois callbacks ao mesmo tempo");
            for device in &world.devices {
                if device.id == callback.device {
                    found = Some(Registration {
                        callback: *callback,
                        format: device.format_for_callback(),
                        in_flight: device.in_flight(),
                    });
                }
            }
        }
        found
    })
}

fn read(object: AudioObjectID, selector: u32) -> Result<Vec<u8>, OSStatus> {
    let mut guard = world();
    let world = guard.as_mut().ok_or(BAD_OBJECT)?;
    if object != kAudioObjectSystemObject {
        let read = world.device(object)?.read(object, selector);
        if selector == kAudioDevicePropertyVolumeScalar
            && let Some(Write::Volume(_)) = world.writes.last()
            && let Some(action) = world.on_volume_check.take()
        {
            drop(guard);
            action();
            return read;
        }
        if let Some((_, action)) = world
            .after_read
            .take_if(|(wanted, _)| wanted.contains(&selector))
        {
            drop(guard);
            action();
        }
        return read;
    }
    #[expect(
        non_upper_case_globals,
        reason = "os nomes são os do cabeçalho da Apple"
    )]
    match selector {
        kAudioHardwarePropertyDefaultOutputDevice => {
            let free = world.devices.iter().find(|device| !device.is_taken());
            let output = free.map_or(kAudioObjectUnknown, |free| free.id);
            Ok(output.to_ne_bytes().to_vec())
        }
        kAudioHardwarePropertyDevices => {
            let mut out = Vec::new();
            for device in &world.devices {
                out.extend(device.id.to_ne_bytes());
            }
            Ok(out)
        }
        _ => Err(UNKNOWN_PROPERTY),
    }
}

fn publishes(object: AudioObjectID, selector: u32) -> bool {
    if object == kAudioObjectSystemObject {
        return read(object, selector).is_ok();
    }
    let mut guard = world();
    let Some(world) = guard.as_mut() else {
        return false;
    };
    match world.device(object) {
        Ok(device) => device.publishes(object, selector),
        Err(_) => false,
    }
}

fn write(object: AudioObjectID, request: &Request) -> Result<(), OSStatus> {
    let mut guard = world();
    let world = guard.as_mut().ok_or(BAD_OBJECT)?;
    let device = world.device(object)?;
    let logged = match request {
        Request::Hog if device.settled().hogged => Write::ReleaseHog,
        Request::Hog => Write::TakeHog,
        Request::Rate(rate) => Write::Rate(*rate),
        Request::PhysicalFormat(format) => Write::PhysicalFormat(Sample::of(format)),
        Request::CallbackFormat(format) => Write::CallbackFormat(Sample::of(format)),
        Request::Volume(scalar) => Write::Volume(*scalar),
    };
    let result = device.write(request);
    world.writes.push(logged);
    if let Some((_, action)) = world.after.take_if(|(write, _)| *write == logged) {
        drop(guard);
        action();
    }
    result
}

/// O HAL avisa de uma thread dele. Aqui o aviso sai na própria chamada, para já ter chegado quando a
/// escrita volta e nenhum teste precisar esperar por ele.
fn notify(object: AudioObjectID, address: AudioObjectPropertyAddress) {
    let mut targets = Vec::new();
    for listener in LISTENERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
    {
        if listener.object == object && listener.selector == address.mSelector {
            targets.push((listener.notify, listener.context));
        }
    }
    for (listener, context) in targets {
        let Some(listener) = listener else { continue };
        // SAFETY: a função e o contexto foram registrados juntos, e o core mantém o contexto vivo
        // para sempre. `address` vive até a chamada voltar.
        unsafe { listener(object, 1, &raw const address, context.0) };
    }
}

/// Tomar ou soltar o hog faz o macOS trocar a saída padrão.
fn notify_default_output() {
    notify(
        kAudioObjectSystemObject,
        AudioObjectPropertyAddress {
            mSelector: kAudioHardwarePropertyDefaultOutputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        },
    );
}

fn status_of(result: Result<(), OSStatus>) -> OSStatus {
    match result {
        Ok(()) => 0,
        Err(status) => status,
    }
}

/// Anota `logged` e entrega a `change` o device e os callbacks registrados.
fn change_callbacks(
    device: AudioObjectID,
    logged: Write,
    change: impl FnOnce(&Device, &mut Vec<Callback>) -> Result<(), OSStatus>,
) -> OSStatus {
    let mut guard = world();
    let Some(World {
        devices,
        callbacks,
        writes,
        after,
        on_volume_check: _,
        after_read: _,
    }) = guard.as_mut()
    else {
        return BAD_OBJECT;
    };
    let known = devices.iter().find(|known| known.id == device);
    let Some(device) = known.filter(|known| known.alive) else {
        return BAD_OBJECT;
    };
    writes.push(logged);
    let status = status_of(change(device, callbacks));
    if let Some((_, action)) = after.take_if(|(write, _)| *write == logged) {
        drop(guard);
        action();
    }
    status
}

/// O callback registrado em `device` com este id, que é a própria função.
fn registered(
    callbacks: &mut [Callback],
    device: AudioObjectID,
    id: AudioDeviceIOProcID,
) -> Result<&mut Callback, OSStatus> {
    let same = |known: AudioDeviceIOProc| match (known, id) {
        (Some(known), Some(id)) => std::ptr::fn_addr_eq(known, id),
        (Some(_) | None, None) | (None, Some(_)) => false,
    };
    callbacks
        .iter_mut()
        .find(|callback| callback.device == device && same(callback.io_proc))
        .ok_or(ILLEGAL_OPERATION)
}

fn is_device(object: AudioObjectID) -> bool {
    let guard = world();
    let devices = guard.as_ref().map_or(&[][..], |world| &world.devices);
    devices.iter().any(|device| device.id == object)
}

fn has_fault(object: AudioObjectID, fault: Fault) -> bool {
    let guard = world();
    let devices = guard.as_ref().map_or(&[][..], |world| &world.devices);
    for device in devices {
        if device.id == object {
            return device.has(fault);
        }
    }
    false
}

/// O seletor pedido, se o HAL o conhecer em `object` naquele escopo e naquele elemento.
///
/// # Safety
///
/// `address` tem de ser válido até a chamada voltar.
unsafe fn selector_at(
    object: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
) -> Result<u32, OSStatus> {
    const RIGHT: u32 = 2;
    // SAFETY: é o contrato desta função.
    let AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: element,
    } = unsafe { *address };
    // De tudo o que o player lê, só o volume e o mudo podem ser de cada canal.
    let is_volume = selector == kAudioDevicePropertyVolumeScalar;
    let is_mute = selector == kAudioDevicePropertyMute;
    let only_per_channel = is_volume && has_fault(object, Fault::VolumePerChannel)
        || is_mute && has_fault(object, Fault::MutePerChannel);
    let also_per_channel = is_volume
        && (has_fault(object, Fault::VolumeAlsoPerChannel)
            || element == RIGHT && has_fault(object, Fault::VolumeAlsoOnTheRight));
    let known = if element == kAudioObjectPropertyElementMain {
        !only_per_channel
    } else {
        only_per_channel || also_per_channel
    };
    if !known {
        return Err(UNKNOWN_PROPERTY);
    }
    let output_only = [
        kAudioDevicePropertyDataSource,
        kAudioDevicePropertyStereoPan,
        kAudioDevicePropertyVolumeScalar,
        kAudioDevicePropertyVolumeDecibels,
        kAudioDevicePropertyMute,
        kAudioDevicePropertySafetyOffset,
        kAudioDevicePropertyLatency,
    ];
    // O stream tem a própria latência, com o mesmo seletor e em qualquer escopo.
    if output_only.contains(&selector)
        && scope != kAudioObjectPropertyScopeOutput
        && is_device(object)
    {
        return Err(UNKNOWN_PROPERTY);
    }
    Ok(selector)
}

/// O valor escrito, se o tamanho for o do tipo que a propriedade pede.
///
/// # Safety
///
/// `data` tem de apontar para `size` bytes de um `T`, válidos até a chamada voltar.
unsafe fn written<T: Copy>(data: *const c_void, size: UInt32) -> Result<T, OSStatus> {
    if size as usize != size_of::<T>() {
        return Err(kAudioHardwareBadPropertySizeError.cast_signed());
    }
    // SAFETY: é o contrato desta função, com o tamanho já conferido.
    Ok(unsafe { *data.cast::<T>() })
}

// As dez funções do CoreAudio.framework. O contrato de cada uma é o do cabeçalho da Apple: quem
// chama entrega ponteiros válidos até a chamada voltar.

#[unsafe(no_mangle)]
unsafe extern "C" fn AudioObjectHasProperty(
    object: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
) -> Boolean {
    // SAFETY: `address` é válido até a chamada voltar.
    match unsafe { selector_at(object, address) } {
        Ok(selector) => Boolean::from(publishes(object, selector)),
        Err(_) => 0,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn AudioObjectIsPropertySettable(
    object: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    settable: *mut Boolean,
) -> OSStatus {
    // SAFETY: `address` é válido até a chamada voltar.
    let selector = match unsafe { selector_at(object, address) } {
        Ok(selector) if publishes(object, selector) => selector,
        Ok(_) => return UNKNOWN_PROPERTY,
        Err(status) => return status,
    };
    let allowed = inspect(|world| {
        let device = world.devices.iter().find(|device| device.id == object);
        device.is_none_or(|device| device.lets_write(selector))
    });
    // SAFETY: `settable` é válido até a chamada voltar.
    unsafe { *settable = Boolean::from(allowed) };
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn AudioObjectGetPropertyDataSize(
    object: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    _qualifier_size: UInt32,
    _qualifier: *const c_void,
    size: *mut UInt32,
) -> OSStatus {
    // SAFETY: `address` é válido até a chamada voltar.
    let selector = unsafe { selector_at(object, address) };
    match selector.and_then(|selector| read(object, selector)) {
        Ok(bytes) => {
            let length = u32::try_from(bytes.len()).expect("uma propriedade tem poucos bytes");
            // SAFETY: `size` é válido até a chamada voltar.
            unsafe { *size = length };
            0
        }
        Err(status) => status,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn AudioObjectGetPropertyData(
    object: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    _qualifier_size: UInt32,
    _qualifier: *const c_void,
    size: *mut UInt32,
    data: *mut c_void,
) -> OSStatus {
    // SAFETY: `address` é válido até a chamada voltar.
    let selector = unsafe { selector_at(object, address) };
    match selector.and_then(|selector| read(object, selector)) {
        Ok(bytes) => {
            let length = u32::try_from(bytes.len()).expect("uma propriedade tem poucos bytes");
            // SAFETY: `size` diz quantos bytes cabem em `data`, e a cópia para no menor dos dois.
            unsafe {
                *size = length.min(*size);
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), *size as usize);
            }
            0
        }
        Err(status) => status,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn AudioObjectSetPropertyData(
    object: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    _qualifier_size: UInt32,
    _qualifier: *const c_void,
    size: UInt32,
    data: *const c_void,
) -> OSStatus {
    #[expect(
        non_upper_case_globals,
        reason = "os nomes são os do cabeçalho da Apple"
    )]
    // SAFETY: `address` é válido até a chamada voltar, e `data` aponta para `size` bytes do tipo que o
    // cabeçalho da Apple dá a cada seletor.
    let request = unsafe {
        selector_at(object, address).and_then(|selector| match selector {
            kAudioDevicePropertyHogMode => written::<pid_t>(data, size).map(|_| Request::Hog),
            kAudioDevicePropertyNominalSampleRate => written(data, size).map(Request::Rate),
            kAudioStreamPropertyPhysicalFormat => written(data, size).map(Request::PhysicalFormat),
            kAudioStreamPropertyVirtualFormat => written(data, size).map(Request::CallbackFormat),
            kAudioDevicePropertyVolumeScalar => written(data, size).map(Request::Volume),
            _ => Err(UNKNOWN_PROPERTY),
        })
    };
    let result = request.and_then(|request| write(object, &request));
    if result.is_ok() {
        // SAFETY: `address` é válido até a chamada voltar.
        let address = unsafe { *address };
        notify(object, address);
        if address.mSelector == kAudioDevicePropertyHogMode {
            notify_default_output();
        }
    }
    status_of(result)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn AudioObjectAddPropertyListener(
    object: AudioObjectID,
    address: *const AudioObjectPropertyAddress,
    listener: AudioObjectPropertyListenerProc,
    context: *mut c_void,
) -> OSStatus {
    // SAFETY: `address` é válido até a chamada voltar.
    let selector = match unsafe { selector_at(object, address) } {
        Ok(_) if has_fault(object, Fault::ListenersRefused) => return ILLEGAL_OPERATION,
        Ok(selector) => selector,
        Err(status) => return status,
    };
    LISTENERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Listener {
            object,
            selector,
            notify: listener,
            context: Pointer(context),
        });
    0
}

/// O id devolvido é a própria função, como na API antiga do HAL. Por isso cada device aceita um
/// registro por vez: um segundo é defeito do player, e a partida falha.
#[unsafe(no_mangle)]
unsafe extern "C" fn AudioDeviceCreateIOProcID(
    device: AudioObjectID,
    io_proc: AudioDeviceIOProc,
    context: *mut c_void,
    id: *mut AudioDeviceIOProcID,
) -> OSStatus {
    let new = Callback {
        device,
        io_proc,
        context: Pointer(context),
        running: false,
        stopped_before: false,
    };
    let status = change_callbacks(device, Write::RegisterCallback, |target, callbacks| {
        let occupied = callbacks
            .iter()
            .any(|callback| callback.device == target.id);
        if occupied || target.has(Fault::CallbackRefused) {
            return Err(ILLEGAL_OPERATION);
        }
        callbacks.push(new);
        Ok(())
    });
    if status == 0 {
        // SAFETY: `id` é válido até a chamada voltar.
        unsafe { *id = io_proc };
    }
    status
}

#[unsafe(no_mangle)]
extern "C" fn AudioDeviceDestroyIOProcID(
    device: AudioObjectID,
    id: AudioDeviceIOProcID,
) -> OSStatus {
    change_callbacks(device, Write::DestroyCallback, |target, callbacks| {
        registered(callbacks, target.id, id)?;
        if target.has(Fault::DestroyRefused) {
            return Err(ILLEGAL_OPERATION);
        }
        callbacks.retain(|callback| callback.device != target.id);
        Ok(())
    })
}

#[unsafe(no_mangle)]
extern "C" fn AudioDeviceStart(device: AudioObjectID, id: AudioDeviceIOProcID) -> OSStatus {
    change_callbacks(device, Write::Start, |target, callbacks| {
        if id.is_none() {
            return Ok(());
        }
        let callback = registered(callbacks, target.id, id)?;
        let restart_refused = callback.stopped_before && target.has(Fault::RestartRefused);
        if restart_refused || target.has(Fault::StartRefused) {
            return Err(ILLEGAL_OPERATION);
        }
        callback.running = true;
        Ok(())
    })
}

#[unsafe(no_mangle)]
extern "C" fn AudioDeviceStop(device: AudioObjectID, id: AudioDeviceIOProcID) -> OSStatus {
    let _cycle = cycle();
    if is_device(device)
        && let Some(running) = running_callback()
        && running.callback.device == device
    {
        request_in_vain(&running);
    }
    change_callbacks(device, Write::Stop, |target, callbacks| {
        if id.is_none() {
            return Ok(());
        }
        let callback = registered(callbacks, target.id, id)?;
        if target.has(Fault::StopRefused) {
            return Err(ILLEGAL_OPERATION);
        }
        callback.running = false;
        callback.stopped_before = true;
        Ok(())
    })
}
