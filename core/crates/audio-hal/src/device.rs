//! O device de saída que o player segura: o que ele guarda, o IOProc e as esperas pelo que o HAL assume depois do
//! set. A consulta, a aquisição, o volume, a restauração e a saída padrão têm arquivo próprio.

use coreaudio_sys::*;

use crate::ffi::{get_property, has_property, os_status_text, property_address};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::device_watch::{WatchState, Watched};
use crate::playback::{Playback, PlaybackReader, io_proc};
use audio_domain::recovery::{Baseline, PhysicalFormat, SharedBaseline};

mod acquisition;
mod default_output;
mod query;
mod restoration;
mod volume;

pub use default_output::{
    DEFAULT_OUTPUT_RETURN_LIMIT, query_default_output_device, settled_default_output,
    wait_for_default_output,
};
use query::physical_format;
pub use query::{
    OutputDevice, hog_owner, live_signals, output_kind, process_name, query_output_device,
    without_mixing_flag,
};
pub use restoration::{Unrestored, restore_shared_rate};
pub use volume::{
    PendingVolume, has_adjustable_volume, has_level_control, has_level_per_channel,
    has_mute_control, has_volume_control, live_balance, live_decibels, live_volume,
};

const SCOPE_GLOBAL: u32 = kAudioObjectPropertyScopeGlobal;
const SCOPE_OUTPUT: u32 = kAudioObjectPropertyScopeOutput;

fn same_rate(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.5
}

/// O device saiu do sistema: insistir numa escrita ou numa espera só gasta o teto inteiro.
fn device_gone(status: OSStatus) -> bool {
    status == kAudioHardwareBadObjectError.cast_signed()
        || status == kAudioHardwareBadDeviceError.cast_signed()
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

    /// Registra o callback, que passa a ser quem lê a música, e abre o fluxo. Só uma vez: um segundo registro
    /// soltaria o `Playback` do primeiro, com o callback dele ainda vivo. Para religar, `resume`.
    pub fn start(&mut self, reader: PlaybackReader) -> Result<(), String> {
        if self.proc_id.is_some() {
            return Err("este device já tem um callback registrado".to_string());
        }
        let playback = reader.into_callback();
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
    use crate::ffi::set_property;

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
