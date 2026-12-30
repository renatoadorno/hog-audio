//! A casca imperativa da máquina de estados: aqui moram os efeitos sobre o hardware, o
//! arquivo e as threads. As regras de qual transição é permitida ficam em `transitions`,
//! puras e testáveis sem nada disso.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::thread::JoinHandle;
use std::time::Instant;

use audio_domain::tuning::curve::Curve;
use audio_domain::tuning::design::{DEFAULT_TAPS, design};
use audio_domain::tuning::process::Processor;
use audio_domain::tuning::quantize::{OutputFormat, Quantizer};

use crate::timings::{Phase, PhaseTimings, TimingLog};
use audio_domain::bit_perfect::{SoundPath, VolumeLevel, is_full};
use audio_domain::format::{self, Decision, FileFormat, Route, SampleRateRange};
use audio_domain::output_mode::OutputMode;
use audio_domain::queue::TrackFailure;
use audio_domain::recovery::{LiveSignals, Problem, describe, shared_verdict, verdict};
use audio_domain::requested_volume::{
    self, RequestedVolume, Target, VolumeAccess, VolumeAnswer, VolumePlan, may_adopt,
};
use audio_domain::status::SharedStatus;
use audio_domain::transitions::{Command, PlayerState, next_state};
use audio_domain::volume::{VolumeRequest, VolumeUnit, apply_ceiling};
use audio_hal::device::{
    HoggedDevice, OutputDevice, PendingVolume, Unrestored, has_adjustable_volume,
    has_level_control, has_level_per_channel, has_mute_control, has_volume_control, live_balance,
    live_decibels, live_signals, live_volume, process_name, query_default_output_device,
    without_mixing_flag,
};
use audio_hal::device_watch::{WatchState, Watched, is_alive};
use audio_hal::ffi::{AudioObjectID, AudioStreamBasicDescription};
use audio_hal::playback::Playback;
use audio_hal::source::{AudioSource, fits_in_track};

mod shared;
mod switch;
use shared::SharedSession;

/// O mesmo padrão da CLI: sem `--volume` explícito, o device é baixado para no máximo isto.
pub const DEFAULT_CEILING: f64 = 0.5;

/// Tocando, o IOProc soma frames a cada chamada, mesmo em underrun. Parados por mais que
/// isto, ele não está sendo chamado: é a perda que chega sem notificação.
const STALL_LIMIT: std::time::Duration = std::time::Duration::from_millis(500);

/// A mesma tolerância da confirmação de escrita em `device.rs`: abaixo disto, é o volume que o
/// próprio engine aplicou.
const VOLUME_TOLERANCE: f32 = 0.005;

/// Sem listeners, o intervalo entre conferências ao vivo do device no poll.
const LIVE_CHECK_WITHOUT_WATCH: std::time::Duration = std::time::Duration::from_secs(1);

/// O que a interface precisa saber sobre a faixa carregada.
#[derive(Clone, Debug)]
pub struct LoadedTrack {
    pub sample_rate: f64,
    /// `None` na faixa com perda, que não tem profundidade de bits.
    pub bit_depth: Option<u32>,
    /// Só na faixa com perda: o bitrate médio que o arquivo publica.
    pub bitrate_kbps: Option<u32>,
    pub channels: u32,
    pub codec: String,
    pub device_name: String,
    pub total_seconds: f64,
}

/// O que a aplicação de volume de fato fez, para quem quiser relatar.
#[derive(Clone, Debug)]
pub struct VolumeOutcome {
    pub scalar: f32,
    pub decibels: f64,
    pub previous_scalar: f32, // negativo quando o device não expõe volume
    pub lowered_by_ceiling: bool,
    // O teto é rede de proteção, não garantia: quando baixar por ele falha, a reprodução
    // segue (ao contrário de um pedido explícito falhar), mas o motivo não pode se perder —
    // sem este campo ele virava indistinguível de "já estava abaixo do teto".
    pub warning: Option<String>,
}

/// Diagnóstico de linha de comando sobre o device consultado e o que foi negociado com ele.
/// Não é o tipo de fronteira da interface gráfica — `LoadedTrack` é esse; isto é ferramenta
/// de `--info` e do relatório da partida, e não deveria enxugar `LoadedTrack` para caber.
#[derive(Debug)]
pub struct DeviceReport {
    pub nominal_rate: f64,
    pub supported_rates: Vec<SampleRateRange>,
    pub physical_formats: Vec<AudioStreamBasicDescription>,
    pub volume: f32, // negativo quando o device não expõe volume
    /// O formato físico escolhido, no rate da faixa.
    pub negotiated: AudioStreamBasicDescription,
    pub duplicate_mono_to_stereo: bool,
}

/// Origem de uma falha de `play`: transição inválida, problema da faixa/decodificador ou falha
/// ao tomar/reconfigurar o hardware. A CLI achata as três em `String`, mas a fronteira uniffi
/// usa a distinção para decidir se o auto-avanço deve marcar e pular uma faixa.
#[derive(Debug)]
pub enum PlayFailure {
    State(String),
    Track(String),
    Device(String),
}

impl PlayFailure {
    fn into_message(self) -> String {
        match self {
            PlayFailure::State(message)
            | PlayFailure::Track(message)
            | PlayFailure::Device(message) => message,
        }
    }

    /// A mesma origem, com o texto que `change` devolver.
    fn map_message(self, change: impl FnOnce(String) -> String) -> Self {
        match self {
            PlayFailure::State(message) => PlayFailure::State(change(message)),
            PlayFailure::Track(message) => PlayFailure::Track(change(message)),
            PlayFailure::Device(message) => PlayFailure::Device(change(message)),
        }
    }
}

#[derive(Debug)]
pub enum LoadFailure {
    Track(String),
    Device(String),
    /// O device retido se perdeu. A faixa pedida ficou carregada no lugar da anterior, sem
    /// device; quem chama aponta a fila para ela.
    DeviceLost(String),
}

impl LoadFailure {
    fn into_message(self) -> String {
        match self {
            LoadFailure::Track(message)
            | LoadFailure::Device(message)
            | LoadFailure::DeviceLost(message) => message,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueEntry {
    pub id: u64,
    pub path: String,
    pub failure: Option<TrackFailure>,
}

/// De onde vêm os sinais ao vivo do device. Existe para os testes simularem a perda sem
/// hardware; em produção é sempre o HAL.
pub(crate) trait DeviceProbe: Send + Sync {
    fn signals(&self, device: AudioObjectID, stream: AudioObjectID) -> LiveSignals;
    /// Volume e mudo do device agora; `None` onde não há o controle ou a leitura falhou.
    fn volume(&self, device: AudioObjectID) -> (Option<f32>, Option<bool>);
    /// A saída padrão depois de assentar, descrita. `None` se ela não assentou ou sumiu antes
    /// da descrição. Com `returning_to`, espera antes o macOS devolvê-la a esse device, que
    /// acabou de ter o hog solto.
    fn default_output(&self, returning_to: Option<AudioObjectID>) -> Option<OutputDevice>;
    /// Os listeners da saída padrão. Sem eles, o compartilhado não a segue.
    fn default_output_watch(&self) -> Option<Arc<WatchState>>;
}

struct HalProbe;

impl DeviceProbe for HalProbe {
    fn signals(&self, device: AudioObjectID, stream: AudioObjectID) -> LiveSignals {
        live_signals(device, stream)
    }

    fn volume(&self, device: AudioObjectID) -> (Option<f32>, Option<bool>) {
        live_volume(device)
    }

    fn default_output(&self, returning_to: Option<AudioObjectID>) -> Option<OutputDevice> {
        let watch = self.default_output_watch();
        if let Some(device) = returning_to {
            // Se ela não voltar no prazo, fica a que o usuário escolheu.
            audio_hal::device::wait_for_default_output(
                device,
                watch.as_deref(),
                audio_hal::device::DEFAULT_OUTPUT_RETURN_LIMIT,
            );
        }
        let id = audio_hal::device::settled_default_output(watch.as_deref())?;
        audio_hal::device::query_output_device(id).ok()
    }

    fn default_output_watch(&self) -> Option<Arc<WatchState>> {
        audio_hal::device_watch::default_output_watch().ok()
    }
}

#[expect(missing_debug_implementations, reason = "nada imprime o engine")]
pub struct Engine {
    status: Arc<SharedStatus>,
    inner: Mutex<EngineInner>,
    timings: TimingLog,
    probe: Box<dyn DeviceProbe>,
    /// Registrado na criação e permanente. No exclusivo o aviso é ignorado: é o próprio hog que
    /// faz o macOS trocar a saída padrão.
    default_watch: Option<Arc<WatchState>>,
}

struct EngineInner {
    state: PlayerState,
    path: Option<String>,
    source: Option<AudioSource>,
    device: Option<OutputDevice>,
    decision: Option<Decision>,
    /// A faixa como estava no disco na última negociação, a da carga ou a da partida. `None` se ela ainda
    /// não foi negociada.
    track: Option<LoadedTrack>,
    client: Option<AudioStreamBasicDescription>,
    hogged: Option<HoggedDevice>,
    /// Os devices que ficaram noutro formato, para o `shutdown` não dizer que deu certo.
    unrestored: Vec<Unrestored>,
    /// Os devices que não disseram o dono na volta e podem ainda ser do player.
    owner_unknown: Vec<HoggedDevice>,
    playback: Option<Arc<Playback>>,
    producer: Option<Producer>,
    volume: Option<RequestedVolume>,
    /// O volume que se ouvia no exclusivo, um por device, quando soltá-lo devolveu um mais alto: era o teto que o
    /// segurava.
    held_by_ceiling: Vec<RequestedVolume>,
    tuning: Option<Curve>,
    /// O frame do arquivo em que o próximo Play a partir de Loaded começa, ou o de quem ficou
    /// pausado sem device.
    start_frame: u64,
    /// O frame do arquivo em que a reprodução atual começou.
    origin_frame: u64,
    /// O modo escolhido; o que está em vigor é o do device retido.
    mode: OutputMode,
    /// O rate de antes do player, guardado na primeira aquisição no compartilhado. Atravessa as
    /// faixas, para a soltura final devolver o rate de antes de tudo.
    shared_session: Option<SharedSession>,
    /// No compartilhado, outro app trocou o rate e o player pausou: o aviso já saiu, e o
    /// próximo Play impõe o rate de novo.
    rate_changed_outside: bool,
    ceiling: f64,
    volume_outcome: Option<VolumeOutcome>,
    queue: Vec<QueueEntry>,
    /// O id da próxima entrada. Só cresce: um id nunca volta, nem depois de limpar a fila.
    next_queue_id: u64,
    current_index: Option<usize>,
    /// A entrada da faixa carregada. O índice não serve para achá-la: numa remoção ele já aponta para
    /// outra enquanto a antiga ainda toca. `None` fora da fila, como na CLI.
    loaded_entry: Option<u64>,
    /// Os listeners do device retido e a geração do device já examinada pelo poll.
    watch: Option<Arc<WatchState>>,
    watch_seen: u64,
    /// As gerações de volume e mudo já examinadas pelo poll.
    volume_seen: u64,
    /// Os frames do IOProc na última vez que andaram, e quando.
    watchdog: Option<(u64, Instant)>,
    /// Sem listeners, o poll confere o device ao vivo de tempos em tempos.
    last_live_check: Option<Instant>,
    /// A geração da saída padrão já examinada pelo poll.
    default_seen: u64,
    /// No compartilhado, o poll viu a saída padrão mudar: o `recover` decide se segue.
    follow_pending: bool,
}

impl EngineInner {
    fn exclusive_route(&self) -> Route {
        match self.tuning {
            Some(_) => Route::ThroughFloat32,
            None => Route::Direct,
        }
    }

    fn device_uid(&self) -> Option<&str> {
        self.device.as_ref().map(|device| device.uid.as_str())
    }

    /// O device retido ainda não recebeu o que o slider pediu.
    fn volume_awaits_device(&self) -> bool {
        self.volume
            .as_ref()
            .is_some_and(|requested| requested.awaits(self.device_uid()))
    }

    /// Consome o `HoggedDevice` e concatena ao erro original o que a restauração relatar, para que
    /// um erro entre `acquire()` e a atribuição a `inner.hogged` nunca engula o outro — ver
    /// `start_playback`.
    fn finish_with_error(&mut self, mut hogged: HoggedDevice, error: String) -> String {
        let restored = give_back(&mut hogged, &mut self.unrestored);
        self.keep_if_owner_unknown(hogged);
        match restored {
            Ok(()) => error,
            Err(restore_error) => {
                format!("{error}; além disso, a restauração falhou: {restore_error}")
            }
        }
    }

    fn keep_if_owner_unknown(&mut self, hogged: HoggedDevice) {
        if hogged.owner_unknown() {
            self.owner_unknown.push(hogged);
        }
    }

    /// Tenta de novo devolver os devices que não disseram o dono. Os que continuam sem dizer ficam para a
    /// próxima vez.
    fn return_late_devices(&mut self, late: Vec<HoggedDevice>) -> Result<(), String> {
        let mut oldest = Ok(());
        for mut hogged in late {
            let returned = give_back(&mut hogged, &mut self.unrestored);
            if oldest.is_ok() {
                oldest = returned;
            }
            self.keep_if_owner_unknown(hogged);
        }
        oldest
    }

    /// O erro da volta que falhou mais cedo, se o device dela continua como ficou. Os que alguém já ajustou
    /// saem da lista; os outros ficam, porque nem toda resposta do `shutdown` chega à tela.
    fn still_unrestored(&mut self) -> Result<(), String> {
        let mut oldest = Ok(());
        self.unrestored.retain(|device| {
            let Some(error) = device.pending_error() else {
                return false;
            };
            if oldest.is_ok() {
                oldest = Err(error.to_string());
            }
            true
        });
        oldest
    }
}

impl Engine {
    pub fn new() -> Self {
        Self::with_probe(Box::new(HalProbe))
    }

    pub(crate) fn with_probe(probe: Box<dyn DeviceProbe>) -> Self {
        let default_watch = probe.default_output_watch();
        Self {
            probe,
            default_watch,
            status: Arc::new(SharedStatus::new()),
            inner: Mutex::new(EngineInner {
                state: PlayerState::Idle,
                path: None,
                source: None,
                device: None,
                decision: None,
                track: None,
                client: None,
                hogged: None,
                unrestored: Vec::new(),
                owner_unknown: Vec::new(),
                playback: None,
                producer: None,
                volume: None,
                held_by_ceiling: Vec::new(),
                tuning: None,
                start_frame: 0,
                origin_frame: 0,
                mode: OutputMode::Exclusive,
                shared_session: None,
                rate_changed_outside: false,
                ceiling: DEFAULT_CEILING,
                volume_outcome: None,
                queue: Vec::new(),
                next_queue_id: 1,
                current_index: None,
                loaded_entry: None,
                watch: None,
                watch_seen: 0,
                volume_seen: 0,
                watchdog: None,
                last_live_check: None,
                default_seen: 0,
                follow_pending: false,
            }),
            timings: TimingLog::default(),
        }
    }

    /// Zera a medição: cada comando da interface é uma transição, e as etapas dele somam.
    pub fn reset_timings(&self) {
        self.timings.reset();
    }

    /// Nunca espera o lock do engine: a medição tem mutex próprio.
    pub fn timings(&self) -> PhaseTimings {
        self.timings.snapshot()
    }

    /// Um pânico dentro de um comando não pode deixar o player inutilizável para sempre: o
    /// estado interno é recuperado em vez de propagar o envenenamento do mutex.
    fn lock(&self) -> MutexGuard<'_, EngineInner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Nunca bloqueia: usado por `poll_finished`, que o `snapshot()` da interface chama dez
    /// vezes por segundo. Um comando lento segurando o lock (a aquisição do hog leva
    /// centenas de milissegundos) não pode congelar essa leitura.
    fn try_lock(&self) -> Option<MutexGuard<'_, EngineInner>> {
        match self.inner.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    pub fn status(&self) -> Arc<SharedStatus> {
        Arc::clone(&self.status)
    }

    pub fn state(&self) -> PlayerState {
        self.lock().state
    }

    /// Define o volume aplicado quando o device for adquirido. `None` mantém o volume atual,
    /// respeitando o teto.
    /// Liga a afinação com `curve`, ou desliga com `None`. Vale a partir do próximo `play`:
    /// o formato de entrega do decodificador é decidido na partida do stream, e trocá-lo com
    /// o device já tocando é o mesmo que mudar o formato debaixo do IOProc.
    ///
    /// A curva fica como veio. A normalização que impede o ganho positivo de saturar acontece
    /// no desenho do filtro: guardar já normalizada apagaria o preamp, que é justamente o
    /// número que diz quanto a curva pediu a mais do que cabe.
    pub fn set_tuning(&self, curve: Option<Curve>) {
        self.lock().tuning = curve;
    }

    pub fn tuning(&self) -> Option<Curve> {
        self.lock().tuning.clone()
    }

    /// O próximo Play da faixa carregada começa em `frame`, contado no rate do arquivo. Só vale
    /// com a faixa carregada e ainda sem tocar; carregar outra volta ao início.
    pub fn set_start_frame(&self, frame: u64) -> Result<(), String> {
        let mut inner = self.lock();
        if inner.state != PlayerState::Loaded {
            return Err("a posição de início só vale para a faixa carregada".to_string());
        }
        let total = inner
            .source
            .as_ref()
            .map(AudioSource::total_frames)
            .ok_or_else(|| "nenhum arquivo carregado".to_string())?;
        if !i64::try_from(frame).is_ok_and(|frame| fits_in_track(frame, total)) {
            return Err(format!(
                "a posição {frame} fica além do fim da faixa, que tem {total} frames"
            ));
        }
        inner.start_frame = frame;
        Ok(())
    }

    pub fn set_requested_volume(&self, volume: Option<VolumeRequest>, ceiling: f64) {
        let mut inner = self.lock();
        inner.volume = volume.map(RequestedVolume::by_command_line);
        inner.ceiling = ceiling;
    }

    /// O que a aplicação de volume fez na última aquisição do device, para a CLI relatar.
    pub fn volume_outcome(&self) -> Option<VolumeOutcome> {
        self.lock().volume_outcome.clone()
    }

    /// Diagnóstico para `--info` e para o relatório da partida: o que o device oferece e a última
    /// negociação, a da carga ou a da partida. `None` antes de qualquer `load` bem-sucedido — não há
    /// device consultado nem negociação para descrever.
    pub fn device_report(&self) -> Option<DeviceReport> {
        let inner = self.lock();
        let device = inner.device.as_ref()?;
        let decision = inner.decision.as_ref()?;
        let chosen = usize::try_from(decision.physical_format_index).ok()?;
        let negotiated = AudioStreamBasicDescription {
            mSampleRate: decision.sample_rate,
            ..*device.physical_formats.get(chosen)?
        };
        // Lidos agora: a consulta da carga é de antes de a partida mexer no device.
        let signals = self.probe.signals(device.id, device.stream_id);
        let (volume, _) = self.probe.volume(device.id);
        Some(DeviceReport {
            nominal_rate: signals.nominal_rate.unwrap_or(device.nominal_rate),
            supported_rates: device.caps.rates.clone(),
            physical_formats: device.physical_formats.clone(),
            volume: volume.unwrap_or(-1.0),
            negotiated,
            duplicate_mono_to_stereo: decision.duplicate_mono_to_stereo,
        })
    }

    pub fn load(&self, path: &str) -> Result<LoadedTrack, String> {
        self.load_classified(path)
            .map_err(LoadFailure::into_message)
    }

    pub fn load_classified(&self, path: &str) -> Result<LoadedTrack, LoadFailure> {
        // Abrir o arquivo primeiro, antes de descartar o que estava carregado: se o caminho
        // for inválido, o player continua exatamente como estava.
        let opening = Instant::now();
        let opened = AudioSource::open(path);
        self.timings.record(Phase::Open, opening);
        let source = opened.map_err(LoadFailure::Track)?;
        let file_format = source.format();
        let total_frames = source.total_frames();

        // Quando já há um device retido (uma faixa tocando ou pausada), a negociação usa o
        // mesmo `OutputDevice` de novo em vez de perguntar ao sistema: sob hog mode, o "device
        // de saída padrão" que o macOS relata é outro hardware — o mesmo efeito documentado no
        // README (seção Volume) para o volume, e que fez o teste de mutação da Correção 1
        // desta onda precisar sair do nível de `Engine`. Perguntar ao sistema nessa condição
        // faria a faixa nova tocar num device físico diferente do que o usuário está ouvindo
        // (e negociar contra as capacidades erradas). As `caps` guardadas continuam válidas —
        // formatos físicos e taxas suportadas não mudam com o tempo — e o rate, desde a
        // Correção 1, já vem de uma releitura ao vivo dentro de `acquire()`, não daqui.
        //
        // Reaproveitar exige confirmar ao vivo que o device continua vivo e nosso: o auto-avanço
        // e a navegação passam por aqui, e nenhum deles pode seguir tocando em outro device por
        // conta própria.
        let (held_device, mode, route) = {
            let mut inner = self.lock();
            let mode = inner.mode;
            let route = inner.exclusive_route();
            if inner.hogged.is_some() {
                if let Some(problem) = self.live_problem(&inner) {
                    let message = self.handle_device_loss(&mut inner, problem);
                    // A faixa pedida fica carregada, sem device: a remoção já moveu a fila para
                    // ela, e o Play seguinte tem de tocar o que a tela mostra. No compartilhado a
                    // perda pausa a faixa anterior, mas a carregada é outra e começa do zero.
                    inner.path = Some(path.to_string());
                    inner.source = Some(source);
                    inner.track = None;
                    inner.start_frame = 0;
                    inner.state = PlayerState::Loaded;
                    self.status.set_track(total_frames, file_format.sample_rate);
                    self.status.set_state(PlayerState::Loaded);
                    return Err(LoadFailure::DeviceLost(message));
                }
                (inner.device.clone(), mode, route)
            } else {
                // Antes de perguntar a saída padrão: com o hog de um device ainda preso, ela é outra.
                let late = std::mem::take(&mut inner.owner_unknown);
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "o device que continua sem dizer o dono não pode impedir a carga"
                )]
                let _ = inner.return_late_devices(late);
                (None, mode, route)
            }
        };

        // A negociação corre antes do lock (de novo, se `held_device` for `None`) pelo mesmo
        // motivo de sempre: um arquivo válido cujo formato o device recusa não pode apagar a
        // faixa que já estava carregada e tocável.
        let device = match held_device {
            Some(device) => device,
            None => query_default_output_device().map_err(LoadFailure::Device)?,
        };
        let decision =
            negotiate_on(&device, &file_format, mode, route).map_err(LoadFailure::Track)?;

        let mut inner = self.lock();
        // `teardown` só limpa os campos da faixa carregada; soltar o device é
        // responsabilidade só de `stop_and_release`, chamada aqui explicitamente por quem
        // precisa dela (o erro é descartado pelo mesmo motivo de sempre: uma restauração que
        // falhou não pode impedir a carga de uma faixa nova).
        let releasing = Instant::now();
        #[expect(
            clippy::let_underscore_must_use,
            reason = "uma restauração que falhou não pode impedir a carga da faixa nova"
        )]
        let _ = self.stop_and_release(&mut inner);
        self.timings.record(Phase::Release, releasing);
        Self::teardown(&mut inner);

        let track = describe_track(&source, &device);
        // Hoje inalcançável: `next_state(_, Load)` é catch-all `Ok` (ver `transitions.rs`), e
        // este `?` nunca dispara. Mas se `Load` um dia puder ser recusado nalgum estado, ele
        // dispararia *depois* de `teardown` já ter apagado a faixa anterior — exatamente o bug
        // que o comentário acima de `stop_and_release`/`teardown` existe para evitar. Quem
        // tornar `Load` falível precisa mover esta checagem para antes do teardown.
        let target = next_state(inner.state, Command::Load)
            .map_err(|e| LoadFailure::Track(e.message.to_string()))?;

        inner.path = Some(path.to_string());
        inner.source = Some(source);
        inner.device = Some(device);
        inner.decision = Some(decision);
        inner.track = Some(track.clone());
        inner.state = target;

        self.status.set_track(total_frames, file_format.sample_rate);
        self.status.set_state(target);

        Ok(track)
    }

    /// A faixa carregada. O arquivo pode ser trocado no disco depois da carga, e o que toca é o que a
    /// partida reabriu.
    pub fn loaded_track(&self) -> Option<LoadedTrack> {
        self.lock().track.clone()
    }

    pub fn append_tracks(&self, paths: Vec<String>) -> usize {
        if paths.is_empty() {
            return 0;
        }
        let count = paths.len();
        let mut inner = self.lock();
        for path in paths {
            let id = inner.next_queue_id;
            inner.next_queue_id += 1;
            inner.queue.push(QueueEntry {
                id,
                path,
                failure: None,
            });
        }
        self.status
            .set_queue_state(inner.current_index, inner.queue.len());
        self.status.bump_queue_version();
        count
    }

    pub fn queue_entries(&self) -> Vec<QueueEntry> {
        self.lock().queue.clone()
    }

    /// Nunca bloqueia, pelo mesmo motivo do `poll_finished`: a interface lê a fila na main
    /// thread, e um comando restaurando ou adquirindo o device segura o lock por segundos.
    /// `None` quer dizer "ocupado agora"; quem chama tenta de novo depois.
    pub fn try_queue_entries(&self) -> Option<Vec<QueueEntry>> {
        self.try_lock().map(|inner| inner.queue.clone())
    }

    pub fn queue_position(&self) -> (Option<usize>, usize) {
        let inner = self.lock();
        (inner.current_index, inner.queue.len())
    }

    pub fn queue_index_of(&self, id: u64) -> Option<usize> {
        self.lock().queue.iter().position(|entry| entry.id == id)
    }

    pub fn queue_path(&self, index: usize) -> Option<String> {
        self.lock().queue.get(index).map(|entry| entry.path.clone())
    }

    /// Depois de carregar a faixa de `index`.
    pub fn set_current_index(&self, index: Option<usize>) {
        let mut inner = self.lock();
        inner.current_index = index;
        inner.loaded_entry = index
            .and_then(|index| inner.queue.get(index))
            .map(|entry| entry.id);
        self.status.set_queue_state(index, inner.queue.len());
    }

    /// A faixa que não carregou ou não partiu.
    pub fn mark_unplayable(&self, index: usize, message: String) {
        let failure = Some(TrackFailure::Unplayable(message));
        let mut inner = self.lock();
        let Some(entry) = inner.queue.get_mut(index) else {
            return;
        };
        if entry.failure == failure {
            return;
        }
        entry.failure = failure;
        self.status.bump_queue_version();
    }

    /// A faixa que não tocava carregou. A que acabou antes da hora segue marcada: quem apaga essa marca é
    /// a partida.
    pub fn clear_unplayable_mark(&self, index: usize) {
        let mut inner = self.lock();
        let Some(entry) = inner.queue.get_mut(index) else {
            return;
        };
        if entry.failure.as_ref().is_some_and(TrackFailure::is_skipped) {
            entry.failure = None;
            self.status.bump_queue_version();
        }
    }

    /// As que o auto-avanço pula.
    pub fn unplayable_tracks(&self) -> Vec<bool> {
        let mut unplayable = Vec::new();
        for entry in &self.lock().queue {
            unplayable.push(entry.failure.as_ref().is_some_and(TrackFailure::is_skipped));
        }
        unplayable
    }

    pub fn remove_queue_entry(&self, index: usize) -> Result<(bool, Option<usize>), String> {
        let mut inner = self.lock();
        if index >= inner.queue.len() {
            return Err("índice da fila fora do intervalo".to_string());
        }
        inner.queue.remove(index);
        let (current, reload) =
            audio_domain::queue::after_removal(inner.current_index, index, inner.queue.len());
        let removed_current = inner.current_index == Some(index);
        inner.current_index = current;
        self.status.set_queue_state(current, inner.queue.len());
        self.status.bump_queue_version();
        Ok((removed_current && reload, current))
    }

    pub fn clear_queue_entries(&self) {
        let mut inner = self.lock();
        if inner.queue.is_empty() && inner.current_index.is_none() {
            return;
        }
        inner.queue.clear();
        inner.current_index = None;
        self.status.set_queue_state(None, 0);
        self.status.bump_queue_version();
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn force_finished_for_test(&self) {
        if let Some(playback) = self.lock().playback.as_ref() {
            playback
                .finished
                .store(true, std::sync::atomic::Ordering::Release);
        }
        self.poll_finished();
    }

    /// Põe o engine num estado que retém um device, sem hardware: o `HoggedDevice` nunca passou
    /// por `acquire`, então soltá-lo não chama o HAL.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn hold_for_test(
        &self,
        state: PlayerState,
        baseline: audio_domain::recovery::Baseline,
        watch: Arc<WatchState>,
        path: &str,
    ) {
        let mut inner = self.lock();
        inner.path = Some(path.to_string());
        inner.hogged = Some(HoggedDevice::with_baseline_for_test(baseline));
        self.status.set_hog_held(true);
        inner.watch_seen = watch.device_generation();
        inner.volume_seen = volume_generation(&watch);
        inner.watch = Some(watch);
        inner.state = state;
        self.status.set_state(state);
    }

    /// A faixa aberta e em Loaded, sem consultar nem negociar com device nenhum.
    #[cfg(test)]
    pub(crate) fn load_without_device_for_test(&self, path: &str) {
        let source = AudioSource::open(path).expect("a fixture deveria abrir");
        let mut inner = self.lock();
        self.status
            .set_track(source.total_frames(), source.format().sample_rate);
        inner.path = Some(path.to_string());
        inner.source = Some(source);
        inner.state = PlayerState::Loaded;
        self.status.set_state(PlayerState::Loaded);
    }

    #[cfg(test)]
    pub(crate) fn start_frame_for_test(&self) -> u64 {
        start_position(&self.lock())
    }

    #[cfg(test)]
    pub(crate) fn holds_device_for_test(&self) -> bool {
        self.lock().hogged.is_some()
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn loaded_path_for_test(&self) -> Option<String> {
        self.lock().path.clone()
    }

    /// O volume que a próxima aquisição vai aplicar, como escalar.
    #[cfg(test)]
    pub(crate) fn requested_volume_for_test(&self) -> Option<f64> {
        self.lock()
            .volume
            .as_ref()
            .map(|requested| requested.request.value)
    }

    /// Faz o watchdog acreditar que os frames estão parados há `ago`.
    #[cfg(test)]
    pub(crate) fn backdate_watchdog_for_test(&self, ago: std::time::Duration) {
        let mut inner = self.lock();
        let frames = self.status.frames_rendered();
        inner.watchdog = Instant::now().checked_sub(ago).map(|since| (frames, since));
    }

    /// Confirma a perda do device ao vivo e, confirmada, solta o que restou dele e volta a
    /// Loaded com a faixa. No compartilhado, sem perda, segue a saída padrão que mudou. Devolve
    /// a mensagem do problema, ou `None` se não houve problema.
    pub fn recover(&self) -> Option<String> {
        let mut inner = self.lock();
        let problem = self.check_suspicion(&mut inner);
        self.return_to_device_volume(&mut inner);
        // Só agora: antes da resposta do HAL, a tela voltaria a afirmar o que ninguém conferiu.
        self.status.set_device_suspect(false);
        problem
    }

    /// O que o slider pediu durante a suspeita não chegou ao device. Se ele continua com o player, a tela volta
    /// ao volume que ele tem, e o pedido não espera a próxima partida para subir de repente.
    fn return_to_device_volume(&self, inner: &mut EngineInner) {
        let Some(device) = inner.hogged.as_ref().map(HoggedDevice::device_id) else {
            return;
        };
        self.adopt_live_volume(inner, device);
        // Sem o volume dele, nada toma o lugar do pedido, que espera como em toda perda. O que sumiu também diz que
        // não tem volume.
        if is_alive(device) && !has_volume_control(device) {
            self.status.set_volume(-1.0);
        }
    }

    fn check_suspicion(&self, inner: &mut EngineInner) -> Option<String> {
        let follow = std::mem::take(&mut inner.follow_pending);
        if let Some(problem) = self.new_live_problem(inner) {
            return self.answer_live_problem(inner, problem);
        }
        if !follow {
            return None;
        }
        let target = self.default_output_to_follow(inner)?;
        // O device que sumiu vence a saída padrão que mudou: ao desplugar o fone os dois avisos
        // chegam juntos, e o da perda pode vir depois.
        if let Some(problem) = self.new_live_problem(inner) {
            return self.answer_live_problem(inner, problem);
        }
        self.follow_default_output(inner, target)
    }

    /// O veredito ao vivo, menos o rate trocado por fora que já pausou o player.
    fn new_live_problem(&self, inner: &EngineInner) -> Option<Problem> {
        self.live_problem(inner)
            .filter(|&problem| !(inner.rate_changed_outside && problem == Problem::RateChanged))
    }

    fn answer_live_problem(&self, inner: &mut EngineInner, problem: Problem) -> Option<String> {
        // Só o compartilhado produz este, e ele pausa sem soltar o device.
        if problem == Problem::RateChanged {
            return self.pause_for_rate_change(inner);
        }
        Some(self.handle_device_loss(inner, problem))
    }

    /// O veredito ao vivo do device retido: `None` se nada está retido ou se ele continua
    /// como a partida o deixou. Cada modo tem o seu.
    fn live_problem(&self, inner: &EngineInner) -> Option<Problem> {
        let hogged = inner.hogged.as_ref()?;
        if let Some(baseline) = hogged.shared_baseline() {
            let signals = self.probe.signals(hogged.device_id(), hogged.stream_id());
            return shared_verdict(&signals, &baseline);
        }
        let baseline = hogged.baseline()?;
        let signals = self.probe.signals(hogged.device_id(), hogged.stream_id());
        verdict(&signals, &baseline)
    }

    /// Solta o que restou do device sem escrever nele (a precondição mora em `restore`),
    /// esquece a negociação e volta a Loaded com a faixa. A negociação sai junto porque só um
    /// Play explícito pode escolher outro device.
    fn release_lost_device(&self, inner: &mut EngineInner) {
        // Se só o formato mudou, vale o volume de agora, como em toda mudança por fora. O de quem tomou o hog,
        // `may_adopt` recusa.
        #[expect(
            clippy::let_underscore_must_use,
            reason = "o device já se perdeu, e o aviso da perda é o que chega à tela"
        )]
        let _ = self.release_device(inner, true);
        inner.device = None;
        inner.decision = None;
        inner.client = None;
        self.enter_device_lost_state(inner);
    }

    fn enter_device_lost_state(&self, inner: &mut EngineInner) {
        let target = next_state(inner.state, Command::DeviceLost).unwrap_or(inner.state);
        inner.start_frame = 0;
        inner.state = target;
        self.status.set_state(target);
        self.status.reset_progress();
    }

    fn handle_device_loss(&self, inner: &mut EngineInner, problem: Problem) -> String {
        // No compartilhado a perda pausa na mesma posição, em vez de parar.
        if holding_shared(inner) {
            return self.lose_shared_device(inner, problem);
        }
        self.release_lost_device(inner);
        let app = match problem {
            Problem::HogLost { owner } if owner > 0 => process_name(owner),
            Problem::Disconnected
            | Problem::HogLost { .. }
            | Problem::FormatChanged
            | Problem::RateChanged => None,
        };
        let message = describe(problem, app.as_deref());
        self.status.publish_problem(message.clone());
        message
    }

    /// A parte do poll que olha o device. Só lê o HAL quando um listener avisou, quando os
    /// frames pararam tocando, ou — sem listeners — de tempos em tempos. Nunca solta nada:
    /// quem age é o `recover`, fora da main thread.
    fn watch_device(&self, inner: &mut EngineInner) {
        let holding = match inner.state {
            PlayerState::Playing | PlayerState::Paused | PlayerState::Finished => true,
            PlayerState::Idle | PlayerState::Loaded | PlayerState::Failed => false,
        };
        if !holding || inner.hogged.is_none() || self.status.device_suspect() {
            return;
        }
        let notified = match inner.watch.as_ref() {
            Some(watch) => {
                let generation = watch.device_generation();
                let changed = generation != inner.watch_seen;
                inner.watch_seen = generation;
                changed
            }
            None => inner
                .last_live_check
                .is_none_or(|checked| checked.elapsed() >= LIVE_CHECK_WITHOUT_WATCH),
        };
        let moved = self.default_output_moved(inner);
        let stalled = inner.state == PlayerState::Playing && self.frames_stalled(inner);
        if !notified && !stalled && !moved {
            return;
        }
        inner.last_live_check = Some(Instant::now());
        // O rate trocado por fora que já pausou o player não é suspeita de novo até o Play.
        // A saída padrão nova é lida pelo `recover`, fora da main thread: assentar leva tempo.
        if moved {
            inner.follow_pending = true;
        }
        if moved || self.new_live_problem(inner).is_some() {
            self.status.set_device_suspect(true);
        } else if stalled {
            // Rearma: se continuar parado, confere de novo depois de outro `STALL_LIMIT`.
            inner.watchdog = Some((self.status.frames_rendered(), Instant::now()));
        }
    }

    /// A parte do poll que acompanha volume e mudo. Só lê o HAL quando um listener avisou, ou enquanto um pedido do
    /// slider espera o device: o que só deixou de responder por um instante não avisa quando volta.
    fn watch_volume(&self, inner: &mut EngineInner) {
        let holding = match inner.state {
            PlayerState::Playing | PlayerState::Paused | PlayerState::Finished => true,
            PlayerState::Idle | PlayerState::Loaded | PlayerState::Failed => false,
        };
        // Sob suspeita o device pode ser de outro app, e o volume, dele. O `recover` lê depois de conferir.
        if !holding || self.status.device_suspect() {
            return;
        }
        let (Some(hogged), Some(watch)) = (inner.hogged.as_ref(), inner.watch.as_ref()) else {
            return;
        };
        let generation = volume_generation(watch);
        if generation == inner.volume_seen && !self.request_may_settle(inner) {
            return;
        }
        inner.volume_seen = generation;
        let device = hogged.device_id();
        self.adopt_live_volume(inner, device);
    }

    /// O pedido que espera só dá lugar ao volume do device se este ainda é do player: o aviso de que outro app o tomou
    /// pode não ter chegado.
    fn request_may_settle(&self, inner: &EngineInner) -> bool {
        inner.volume_awaits_device() && self.live_problem(inner).is_none()
    }

    fn may_adopt_volume(&self, inner: &EngineInner, device: AudioObjectID) -> bool {
        let (live, _) = self.probe.volume(device);
        may_adopt(
            live,
            self.status.volume(),
            self.live_problem(inner),
            inner.volume_awaits_device(),
        )
    }

    /// Volume e mudo lidos agora. Um volume diferente do que o engine aplicou por último foi
    /// mudado por fora, e vira o pedido da próxima faixa: reaplicar o antigo poderia subir o
    /// volume de quem acabou de baixá-lo.
    fn adopt_live_volume(&self, inner: &mut EngineInner, device: AudioObjectID) {
        let (scalar, muted) = self.probe.volume(device);
        if let Some(muted) = muted {
            self.status.set_muted(muted);
        }
        self.refresh_volume_level(device, scalar, muted);
        let Some(scalar) = scalar else {
            return;
        };
        // Passar dos 100%, para um lado ou para o outro, sempre conta: a tela mostra o volume ao lado do
        // veredito, que não tem tolerância.
        if self.status.volume().is_some_and(|known| {
            (known - scalar).abs() < VOLUME_TOLERANCE && is_full(known) == is_full(scalar)
        }) {
            // O slider pediu o volume em que o device já está: não falta chegar nada.
            if inner.volume_awaits_device() {
                Self::settle_volume_request(inner);
            }
            return;
        }
        // No compartilhado o volume é o do sistema: mudado por fora, a tela só acompanha, e o pedido que não
        // tinha chegado ao device perde a vez.
        inner.volume = if holding_shared(inner) {
            None
        } else {
            let uid = inner.device_uid();
            Some(RequestedVolume::read_from_device(scalar, uid))
        };
        self.status.set_volume(scalar);
    }

    /// Leva ao veredito o volume e o mudo que acabaram de ser lidos. Antes de qualquer tolerância: 99,8% já
    /// não é 100%.
    fn refresh_volume_level(
        &self,
        device: AudioObjectID,
        scalar: Option<f32>,
        muted: Option<bool>,
    ) {
        let Some(path) = self.status.sound_path() else {
            return;
        };
        // O volume que o player não vê na partida ele não passa a ver no meio da faixa. O que falhou no meio
        // também espera a próxima: o motivo pode ficar velho, mas nunca afirma demais.
        if path.volume == VolumeLevel::Unreadable {
            return;
        }
        let volume = volume_level(device, scalar, muted);
        self.status
            .set_sound_path(Some(SoundPath { volume, ..path }));
    }

    /// A saída padrão mudou desde o último poll, e o device retido é do compartilhado. A geração
    /// é consumida nos dois modos: no exclusivo o aviso é ignorado.
    fn default_output_moved(&self, inner: &mut EngineInner) -> bool {
        let Some(watch) = self.default_watch.as_ref() else {
            return false;
        };
        let generation = watch.generation(Watched::DefaultOutput);
        let moved = generation != inner.default_seen;
        inner.default_seen = generation;
        moved && holding_shared(inner)
    }

    fn frames_stalled(&self, inner: &mut EngineInner) -> bool {
        let frames = self.status.frames_rendered();
        match inner.watchdog {
            Some((seen, since)) if seen == frames => since.elapsed() > STALL_LIMIT,
            _ => {
                inner.watchdog = Some((frames, Instant::now()));
                false
            }
        }
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn current_device_id_for_test(&self) -> Option<u32> {
        self.lock().device.as_ref().map(|device| device.id)
    }

    pub fn play(&self) -> Result<(), String> {
        self.play_classified().map_err(PlayFailure::into_message)
    }

    /// Mesma lógica de `play`, mas preserva se a falha veio da transição de estado ou do
    /// hardware — ver o comentário em `PlayFailure` para o porquê de existir separado de
    /// `play`.
    pub fn play_classified(&self) -> Result<(), PlayFailure> {
        let mut inner = self.lock();
        let target = next_state(inner.state, Command::Play)
            .map_err(|e| PlayFailure::State(e.message.to_string()))?;

        match inner.state {
            PlayerState::Playing => return Ok(()), // idempotente: duplo clique no botão
            // Pausado sem device: o compartilhado soltou o device e guardou a posição. Este Play
            // adquire a saída padrão.
            PlayerState::Paused if inner.hogged.is_none() => {
                let from = inner.start_frame;
                self.start_common(&mut inner, true, from)?;
            }
            PlayerState::Paused if holding_shared(&inner) => self.resume_shared(&mut inner)?,
            PlayerState::Paused => match self.live_problem(&inner) {
                None => {
                    self.deliver_volume(&mut inner)
                        .map_err(PlayFailure::Device)?;
                    if let Some(playback) = inner.playback.as_ref() {
                        playback.end_pause();
                    }
                    // O device já deveria estar retido neste estado; sem ele, o problema não é o
                    // hardware ter recusado algo, é o player estar num estado que ele mesmo não
                    // sabe mais resolver — por isso `State`, não `Device`.
                    let hogged = inner.hogged.as_mut().ok_or_else(|| {
                        PlayFailure::State("pausado sem device; recarregue a faixa".to_string())
                    })?;
                    hogged.resume().map_err(PlayFailure::Device)?;
                }
                // Mudou enquanto pausado: o Mac dormiu, outro app mexeu no formato. Recomeça
                // do zero no mesmo device. Se a partida falhar, o device já foi solto, e ficar
                // pausado sem ele seria um beco sem saída.
                Some(Problem::FormatChanged | Problem::RateChanged) => {
                    if let Err(failure) = self.start_common(&mut inner, true, 0) {
                        self.enter_device_lost_state(&mut inner);
                        return Err(failure);
                    }
                }
                // O device sumiu ou deixou de ser nosso. Este é um Play explícito, o único que
                // pode negociar com o device padrão atual.
                Some(Problem::Disconnected | Problem::HogLost { .. }) => {
                    self.release_lost_device(&mut inner);
                    self.start_common(&mut inner, true, 0)?;
                }
            },
            PlayerState::Loaded | PlayerState::Finished => {
                let from = start_position(&inner);
                self.start_common(&mut inner, true, from)?;
            }
            // O `next_state` acima já teria retornado erro para Play a partir de Idle ou
            // Failed. Um wildcard aqui esconderia uma variante nova de `PlayerState` caindo
            // silenciosamente em `start_common`; exaustivo, o compilador força revisar este
            // match a cada variante adicionada.
            PlayerState::Idle | PlayerState::Failed => {
                unreachable!("next_state já filtrou Play a partir de {:?}", inner.state)
            }
        }

        inner.state = target;
        self.status.set_state(target);
        Ok(())
    }

    pub fn pause(&self) -> Result<(), String> {
        let mut inner = self.lock();
        let target = next_state(inner.state, Command::Pause).map_err(|e| e.message.to_string())?;
        if inner.state == PlayerState::Playing
            && let (Some(playback), Some(client)) = (inner.playback.as_ref(), inner.client)
        {
            playback.begin_pause();
            wait_for_drain(playback, client.mSampleRate);
        }
        if let Some(hogged) = inner.hogged.as_mut() {
            hogged.stop();
        }
        inner.state = target;
        self.status.set_state(target);
        Ok(())
    }

    pub fn set_volume(&self, scalar: f32) -> Result<(), String> {
        let mut inner = self.lock();
        // Guardado mesmo com o device na mão, e não só quando ele falta: se `hogged` está com ele
        // agora, a faixa pode terminar e a próxima aquisição começa chamando
        // `stop_and_release`, que restaura o volume pré-hog — sem este pedido persistido,
        // `apply_volume` rodaria com `inner.volume == None` e aplicaria só o teto sobre essa
        // leitura antiga, descartando o que o usuário escolheu (e podendo até subir o volume).
        let requested = RequestedVolume::by_listener(scalar, inner.device_uid());
        let previous = inner.volume.replace(requested);
        // Sob suspeita, o device pode já ser de outro app: o pedido fica guardado para a
        // próxima aquisição, sem escrever nele.
        if inner.hogged.is_none() || self.status.device_suspect() {
            self.status.set_volume(scalar);
            return Ok(());
        }
        self.write_volume(&mut inner, scalar, previous)
    }

    /// Escreve no device retido o pedido que já está em `inner.volume`. `previous` é o que vale se ele recusar.
    fn write_volume(
        &self,
        inner: &mut EngineInner,
        scalar: f32,
        previous: Option<RequestedVolume>,
    ) -> Result<(), String> {
        let Some(hogged) = inner.hogged.as_mut() else {
            return Ok(());
        };
        let device = hogged.device_id();
        // Interativa: o device já está configurado e estável aqui, então esta escrita
        // confere na hora em vez de esperar 30 ms como a da aquisição. O slider chama
        // isto a cada quadro do arrasto — ver `HoggedDevice::write_volume_now`.
        if let Err(error) = hogged.set_volume_interactive(scalar) {
            // Guardado, o pedido que este device não cumpre recusaria toda partida seguinte. O do
            // device que sumiu continua valendo, para quando ele voltar, e por isso aparece na tela.
            if is_alive(device) {
                inner.volume = previous;
                // Um device de passo grosso muda, mas para em outro valor.
                if self.may_adopt_volume(inner, device) {
                    self.adopt_live_volume(inner, device);
                }
            } else {
                self.status.set_volume(scalar);
            }
            return Err(error);
        }
        let current = hogged.read_volume().map(|(current, _)| current);
        self.status.set_volume(current.unwrap_or(scalar));
        // O mudo não muda com o slider, e lê-lo pesaria em cada quadro do arrasto.
        self.refresh_volume_level(device, current, Some(self.status.muted()));
        Self::settle_volume_request(inner);
        Ok(())
    }

    /// O device assumiu o pedido. No compartilhado, ele está consumido: a próxima faixa não o escreve de novo por
    /// cima do que o teclado mudar até lá.
    fn settle_volume_request(inner: &mut EngineInner) {
        if holding_shared(inner) {
            inner.volume = None;
        } else if let Some(requested) = inner.volume.as_mut() {
            requested.mark_delivered();
        }
    }

    /// Retomar da pausa não passa pela partida, e o pedido que não chegou ao device tem de chegar antes do som. Se o
    /// device está mais baixo, ou não tem como recebê-lo, a tela é que volta ao volume dele.
    fn deliver_volume(&self, inner: &mut EngineInner) -> Result<(), String> {
        let Some(device) = inner.hogged.as_ref().map(HoggedDevice::device_id) else {
            return Ok(());
        };
        let Some(requested) = inner
            .volume
            .as_ref()
            .filter(|_| inner.volume_awaits_device())
        else {
            // Sem os avisos do device, ninguém viu o volume mudar na pausa.
            if self.may_adopt_volume(inner, device) {
                self.adopt_live_volume(inner, device);
            }
            return Ok(());
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "o HAL recebe o volume em `f32`"
        )]
        let scalar = requested.request.value as f32;
        if !has_adjustable_volume(device) || self.may_adopt_volume(inner, device) {
            self.return_to_device_volume(inner);
            return Ok(());
        }
        let live = || self.probe.volume(device).0;
        if live().is_none() {
            return Err("o device não diz em que volume está; tente de novo".to_string());
        }
        // O device de passo grosso recusa o pedido e pode parar abaixo dele. Já não está acima da tela.
        self.write_volume(inner, scalar, None).or_else(|error| {
            let low_enough = live().is_some_and(|live| live <= scalar);
            if low_enough { Ok(()) } else { Err(error) }
        })
    }

    /// A interface chama isto a cada poll: o fim da faixa é detectado pelo IOProc, que não
    /// pode mudar o estado do engine por estar em thread de tempo real.
    pub fn poll_finished(&self) {
        let Some(mut inner) = self.try_lock() else {
            // Um comando (play/pause/shutdown) está com o lock; ele muda o estado sozinho, e
            // o próximo poll, 100 ms depois, pega o fim da faixa se for o caso.
            return;
        };
        let finished = inner.state == PlayerState::Playing
            && inner
                .playback
                .as_ref()
                .is_some_and(|p| p.finished.load(std::sync::atomic::Ordering::Acquire));
        if finished {
            if let Some(hogged) = inner.hogged.as_mut() {
                hogged.stop();
            }
            inner.state = PlayerState::Finished;
            self.status.set_state(PlayerState::Finished);
            self.report_early_end(&mut inner);
        }
        self.watch_device(&mut inner);
        self.watch_volume(&mut inner);
    }

    /// A faixa que acabou antes da hora fica marcada na fila, a tela avisa, e o veredito deixa de afirmar.
    fn report_early_end(&self, inner: &mut EngineInner) {
        let Some(warning) = early_end(inner) else {
            return;
        };
        self.status.mark_ended_early();
        self.mark_loaded_entry(inner, Some(&TrackFailure::EndedEarly(warning.clone())));
        self.status.publish_problem(warning);
    }

    /// Pelo id da entrada, e não pelo índice atual: a fila pode ter mudado desde a carga.
    fn mark_loaded_entry(&self, inner: &mut EngineInner, failure: Option<&TrackFailure>) {
        for entry in &mut inner.queue {
            if inner.loaded_entry == Some(entry.id) && entry.failure.as_ref() != failure {
                entry.failure = failure.cloned();
                self.status.bump_queue_version();
            }
        }
    }

    /// O aviso da faixa que acabou de acabar antes da hora.
    pub fn early_end(&self) -> Option<String> {
        early_end(&self.lock())
    }

    pub fn shutdown(&self) -> Result<(), String> {
        let mut inner = self.lock();
        let restore = self.stop_and_release(&mut inner);
        // A soltura final do compartilhado: fechar, limpar a fila ou remover a última faixa.
        let shared_rate = Self::end_shared_session(&mut inner);
        Self::teardown(&mut inner);
        inner.state = PlayerState::Idle;
        self.status.set_state(PlayerState::Idle);
        restore.and(shared_rate).and(inner.still_unrestored())
    }

    pub fn output_mode(&self) -> OutputMode {
        self.lock().mode
    }

    /// O nome do device negociado agora. Muda quando o compartilhado segue a saída padrão.
    pub fn output_device_name(&self) -> Option<String> {
        self.lock()
            .device
            .as_ref()
            .map(|device| device.name.clone())
    }

    /// `from_frame` é o frame do arquivo em que a produtora começa a ler.
    fn start_common(
        &self,
        inner: &mut EngineInner,
        attach_io_proc: bool,
        from_frame: u64,
    ) -> Result<(), PlayFailure> {
        let started = self.start_playback(inner, attach_io_proc, from_frame);
        // Uma partida que falhou no compartilhado deixa o device como estava antes do player.
        if started.is_err() {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "o erro que importa é o da partida, que já vai ser devolvido"
            )]
            let _ = Self::end_shared_session(inner);
        } else {
            self.clear_old_mark(inner, from_frame);
        }
        started
    }

    /// A faixa carregada partiu: apaga a marca que ela trouxe da vez anterior, se não vale mais.
    fn clear_old_mark(&self, inner: &mut EngineInner, from_frame: u64) {
        for entry in &inner.queue {
            if inner.loaded_entry == Some(entry.id)
                && let Some(failure) = &entry.failure
                && failure.outlives_a_start_from(from_frame)
            {
                return;
            }
        }
        self.mark_loaded_entry(inner, None);
    }

    /// As etapas da partida, na ordem em que correm. O device tomado fica aqui, e elas só o pegam emprestado: a que
    /// falha sai com `?`, sem soltá-lo. Quem o devolve é esta função, nos dois pontos de falha abaixo. Solto pelo
    /// `Drop`, o erro da volta se perderia, e o `shutdown` seguinte diria que deu certo.
    fn start_playback(
        &self,
        inner: &mut EngineInner,
        attach_io_proc: bool,
        from_frame: u64,
    ) -> Result<(), PlayFailure> {
        // Antes de consultar a saída padrão: uma troca dela durante a partida é seguida no poll.
        let default_seen = self
            .default_watch
            .as_ref()
            .filter(|_| inner.mode == OutputMode::Shared)
            .map(|watch| watch.generation(Watched::DefaultOutput));
        self.release_previous(inner);
        let source = self.reopen_track(inner, from_frame)?;
        let (device, decision) = Self::negotiate_start(inner, &source)?;
        let start = Self::plan_start(inner, device, &decision, from_frame);

        let mut hogged = HoggedDevice::with_watch(start.watch.clone());
        let (sound, volume) = match self.prepare_sound(inner, &mut hogged, source, &start) {
            Ok(prepared) => prepared,
            Err(failure) => {
                return Err(failure.map_message(|error| inner.finish_with_error(hogged, error)));
            }
        };

        let confirmed = self
            .confirm_device(&mut hogged, &start, volume, &sound.delivery.delivered)
            .and_then(|outcome| {
                // O modo dump usa exatamente este mesmo caminho, sem só esta última etapa: assim ele
                // percorre decodificador, ring buffer e alinhamento de frame, que é onde estiveram os
                // bugs mais caros. Um atalho que apenas decodificasse não provaria nada disso.
                if attach_io_proc {
                    self.start_callback(&mut hogged, &sound.playback)?;
                }
                Ok(outcome)
            });
        let outcome = match confirmed {
            Ok(outcome) => outcome,
            Err(error) => {
                sound.producer.stop();
                return Err(PlayFailure::Device(inner.finish_with_error(hogged, error)));
            }
        };

        // Só agora nada mais nesta função pode falhar e devolver o device — publicar antes deixaria o status
        // mostrando um volume que ele já não tem mais.
        self.status.set_volume(outcome.scalar);
        inner.volume_outcome = Some(outcome);
        self.publish_start(inner, hogged, start, sound);
        if let Some(seen) = default_seen {
            inner.default_seen = seen;
        }
        Ok(())
    }

    /// Incondicional, mesmo vindo de Loaded (onde nada está retido — vira no-op). O match
    /// de `play()` só chega aqui a partir de Loaded ou Finished; vindo de Finished um
    /// `HoggedDevice` antigo pode continuar registrado (o fim da faixa só chama
    /// `hogged.stop()`, não solta o device) — criar um segundo aqui sobreporia
    /// hog/rate/formato por cima do que a `acquire()` nova ainda vai gravar como "original",
    /// e o Drop do antigo revogaria hog mode e reverteria rate/formato por baixo de uma
    /// sessão que se acredita exclusiva — tudo retornando noErr, sem nenhum sinal de erro.
    fn release_previous(&self, inner: &mut EngineInner) {
        let releasing = Instant::now();
        #[expect(
            clippy::let_underscore_must_use,
            reason = "uma restauração que falhou não pode impedir a partida seguinte"
        )]
        let _ = self.stop_and_release(inner);
        self.timings.record(Phase::Release, releasing);
    }

    /// Recarrega do início: vindo de Finished o decodificador já se esgotou, e mesmo
    /// vindo de Loaded é preciso um `AudioSource` que possa ser movido para a produtora.
    fn reopen_track(
        &self,
        inner: &EngineInner,
        from_frame: u64,
    ) -> Result<AudioSource, PlayFailure> {
        let path = inner
            .path
            .as_deref()
            .ok_or_else(|| PlayFailure::State("nenhum arquivo carregado".to_string()))?;
        let reopening = Instant::now();
        let source = AudioSource::open(path).map_err(PlayFailure::Track)?;
        self.timings.record(Phase::Reopen, reopening);
        // A posição cabia no arquivo da carga: se não cabe neste, ele mudou. O `seek` também recusaria, mas só
        // com o device já tomado.
        if !i64::try_from(from_frame).is_ok_and(|from| fits_in_track(from, source.total_frames())) {
            return Err(PlayFailure::Track(
                "o arquivo mudou no disco e agora acaba antes de onde a faixa estava; escolha a faixa \
                 de novo na fila"
                    .to_string(),
            ));
        }
        Ok(source)
    }

    /// Sempre com o arquivo que acabou de reabrir: ele pode ter sido trocado no disco desde a carga,
    /// e com a decisão antiga o decodificador converteria o rate dele em silêncio.
    fn negotiate_start(
        inner: &mut EngineInner,
        source: &AudioSource,
    ) -> Result<(OutputDevice, Decision), PlayFailure> {
        // Depois de perder o device a negociação foi esquecida. Só um Play explícito chega aqui
        // assim, e é ele que escolhe o device padrão atual; a recusa dele é do device, não da
        // faixa, que não pode ser marcada como falha por isso. Com o device que já tinha aceitado a
        // faixa, quem mudou foi o arquivo. O device novo que vem de `start_on` também cai aqui, mas
        // dali só o texto da recusa segue.
        let (device, refused): (_, fn(String) -> PlayFailure) = match inner.device.clone() {
            Some(device) => (device, PlayFailure::Track),
            None => (
                query_default_output_device().map_err(PlayFailure::Device)?,
                PlayFailure::Device,
            ),
        };
        let route = inner.exclusive_route();
        let decision =
            negotiate_on(&device, &source.format(), inner.mode, route).map_err(refused)?;
        inner.device = Some(device.clone());
        inner.decision = Some(decision.clone());
        inner.track = Some(describe_track(source, &device));
        Ok((device, decision))
    }

    /// A última etapa com o device ainda livre.
    fn plan_start(
        inner: &EngineInner,
        device: OutputDevice,
        decision: &Decision,
        from_frame: u64,
    ) -> StartPlan {
        // O que o device respondeu na carga também conta: entre ela e este Play, o volume pode ter deixado de obedecer.
        let volume_before = VolumeAnswer {
            adjustable: device.volume_adjustable || has_adjustable_volume(device.id),
            readable: device.volume >= 0.0,
        };
        let acquiring = Instant::now();
        // Registrados antes do acquire, para as esperas dele acordarem na notificação e nada
        // que mude depois passar despercebido. Falhar aqui não impede de tocar: sem listeners,
        // as esperas conferem no intervalo e o poll confere o device de tempos em tempos.
        let watch = audio_hal::device_watch::watch(device.id, device.stream_id).ok();
        // Tiradas antes do acquire: uma mudança por fora durante o prefill não pode se perder.
        // As notificações do nosso próprio acquire custam só uma conferência no poll.
        let seen_generations = watch
            .as_ref()
            .map(|watch| (watch.device_generation(), volume_generation(watch)));
        #[expect(
            clippy::cast_sign_loss,
            reason = "só é negativo numa decisão recusada, que `negotiate_on` já devolveu como erro"
        )]
        let physical = device.physical_formats[decision.physical_format_index as usize];
        StartPlan {
            rate: decision.sample_rate,
            physical,
            mode: inner.mode,
            ceiling: inner.ceiling,
            from_frame,
            volume_before,
            acquiring,
            watch,
            seen_generations,
            device,
        }
    }

    /// Da tomada do device ao primeiro trecho da faixa no ring. Cada etapa diz de quem é a falha: a do device não
    /// pode marcar a faixa.
    fn prepare_sound(
        &self,
        inner: &mut EngineInner,
        hogged: &mut HoggedDevice,
        mut source: AudioSource,
        start: &StartPlan,
    ) -> Result<(PreparedSound, VolumeStart), PlayFailure> {
        self.take_device(inner, hogged, start)
            .map_err(PlayFailure::Device)?;
        let (volume_plan, volume) = self
            .write_start_volume(inner, hogged, start)
            .map_err(PlayFailure::Device)?;
        let delivery = Self::choose_delivery(hogged, source.format(), inner.tuning.clone())
            .map_err(PlayFailure::Device)?;
        Self::prepare_decoder(&mut source, &delivery.decoded, start.from_frame)
            .map_err(PlayFailure::Track)?;
        let (playback, producer) = self
            .start_producer(source, hogged, &delivery, start.from_frame)
            .map_err(PlayFailure::Device)?;
        self.wait_for_prefill(&playback);
        let sound = PreparedSound {
            delivery,
            playback,
            producer,
            volume_plan,
        };
        Ok((sound, volume))
    }

    /// Hog, rate e formato, nesta ordem, dentro do `HoggedDevice`. No compartilhado, só o rate.
    fn take_device(
        &self,
        inner: &mut EngineInner,
        hogged: &mut HoggedDevice,
        start: &StartPlan,
    ) -> Result<(), String> {
        let acquired = match start.mode {
            OutputMode::Exclusive => hogged.acquire(&start.device, start.rate, &start.physical),
            OutputMode::Shared => {
                let acquired = hogged.acquire_shared(&start.device, start.rate, &start.physical);
                if let Some(rate_before) = hogged.shared_rate_before() {
                    Self::record_shared_session(inner, &start.device, rate_before, start.rate);
                }
                acquired
            }
        };
        acquired?;
        self.timings.record(Phase::Acquire, start.acquiring);
        Ok(())
    }

    /// Com o device já nosso, logo depois do formato: a escrita sai aqui, na ordem de
    /// sempre. A conferência, que precisa de 30 ms para poder discordar, fica para antes do
    /// start (`confirm_device`) — nenhuma amostra sai antes dela —, e a espera corre junto com o prefill. A
    /// publicação no `SharedStatus` fica para o fim da partida, quando nada mais pode falhar.
    fn write_start_volume(
        &self,
        inner: &EngineInner,
        hogged: &mut HoggedDevice,
        start: &StartPlan,
    ) -> Result<(VolumePlan, VolumeStart), String> {
        let device = &start.device;
        let applying_volume = Instant::now();
        let (volume_live, _) = live_volume(device.id);
        let volume_now = VolumeAnswer {
            adjustable: has_adjustable_volume(device.id),
            readable: volume_live.is_some(),
        };
        // No compartilhado não há teto, e a troca de modo não muda o volume que se ouve (ADR 0005). Se o ouvinte já
        // baixou o do device, vale o dele.
        let held_by_ceiling = inner.held_by_ceiling.iter().find(|held| {
            start.mode == OutputMode::Shared
                && held.is_for(&device.uid)
                && volume_live.is_none_or(|live| f64::from(live) > held.request.value)
        });
        let asked_here = inner
            .volume
            .as_ref()
            .filter(|requested| requested.is_for(&device.uid));
        let requested = asked_here.or(held_by_ceiling).or(inner.volume.as_ref());
        let target = Target {
            uid: &device.uid,
            name: &device.name,
            access: VolumeAccess::from_answers(start.volume_before, volume_now),
            mode: start.mode,
            ceiling: start.ceiling,
        };
        let plan = requested_volume::plan(requested, target)?;
        let request = requested
            .filter(|_| plan.applies)
            .map(|requested| &requested.request);
        let volume = begin_volume(start.mode, hogged, device, request, start.ceiling)?;
        self.timings.record(Phase::Volume, applying_volume);
        Ok((plan, volume))
    }

    fn choose_delivery(
        hogged: &HoggedDevice,
        file_format: FileFormat,
        tuning: Option<Curve>,
    ) -> Result<Delivery, String> {
        let stream = hogged.stream_format();
        if stream.mFormatID != audio_hal::ffi::kAudioFormatLinearPCM {
            return Err("o device não está em PCM linear; não vou alimentá-lo".to_string());
        }

        let (client, non_interleaved) = client_format_for(&stream, file_format.sample_rate);
        let check = format::validate_interleaved_format(
            client.mBitsPerChannel,
            client.mBytesPerFrame,
            client.mChannelsPerFrame,
        );
        if !check.ok {
            return Err(format!(
                "formato de entrega inconsistente: {}",
                check.reason
            ));
        }

        // A afinação muda o que o decodificador entrega: float32, para o filtro trabalhar sem
        // desempacotar inteiro e sem perder resolução no caminho. Sem afinação a entrega
        // continua sendo exatamente o formato do device, e nenhum byte é tocado entre o
        // decodificador e o DAC.
        let (decoded, delivered) = match tuning {
            Some(_) => (float_delivery_for(&client), file_format.through_float32()),
            None => (client, file_format),
        };
        Ok(Delivery {
            file_format,
            tuning,
            decoded,
            delivered,
            client,
            non_interleaved,
        })
    }

    fn prepare_decoder(
        source: &mut AudioSource,
        decoded: &AudioStreamBasicDescription,
        from_frame: u64,
    ) -> Result<(), String> {
        source.set_client_format(decoded)?;
        // O decodificador pode ajustar o que aceitou. Divergência aqui é a diferença entre
        // silêncio e ruído em volume total.
        let effective = source.effective_client_format()?;
        assert_same_delivery(&effective, decoded)?;

        // Depois do formato de entrega e antes da produtora: a primeira leitura já é o frame
        // pedido. Do início, nem chama, e o caminho de sempre fica o mesmo. No modo afinado o
        // filtro recomeça vazio aqui, e a cauda do que tocou antes se perde.
        if from_frame > 0 {
            source.seek(from_frame.cast_signed())?;
        }
        Ok(())
    }

    /// Abre o ring e põe a thread a enchê-lo. Filtro que não se desenha é erro de partida, não de faixa: o arquivo
    /// está bom, quem não serve é a curva ou o formato do device.
    fn start_producer(
        &self,
        mut source: AudioSource,
        hogged: &HoggedDevice,
        delivery: &Delivery,
        from_frame: u64,
    ) -> Result<(Arc<Playback>, Producer), String> {
        let client = &delivery.client;
        let device_bytes_per_frame = client.mBytesPerFrame as usize;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "o rate, da faixa ou do device, é positivo e cabe de sobra num `usize`"
        )]
        let ring_bytes = client.mSampleRate as usize * device_bytes_per_frame * 2;
        self.status.set_track_from(
            source.total_frames(),
            delivery.file_format.sample_rate,
            from_frame,
        );
        let playback = Arc::new(Playback::new(
            ring_bytes,
            client,
            delivery.non_interleaved,
            hogged.frames_in_flight(),
            Arc::clone(&self.status),
        ));

        let tuned = match &delivery.tuning {
            None => None,
            Some(curve) => {
                let (processor, quantizer) = build_tuning(curve, client)?;
                Some(TunedProduction {
                    processor,
                    quantizer,
                    channels: client.mChannelsPerFrame as usize,
                    device_bytes_per_frame,
                })
            }
        };

        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let playback = Arc::clone(&playback);
            let stop = Arc::clone(&stop);
            let status = Arc::clone(&self.status);
            std::thread::spawn(move || {
                let produced = match tuned {
                    None => produce_direct(&mut source, &playback, &stop, device_bytes_per_frame),
                    Some(production) => {
                        produce_tuned(&mut source, &playback, &stop, &status, production)
                    }
                };
                // Parada a pedido, a leitura também fica pela metade. Aí ninguém lê o aviso: ele só vale
                // na faixa que tocou até o fim.
                if let Some(warning) = source.early_end(produced.err().as_deref()) {
                    playback.early_end.get_or_init(|| warning);
                }
                playback.mark_producer_done();
            })
        };
        Ok((playback, Producer { stop, thread }))
    }

    /// Deixa o buffer encher antes de abrir o fluxo, para o começo não sair picotado.
    fn wait_for_prefill(&self, playback: &Playback) {
        let prefilling = Instant::now();
        let half = playback.ring.capacity() / 2;
        for _ in 0..200 {
            if playback.ring.available_to_read() >= half || playback.producer_is_done() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.timings.record(Phase::Prefill, prefilling);
    }

    /// A conferência do device vem por último: nada mais o configura, e só o start falta para sair som.
    /// No compartilhado a conversão é aceita, e a tela não promete bit-perfect (ADR 0005).
    fn confirm_device(
        &self,
        hogged: &mut HoggedDevice,
        start: &StartPlan,
        volume: VolumeStart,
        delivered: &FileFormat,
    ) -> Result<VolumeOutcome, String> {
        let confirming_volume = Instant::now();
        // Preparar o som leva tempo. Sem escrita à espera, o volume pode ter subido desde a decisão, e ela é refeita.
        let volume = match volume {
            VolumeStart::Decided(_) => {
                begin_volume(start.mode, hogged, &start.device, None, start.ceiling)?
            }
            pending @ VolumeStart::Pending { .. } => pending,
        };
        let outcome = finish_apply_volume(hogged, volume)?;
        match start.mode {
            OutputMode::Exclusive => hogged.confirm_assumed(delivered)?,
            OutputMode::Shared => {}
        }
        self.timings.record(Phase::Volume, confirming_volume);
        Ok(outcome)
    }

    fn start_callback(
        &self,
        hogged: &mut HoggedDevice,
        playback: &Arc<Playback>,
    ) -> Result<(), String> {
        let starting = Instant::now();
        let started = hogged.start(Arc::clone(playback));
        self.timings.record(Phase::Start, starting);
        started
    }

    /// O que a partida montou passa ao engine, e a tela fica sabendo.
    fn publish_start(
        &self,
        inner: &mut EngineInner,
        hogged: HoggedDevice,
        start: StartPlan,
        sound: PreparedSound,
    ) {
        let PreparedSound {
            delivery,
            playback,
            producer,
            volume_plan,
        } = sound;
        let device_id = hogged.device_id();
        let (scalar, muted) = self.probe.volume(device_id);
        self.status.set_muted(muted.unwrap_or(false));
        let channels = delivery.client.mChannelsPerFrame;
        // Sem listeners, uma mudança feita no aparelho passaria despercebida.
        let unwatched = start.watch.is_none() && has_level_control(device_id);
        let volume = if unwatched || has_level_per_channel(device_id, channels) {
            VolumeLevel::Unreadable
        } else {
            volume_level(device_id, scalar, muted)
        };
        let sound_path = SoundPath {
            lossy: delivery.file_format.bit_depth().is_none(),
            tuned: delivery.tuning.is_some(),
            mode: start.mode,
            output: audio_hal::device::output_kind(device_id),
            channels,
            volume,
        };
        if volume_plan.forgets {
            inner.volume = None;
        } else if volume_plan.applies
            && let Some(requested) = inner.volume.as_mut()
        {
            requested.mark_delivered();
        }
        inner
            .held_by_ceiling
            .retain(|held| !held.is_for(&start.device.uid));
        inner.origin_frame = start.from_frame;
        inner.start_frame = 0;
        inner.rate_changed_outside = false;
        inner.client = Some(delivery.client);
        self.status.set_hog_held(!hogged.is_shared());
        inner.hogged = Some(hogged);
        inner.playback = Some(playback);
        inner.producer = Some(producer);
        (inner.watch_seen, inner.volume_seen) = start.seen_generations.unwrap_or_default();
        inner.watch = start.watch;
        inner.watchdog = None;
        inner.last_live_check = None;
        self.status.set_device_suspect(false);
        self.status.set_sound_path(Some(sound_path));
        self.status.clear_problem();
        if let Some(warning) = volume_plan.warning {
            self.status.publish_problem(warning);
        }
    }

    /// Prepara tudo como o `play`, menos o IOProc, e devolve o que o consumidor de disco
    /// precisa. Usado pelo `--dump`.
    pub fn start_offline(&self) -> Result<(Arc<Playback>, AudioStreamBasicDescription), String> {
        let mut inner = self.lock();
        let target = next_state(inner.state, Command::Play).map_err(|e| e.message.to_string())?;
        let from = start_position(&inner);
        self.start_common(&mut inner, false, from)
            .map_err(PlayFailure::into_message)?;
        let playback = inner
            .playback
            .clone()
            .ok_or_else(|| "playback não foi criado".to_string())?;
        let client = inner
            .client
            .ok_or_else(|| "formato de entrega não foi definido".to_string())?;
        inner.state = target;
        self.status.set_state(target);
        Ok((playback, client))
    }

    fn stop_and_release(&self, inner: &mut EngineInner) -> Result<(), String> {
        // Separados antes, porque o de agora, se também não disser o dono, já acabou de ser tentado. Devolvidos
        // depois de a faixa parar: um deles pode ser o próprio device em que ela toca.
        let late = std::mem::take(&mut inner.owner_unknown);
        let released = self.release_device(inner, true);
        let returned = inner.return_late_devices(late);
        released.and(returned)
    }

    /// `adopt_volume` falso quando o volume do device não deve virar o pedido da próxima faixa: quem
    /// solta é a troca de modo ou o compartilhado (`release_at_position`).
    fn release_device(&self, inner: &mut EngineInner, adopt_volume: bool) -> Result<(), String> {
        self.status.set_sound_path(None);
        if let Some(hogged) = inner.hogged.as_mut() {
            hogged.stop();
        }
        if let Some(producer) = inner.producer.take() {
            producer.stop();
        }
        // A última chance de ver uma mudança de volume cuja notificação não chegou: a
        // restauração devolve o volume de antes do hog, e a mudança se perderia.
        let exclusive = inner
            .hogged
            .as_ref()
            .filter(|hogged| hogged.baseline().is_some())
            .map(HoggedDevice::device_id);
        if let Some(device) = exclusive
            && adopt_volume
            && self.may_adopt_volume(inner, device)
        {
            self.adopt_live_volume(inner, device);
        }
        let restore = match inner.hogged.as_mut() {
            Some(hogged) => give_back(hogged, &mut inner.unrestored),
            None => Ok(()),
        };
        if let Some(device) = exclusive
            && let Some(held) = self.volume_that_was_held(inner, device)
        {
            inner.held_by_ceiling.push(held);
        }
        inner.playback = None;
        if let Some(hogged) = inner.hogged.take() {
            inner.keep_if_owner_unknown(hogged);
        }
        self.status.set_hog_held(false);
        inner.watch = None;
        inner.watchdog = None;
        restore
    }

    /// O volume da tela, se soltar `device` o deixou mais alto do que ela mostra, ou ainda vai deixar: o que não
    /// disse o dono volta depois.
    fn volume_that_was_held(
        &self,
        inner: &EngineInner,
        device: AudioObjectID,
    ) -> Option<RequestedVolume> {
        let shown = self.status.volume()?;
        let raised = self.probe.volume(device).0.is_some_and(|live| live > shown);
        let will_return = inner
            .hogged
            .as_ref()
            .is_some_and(HoggedDevice::owner_unknown);
        (raised || will_return)
            .then(|| RequestedVolume::read_from_device(shown, inner.device_uid()))
    }

    /// Descarta os campos da faixa carregada. Não toca no device: quem chama decide se e
    /// quando soltar o hardware, chamando `stop_and_release` — uma única responsável em vez
    /// de duas funções que precisam ser lidas juntas para confirmar que é seguro.
    fn teardown(inner: &mut EngineInner) {
        inner.start_frame = 0;
        inner.source = None;
        inner.track = None;
        inner.decision = None;
        inner.device = None;
        inner.client = None;
        inner.path = None;
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Engine {
    /// Rede de segurança para os caminhos que não passam por `shutdown` — uma exceção não
    /// tratada no app, por exemplo. Não cobre `kill -9`: nesse caso o sistema solta o hog
    /// sozinho, mas o sample rate fica trocado.
    fn drop(&mut self) {
        let mut inner = self.lock();
        #[expect(
            clippy::let_underscore_must_use,
            reason = "o `Drop` não tem a quem devolver o erro"
        )]
        let _ = self.stop_and_release(&mut inner);
        #[expect(
            clippy::let_underscore_must_use,
            reason = "o `Drop` não tem a quem devolver o erro"
        )]
        let _ = Self::end_shared_session(&mut inner);
    }
}

/// O que a partida decidiu com o device ainda livre. Nada disto muda até o som.
struct StartPlan {
    device: OutputDevice,
    rate: f64,
    physical: AudioStreamBasicDescription,
    mode: OutputMode,
    ceiling: f64,
    from_frame: u64,
    volume_before: VolumeAnswer,
    /// A aquisição se mede desde o registro dos avisos.
    acquiring: Instant,
    watch: Option<Arc<WatchState>>,
    /// As gerações do device e do volume de antes da aquisição.
    seen_generations: Option<(u64, u64)>,
}

/// Os formatos no caminho da faixa, do arquivo ao callback.
struct Delivery {
    file_format: FileFormat,
    tuning: Option<Curve>,
    /// O que o decodificador entrega.
    decoded: AudioStreamBasicDescription,
    /// O que o device tem de preservar: o formato do arquivo ou, no modo afinado, float32.
    delivered: FileFormat,
    /// O do callback, mas intercalado, que é como o ring guarda.
    client: AudioStreamBasicDescription,
    /// O callback ainda separa os canais.
    non_interleaved: bool,
}

/// A faixa pronta para sair: faltam a conferência do device e o callback.
struct PreparedSound {
    delivery: Delivery,
    playback: Arc<Playback>,
    producer: Producer,
    volume_plan: VolumePlan,
}

/// A thread que lê a faixa e enche o ring.
struct Producer {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Producer {
    /// Só volta com a thread encerrada. Quem abandona a partida ou solta o device tem de chamar isto: sem o
    /// pedido, ela esperaria para sempre por espaço num ring que ninguém mais esvazia.
    fn stop(self) {
        let Self { stop, thread } = self;
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        #[expect(
            clippy::let_underscore_must_use,
            reason = "um pânico da produtora não pode impedir a soltura do device nem mudar o erro da partida"
        )]
        let _ = thread.join();
    }
}

/// Espera o device tocar o que já recebeu, com o callback mandando silêncio. Se ele sumiu ou parou de
/// pedir, desiste no prazo: a pausa segura o engine, e não pode travá-lo.
fn wait_for_drain(playback: &Playback, sample_rate: f64) {
    let limit = drain_limit(playback.frames_in_flight, sample_rate);
    let started = Instant::now();
    while !playback.has_drained() && started.elapsed() < limit {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Até quando a pausa espera que saiam os `in_flight` frames que o device guarda.
fn drain_limit(in_flight: u64, sample_rate: f64) -> std::time::Duration {
    use std::time::Duration;
    /// O silêncio sai em blocos. Se o device guarda pouco mais que um, são três até a música sair.
    const TIMES_IN_FLIGHT: u32 = 3;
    const SLACK: Duration = Duration::from_millis(100);
    /// O que o device guardar além disto se perde na pausa: o ouvinte não pode esperar mais por ela.
    const LONGEST: Duration = Duration::from_secs(1);
    #[expect(
        clippy::cast_precision_loss,
        reason = "são poucos segundos de frames, no máximo"
    )]
    let in_flight = in_flight as f64 / sample_rate;
    Duration::try_from_secs_f64(in_flight).map_or(LONGEST, |in_flight| {
        in_flight
            .saturating_mul(TIMES_IN_FLIGHT)
            .saturating_add(SLACK)
            .min(LONGEST)
    })
}

/// O device retido é do modo compartilhado.
fn holding_shared(inner: &EngineInner) -> bool {
    inner.hogged.as_ref().is_some_and(HoggedDevice::is_shared)
}

/// `None` também quando a faixa já saiu da fila: o aviso não interessa a mais ninguém.
fn early_end(inner: &EngineInner) -> Option<String> {
    if inner.state != PlayerState::Finished {
        return None;
    }
    if let Some(id) = inner.loaded_entry
        && !inner.queue.iter().any(|entry| entry.id == id)
    {
        return None;
    }
    inner.playback.as_ref()?.early_end.get().cloned()
}

fn describe_track(source: &AudioSource, device: &OutputDevice) -> LoadedTrack {
    let format = source.format();
    LoadedTrack {
        sample_rate: format.sample_rate,
        bit_depth: format.bit_depth(),
        bitrate_kbps: format.bitrate_kbps(),
        channels: format.channels,
        codec: source.codec_name().to_string(),
        device_name: device.name.clone(),
        #[expect(
            clippy::cast_precision_loss,
            reason = "a contagem de frames fica muito abaixo de 2^53, até onde o `f64` é exato"
        )]
        total_seconds: source.total_frames() as f64 / format.sample_rate,
    }
}

/// Onde a próxima partida começa. Só a faixa carregada guarda posição: tocar de novo depois do
/// fim recomeça do zero.
fn start_position(inner: &EngineInner) -> u64 {
    if inner.state == PlayerState::Loaded {
        inner.start_frame
    } else {
        0
    }
}

/// O balanço conta como volume: ele abaixa um dos lados.
fn volume_generation(watch: &WatchState) -> u64 {
    watch.generation(Watched::Volume)
        + watch.generation(Watched::Mute)
        + watch.generation(Watched::Balance)
}

/// O volume do device para o veredito, a partir do que foi lido dele. O pedido pelo ouvinte não serve: pode
/// não ter chegado lá. `None` é o controle que não existe ou não respondeu.
fn volume_level(device: AudioObjectID, scalar: Option<f32>, muted: Option<bool>) -> VolumeLevel {
    if muted.is_none() && has_mute_control(device) {
        return VolumeLevel::Unreadable;
    }
    let muted = muted.unwrap_or(false);
    let decibels = || live_decibels(device);
    let balance = || live_balance(device);
    if let Some(scalar) = scalar {
        return VolumeLevel::at(scalar, muted, decibels, balance);
    }
    if has_volume_control(device) {
        return VolumeLevel::Unreadable;
    }
    match VolumeLevel::at(1.0, muted, decibels, balance) {
        VolumeLevel::Full => VolumeLevel::NoControl,
        lowered @ (VolumeLevel::NoControl
        | VolumeLevel::Unreadable
        | VolumeLevel::Muted
        | VolumeLevel::BelowFull
        | VolumeLevel::FullWithGain
        | VolumeLevel::Unbalanced) => lowered,
    }
}

/// A negociação da carga e a da partida são a mesma: a diferença é só como cada uma classifica a
/// recusa. `Err` traz o motivo.
fn negotiate_on(
    device: &OutputDevice,
    file_format: &FileFormat,
    mode: OutputMode,
    exclusive_route: Route,
) -> Result<Decision, String> {
    let decision = match mode {
        OutputMode::Exclusive => format::negotiate(file_format, exclusive_route, &device.caps),
        OutputMode::Shared => {
            let family = device
                .current_family
                .ok_or("não consegui ler o formato atual do device")?;
            format::negotiate_shared(file_format, exclusive_route, &device.caps, family)
        }
    };
    if decision.play {
        Ok(decision)
    } else {
        Err(decision.reason)
    }
}

/// Devolve o device ao que era. O que ficar noutro formato entra em `unrestored`, para o `shutdown`
/// conferir.
fn give_back(hogged: &mut HoggedDevice, unrestored: &mut Vec<Unrestored>) -> Result<(), String> {
    let restored = hogged.finish();
    // O que ainda espera a volta não ficou noutro formato: ele nem foi escrito.
    if let Err(error) = &restored
        && !hogged.owner_unknown()
    {
        unrestored.extend(hogged.unrestored(error.clone()));
    }
    restored
}

/// O decodificador entrega sempre intercalado, que é como o ring buffer guarda; o IOProc
/// desintercala se o device pedir assim.
///
/// O tamanho do frame vem do próprio device, nunca de bitsPerChannel/8: um formato pode
/// carregar amostras de 24 bits em containers de 32, e presumir empacotamento faria o
/// decodificador produzir um passo e o IOProc ler outro — ruído branco, não música.
/// Quantos frames a produtora processa por vez no modo afinado. Não é latência de saída — o
/// ring buffer fica entre isto e o DAC — só o tamanho do bloco da convolução.
const TUNED_BLOCK_FRAMES: usize = 8192;

struct TunedProduction {
    processor: Processor,
    quantizer: Quantizer,
    channels: usize,
    device_bytes_per_frame: usize,
}

/// Entrega em float32 intercalado, mantendo taxa e canais do device. É o formato em que o
/// filtro trabalha; o que sai dele volta para o formato do device no `Quantizer`.
fn float_delivery_for(client: &AudioStreamBasicDescription) -> AudioStreamBasicDescription {
    let mut delivery = *client;
    delivery.mFormatFlags = audio_hal::ffi::kAudioFormatFlagIsFloat
        | audio_hal::ffi::kAudioFormatFlagIsPacked
        | audio_hal::ffi::kAudioFormatFlagsNativeEndian;
    delivery.mBitsPerChannel = 32;
    delivery.mBytesPerFrame = 4 * client.mChannelsPerFrame;
    delivery.mBytesPerPacket = delivery.mBytesPerFrame;
    delivery.mFramesPerPacket = 1;
    delivery
}

/// O formato de destino da requantização, lido do que o device de fato publica — nunca
/// deduzido de `bitsPerChannel / 8`, porque amostras de 24 bits moram em containers de 32.
fn output_format_for(client: &AudioStreamBasicDescription) -> OutputFormat {
    let is_float = client.mFormatFlags & audio_hal::ffi::kAudioFormatFlagIsFloat != 0;
    OutputFormat {
        sample_type: if is_float {
            format::SampleType::Float
        } else {
            format::SampleType::Integer
        },
        bits_per_channel: client.mBitsPerChannel,
        bytes_per_sample: client.mBytesPerFrame / client.mChannelsPerFrame,
    }
}

fn build_tuning(
    curve: &Curve,
    client: &AudioStreamBasicDescription,
) -> Result<(Processor, Quantizer), String> {
    // Normaliza aqui, e não na entrada: ganho positivo em digital satura, e o único jeito de
    // realizar a forma da curva é descer tudo até o pico encostar em 0 dBFS.
    let fir = design(&curve.normalized(), client.mSampleRate, DEFAULT_TAPS)?;
    let processor = Processor::new(&fir, client.mChannelsPerFrame as usize, TUNED_BLOCK_FRAMES)?;
    // A semente vem do relógio para que duas execuções não somem exatamente o mesmo ruído de
    // dither ao mesmo material — o que o tornaria, na prática, parte do sinal.
    #[expect(
        clippy::disallowed_methods,
        reason = "a semente do dither tem de mudar a cada execução, e só o relógio dá isso aqui"
    )]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "os 64 bits baixos dos nanossegundos bastam para uma semente"
    )]
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x2545_F491_4F6C_DD1D, |d| d.as_nanos() as u64);
    let quantizer = Quantizer::new(output_format_for(client), seed)?;
    Ok((processor, quantizer))
}

/// Escreve tudo no ring, cedendo a vez enquanto o consumidor não abre espaço. Devolve `false`
/// se a parada foi pedida no meio.
fn write_all_to_ring(playback: &Playback, stop: &AtomicBool, bytes: &[u8]) -> bool {
    let mut written = 0usize;
    while written < bytes.len() {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        written += playback.ring.write(&bytes[written..]);
        if written < bytes.len() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    true
}

/// Sem afinação: do decodificador para o ring, sem tocar em nenhum byte. `Err` quando a leitura
/// falha no meio.
fn produce_direct(
    source: &mut AudioSource,
    playback: &Playback,
    stop: &AtomicBool,
    bytes_per_frame: usize,
) -> Result<(), String> {
    let mut chunk = vec![0u8; 64 * 1024];
    #[expect(clippy::cast_possible_truncation, reason = "o bloco tem 64 KiB")]
    let frames_per_chunk = (chunk.len() / bytes_per_frame) as u32;
    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
        let got = source.read(&mut chunk, frames_per_chunk)?;
        if got == 0 {
            break;
        }
        let bytes = got as usize * bytes_per_frame;
        if !write_all_to_ring(playback, stop, &chunk[..bytes]) {
            break;
        }
    }
    Ok(())
}

/// Modo afinado: decodificador em float32, filtro, volta ao formato do device, ring. `Err` quando a
/// leitura, o filtro ou a volta ao formato falha no meio.
fn produce_tuned(
    source: &mut AudioSource,
    playback: &Playback,
    stop: &AtomicBool,
    status: &SharedStatus,
    mut production: TunedProduction,
) -> Result<(), String> {
    let channels = production.channels;
    let mut raw = vec![0u8; TUNED_BLOCK_FRAMES * channels * 4];
    let mut samples = vec![0f32; TUNED_BLOCK_FRAMES * channels];
    let mut out = vec![0u8; TUNED_BLOCK_FRAMES * production.device_bytes_per_frame];
    let mut published_clips = 0u64;
    let mut read = Ok(());

    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        #[expect(clippy::cast_possible_truncation, reason = "a constante vale 8192")]
        let got = match source.read(&mut raw, TUNED_BLOCK_FRAMES as u32) {
            Ok(0) => break,
            Ok(got) => got,
            // O filtro ainda responde às últimas amostras que chegaram: a cauda sai antes do erro.
            Err(error) => {
                read = Err(error);
                break;
            }
        };
        let count = got as usize * channels;
        decode_float32(&raw[..count * 4], &mut samples[..count]);

        if !filter_and_write(
            playback,
            stop,
            &mut production,
            &mut samples[..count],
            &mut out,
        )? {
            return Ok(());
        }
        published_clips = publish_clips(status, &production, published_clips);
    }

    // A cauda é a resposta do filtro às últimas amostras da faixa. Sem drenar, o fim é cortado
    // — não o silêncio depois dele, mas o decaimento das últimas notas.
    let tail = production.processor.tail_frames();
    let mut drained = 0usize;
    while drained < tail {
        let frames = (tail - drained).min(TUNED_BLOCK_FRAMES);
        let count = frames * channels;
        production.processor.drain_tail(&mut samples[..count]);
        let bytes = production.quantizer.write(&samples[..count], &mut out)?;
        if !write_all_to_ring(playback, stop, &out[..bytes]) {
            return Ok(());
        }
        drained += frames;
    }
    publish_clips(status, &production, published_clips);
    read
}

fn decode_float32(raw: &[u8], samples: &mut [f32]) {
    let (words, _) = raw.as_chunks::<4>();
    for (sample, bytes) in samples.iter_mut().zip(words) {
        *sample = f32::from_le_bytes(*bytes);
    }
}

/// Devolve `false` se a parada foi pedida no meio, como `write_all_to_ring`.
fn filter_and_write(
    playback: &Playback,
    stop: &AtomicBool,
    production: &mut TunedProduction,
    samples: &mut [f32],
    out: &mut [u8],
) -> Result<bool, String> {
    production.processor.process(samples)?;
    let bytes = production.quantizer.write(samples, out)?;
    Ok(write_all_to_ring(playback, stop, &out[..bytes]))
}

fn publish_clips(status: &SharedStatus, production: &TunedProduction, published: u64) -> u64 {
    let total = production.processor.clipped() + production.quantizer.clipped();
    if total > published {
        status.add_clipped(total - published);
    }
    total
}

/// O formato em que o decodificador entrega: o do callback, intercalado, no rate da faixa. Um device pode
/// dizer 96000,000001 Hz, e com esse rate o decodificador reamostraria a faixa inteira. Se a diferença não
/// for só ruído, o rate fica o do device, e no exclusivo quem julga é a conferência. A marca de não misturável
/// fica de fora: ela só vale para falar com o HAL.
pub(crate) fn client_format_for(
    stream: &AudioStreamBasicDescription,
    file_rate: f64,
) -> (AudioStreamBasicDescription, bool) {
    let non_interleaved =
        stream.mFormatFlags & audio_hal::ffi::kAudioFormatFlagIsNonInterleaved != 0;
    let mut client = without_mixing_flag(stream);
    if format::same_rate(stream.mSampleRate, file_rate) {
        client.mSampleRate = file_rate;
    }
    client.mFormatFlags &= !audio_hal::ffi::kAudioFormatFlagIsNonInterleaved;
    client.mFramesPerPacket = 1;
    client.mBytesPerFrame = if non_interleaved {
        stream.mBytesPerFrame * stream.mChannelsPerFrame
    } else {
        stream.mBytesPerFrame
    };
    client.mBytesPerPacket = client.mBytesPerFrame;
    (client, non_interleaved)
}

pub(crate) fn assert_same_delivery(
    effective: &AudioStreamBasicDescription,
    client: &AudioStreamBasicDescription,
) -> Result<(), String> {
    let float = audio_hal::ffi::kAudioFormatFlagIsFloat;
    if effective.mBitsPerChannel != client.mBitsPerChannel
        || effective.mBytesPerFrame != client.mBytesPerFrame
        || effective.mChannelsPerFrame != client.mChannelsPerFrame
        || (effective.mFormatFlags & float) != (client.mFormatFlags & float)
        || (effective.mSampleRate - client.mSampleRate).abs() > 0.5
    {
        return Err(
            "o decodificador vai entregar um formato diferente do que o device espera; \
             reproduzir assim geraria ruído"
                .to_string(),
        );
    }
    Ok(())
}

/// Lê o volume de fato assumido pelo hardware; sem isso, cai no valor que se tentou aplicar
/// (ainda a melhor estimativa) com decibéis marcados como desconhecidos via NaN.
fn read_applied(hogged: &HoggedDevice, fallback_scalar: f32) -> (f32, f64) {
    match hogged.read_volume() {
        Some((scalar, decibels)) => (scalar, decibels),
        None => (fallback_scalar, f64::NAN),
    }
}

/// A escrita de volume da aquisição: já decidida, ou escrita e à espera da conferência.
pub(crate) enum VolumeStart {
    Decided(VolumeOutcome),
    Pending {
        pending: PendingVolume,
        /// Um pedido explícito é garantia: se a conferência falhar, não toca.
        explicit: bool,
        previous_scalar: f32,
        /// O volume antes da escrita, para o aviso quando o teto não pega.
        current: f32,
    },
}

fn begin_volume(
    mode: OutputMode,
    hogged: &mut HoggedDevice,
    device: &OutputDevice,
    request: Option<&VolumeRequest>,
    ceiling: f64,
) -> Result<VolumeStart, String> {
    match mode {
        OutputMode::Exclusive => begin_apply_volume(hogged, device, request, ceiling),
        OutputMode::Shared => shared::begin_apply_shared_volume(hogged, device, request),
    }
}

/// Um pedido explícito é uma garantia: se não der para cumprir, é melhor não tocar do que
/// tocar mais alto do que se pediu. Já o teto é uma rede de proteção — não havendo controle
/// de volume, ou falhando a escrita, avisa e segue, que é o comportamento de sempre.
///
/// Esta é a primeira metade: decide e escreve. A conferência é `finish_apply_volume`.
pub(crate) fn begin_apply_volume(
    hogged: &mut HoggedDevice,
    device: &OutputDevice,
    request: Option<&VolumeRequest>,
    ceiling: f64,
) -> Result<VolumeStart, String> {
    if let Some(request) = request {
        return begin_explicit_volume(hogged, device, request);
    }

    // O teto decide sobre o volume lido agora, não sobre o que havia antes de tomar o
    // device: entre uma coisa e outra o usuário pode ter mexido no volume, e a
    // reconfiguração do device também pode alterá-lo. Uma proteção que age sobre leitura
    // velha não protege.
    let current = hogged
        .read_volume()
        .map_or(device.volume, |(scalar, _)| scalar);
    if current < 0.0 {
        return Ok(VolumeStart::Decided(VolumeOutcome {
            scalar: -1.0,
            decibels: f64::NAN,
            previous_scalar: current,
            lowered_by_ceiling: false,
            warning: None,
        }));
    }

    let decision = apply_ceiling(f64::from(current), ceiling);
    if !decision.apply {
        let (applied_scalar, applied_decibels) = read_applied(hogged, current);
        return Ok(VolumeStart::Decided(VolumeOutcome {
            scalar: applied_scalar,
            decibels: applied_decibels,
            previous_scalar: current,
            lowered_by_ceiling: false,
            warning: None,
        }));
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "o HAL recebe o volume em `f32`"
    )]
    match hogged.begin_volume(decision.scalar as f32) {
        Ok(pending) => Ok(VolumeStart::Pending {
            pending,
            explicit: false,
            previous_scalar: current,
            current,
        }),
        Err(error) => Ok(VolumeStart::Decided(ceiling_not_applied(
            hogged, current, &error,
        ))),
    }
}

/// O pedido explícito, igual nos dois modos: escrito agora e conferido antes do start.
fn begin_explicit_volume(
    hogged: &mut HoggedDevice,
    device: &OutputDevice,
    request: &VolumeRequest,
) -> Result<VolumeStart, String> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "o HAL recebe o volume em `f32`"
    )]
    let scalar = match request.unit {
        VolumeUnit::Percent => request.value as f32,
        VolumeUnit::Decibels => hogged
            .decibels_to_scalar(request.value)
            .ok_or("este device não converte decibéis; use porcentagem")?,
    };
    let pending = hogged.begin_volume(scalar)?;
    Ok(VolumeStart::Pending {
        pending,
        explicit: true,
        previous_scalar: device.volume,
        current: device.volume,
    })
}

/// A segunda metade: confere a escrita de `begin_apply_volume` e lê o que o device assumiu.
pub(crate) fn finish_apply_volume(
    hogged: &HoggedDevice,
    start: VolumeStart,
) -> Result<VolumeOutcome, String> {
    let (pending, explicit, previous_scalar, current) = match start {
        VolumeStart::Decided(outcome) => return Ok(outcome),
        VolumeStart::Pending {
            pending,
            explicit,
            previous_scalar,
            current,
        } => (pending, explicit, previous_scalar, current),
    };
    if hogged.confirm_volume(&pending) {
        let (applied_scalar, applied_decibels) = read_applied(hogged, pending.target());
        return Ok(VolumeOutcome {
            scalar: applied_scalar,
            decibels: applied_decibels,
            previous_scalar,
            lowered_by_ceiling: !explicit,
            warning: None,
        });
    }
    let error = "o device não assumiu o volume pedido; não vou tocar sem essa garantia";
    if explicit {
        return Err(error.to_string());
    }
    Ok(ceiling_not_applied(hogged, current, error))
}

/// O teto é rede de proteção, não garantia: não conseguir baixar não pode abortar a
/// reprodução, ao contrário de um pedido explícito falhar. O texto do erro vai no aviso para
/// não ficar indistinguível de "já estava abaixo do teto".
fn ceiling_not_applied(hogged: &HoggedDevice, current: f32, error: &str) -> VolumeOutcome {
    let (applied_scalar, applied_decibels) = read_applied(hogged, current);
    VolumeOutcome {
        scalar: applied_scalar,
        decibels: applied_decibels,
        previous_scalar: current,
        lowered_by_ceiling: false,
        warning: Some(format!(
            "volume em {:.0}% e não consegui baixá-lo ({error})",
            current * 100.0
        )),
    }
}

/// Apoio aos testes que simulam a perda do device sem hardware.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    #![expect(
        clippy::cast_possible_truncation,
        reason = "as contagens destes testes são pequenas"
    )]
    #![expect(
        clippy::expect_used,
        reason = "é apoio a teste, que tem de reprovar; o clippy só o reconhece sob `cfg(test)` sozinho"
    )]

    use super::{
        Arc, AudioObjectID, AudioSource, AudioStreamBasicDescription, DeviceProbe, Engine,
        HoggedDevice, LiveSignals, Mutex, OutputDevice, OutputMode, Playback, PlayerState,
        WatchState, Watched, format,
    };

    type Action = Box<dyn Fn() + Send>;

    /// Sinais ao vivo que o teste controla, contando as leituras.
    #[derive(Clone)]
    #[expect(
        missing_debug_implementations,
        reason = "guarda uma closure, que não implementa `Debug`"
    )]
    pub struct FakeProbe {
        signals: Arc<Mutex<LiveSignals>>,
        signal_reads: Arc<std::sync::atomic::AtomicUsize>,
        volume: Arc<Mutex<(Option<f32>, Option<bool>)>>,
        volume_reads: Arc<std::sync::atomic::AtomicUsize>,
        default_output: Arc<Mutex<Option<OutputDevice>>>,
        default_output_reads: Arc<std::sync::atomic::AtomicUsize>,
        output_watch: Arc<WatchState>,
        /// Os sinais que o device passa a ter quando a saída padrão é lida: o fone que some
        /// enquanto ela assenta.
        signals_on_output_read: Arc<Mutex<Option<LiveSignals>>>,
        /// O que corre a cada leitura dos sinais, no meio do comando que os lê.
        on_signals_read: Arc<Mutex<Option<Action>>>,
        /// O device cuja volta a última leitura da saída padrão esperou.
        awaited_return: Arc<Mutex<Option<AudioObjectID>>>,
    }

    /// O id do device retido nos testes: o de um `HoggedDevice` que nunca passou por aquisição.
    pub const TEST_DEVICE: AudioObjectID = audio_hal::ffi::kAudioObjectUnknown;

    /// Uma saída sem formato atual legível: a negociação do compartilhado a recusa antes de
    /// qualquer chamada ao HAL.
    pub fn test_output(id: AudioObjectID, name: &str) -> OutputDevice {
        OutputDevice {
            id,
            stream_id: audio_hal::ffi::kAudioObjectUnknown,
            name: name.to_string(),
            uid: name.to_string(),
            caps: format::DeviceCaps::default(),
            physical_formats: Vec::new(),
            nominal_rate: 44_100.0,
            volume: 0.5,
            volume_adjustable: true,
            current_family: None,
        }
    }

    impl FakeProbe {
        pub fn set_default_output(&self, output: Option<OutputDevice>) {
            *self.default_output.lock().expect("sonda") = output;
        }

        /// O que o listener da saída padrão faria.
        pub fn notify_default_output(&self) {
            self.output_watch.record(Watched::DefaultOutput);
        }

        pub fn signals_on_output_read(&self, signals: LiveSignals) {
            *self.signals_on_output_read.lock().expect("sonda") = Some(signals);
        }

        pub fn when_signals_are_read(&self, action: impl Fn() + Send + 'static) {
            *self.on_signals_read.lock().expect("sonda") = Some(Box::new(action));
        }

        pub fn default_output_reads(&self) -> usize {
            self.default_output_reads
                .load(std::sync::atomic::Ordering::SeqCst)
        }

        pub fn awaited_return(&self) -> Option<AudioObjectID> {
            *self.awaited_return.lock().expect("sonda")
        }

        pub fn set_signals(&self, signals: LiveSignals) {
            *self.signals.lock().expect("sonda") = signals;
        }

        pub fn signal_reads(&self) -> usize {
            self.signal_reads.load(std::sync::atomic::Ordering::SeqCst)
        }

        pub fn set_volume(&self, scalar: Option<f32>, muted: Option<bool>) {
            *self.volume.lock().expect("sonda") = (scalar, muted);
        }

        pub fn volume_reads(&self) -> usize {
            self.volume_reads.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl DeviceProbe for FakeProbe {
        fn signals(&self, _device: AudioObjectID, _stream: AudioObjectID) -> LiveSignals {
            self.signal_reads
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let Some(action) = self.on_signals_read.lock().expect("sonda").as_ref() {
                action();
            }
            *self.signals.lock().expect("sonda")
        }

        fn volume(&self, _device: AudioObjectID) -> (Option<f32>, Option<bool>) {
            self.volume_reads
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.volume.lock().expect("sonda")
        }

        fn default_output(&self, returning_to: Option<AudioObjectID>) -> Option<OutputDevice> {
            self.default_output_reads
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.awaited_return.lock().expect("sonda") = returning_to;
            if let Some(signals) = self.signals_on_output_read.lock().expect("sonda").take() {
                self.set_signals(signals);
            }
            self.default_output.lock().expect("sonda").clone()
        }

        fn default_output_watch(&self) -> Option<Arc<WatchState>> {
            Some(Arc::clone(&self.output_watch))
        }
    }

    pub const TEST_PID: i32 = 4242;

    pub fn test_format() -> audio_domain::recovery::PhysicalFormat {
        audio_domain::recovery::PhysicalFormat {
            sample_rate: 44_100.0,
            format_id: audio_hal::ffi::kAudioFormatLinearPCM,
            flags: audio_hal::ffi::kAudioFormatFlagIsFloat,
            bits_per_channel: 32,
            channels: 2,
            bytes_per_frame: 8,
        }
    }

    pub fn healthy_signals() -> LiveSignals {
        LiveSignals {
            alive: Some(true),
            hog_owner: Some(TEST_PID),
            nominal_rate: Some(44_100.0),
            physical: Some(test_format()),
        }
    }

    pub fn dead_device_signals() -> LiveSignals {
        LiveSignals {
            alive: Some(false),
            ..healthy_signals()
        }
    }

    /// Um engine que retém um device de mentira, com a sonda e os listeners na mão do teste.
    pub fn engine_holding(state: PlayerState) -> (Engine, FakeProbe, Arc<WatchState>) {
        engine_holding_with_track(state, &audio_hal::fixtures::path("t44_16.flac"))
    }

    /// Uma sonda que começa com estes sinais, com o volume em 50%, sem mudo, e com a saída
    /// padrão no device retido.
    pub fn fake_probe(signals: LiveSignals) -> FakeProbe {
        FakeProbe {
            signals: Arc::new(Mutex::new(signals)),
            signal_reads: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            volume: Arc::new(Mutex::new((Some(0.5), Some(false)))),
            volume_reads: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            default_output: Arc::new(Mutex::new(Some(test_output(TEST_DEVICE, "a mesma saída")))),
            default_output_reads: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            output_watch: Arc::new(WatchState::new()),
            signals_on_output_read: Arc::new(Mutex::new(None)),
            on_signals_read: Arc::new(Mutex::new(None)),
            awaited_return: Arc::new(Mutex::new(None)),
        }
    }

    pub const ORIGIN: u64 = 10_000;
    pub const DELIVERED: u64 = 4_410;

    pub fn shared_signals() -> LiveSignals {
        LiveSignals {
            hog_owner: Some(-1),
            ..healthy_signals()
        }
    }

    /// Um engine tocando no compartilhado, com o ring tendo entregado `DELIVERED` frames a
    /// partir de `ORIGIN`.
    pub fn shared_engine(state: PlayerState) -> (Engine, FakeProbe, Arc<WatchState>) {
        let probe = fake_probe(shared_signals());
        let engine = Engine::with_probe(Box::new(probe.clone()));
        let watch = Arc::new(WatchState::new());
        engine.hold_for_test(state, test_baseline(), Arc::clone(&watch), &test_track());
        {
            let mut inner = engine.lock();
            inner.hogged = Some(HoggedDevice::with_shared_baseline_for_test(
                audio_domain::recovery::SharedBaseline {
                    nominal_rate: 44_100.0,
                    physical: test_format(),
                },
            ));
        }
        engine.status().set_hog_held(false);
        engine.hold_position_for_test(OutputMode::Shared);
        (engine, probe, watch)
    }

    /// O mesmo, segurando o hog no exclusivo.
    pub fn exclusive_engine(state: PlayerState) -> (Engine, FakeProbe, Arc<WatchState>) {
        let (engine, probe, watch) = engine_holding(state);
        engine.hold_position_for_test(OutputMode::Exclusive);
        (engine, probe, watch)
    }

    pub fn published_position(engine: &Engine) -> f64 {
        engine.status().elapsed_seconds() * 44_100.0
    }

    fn test_track() -> String {
        audio_hal::fixtures::path("t44_16.flac")
    }

    fn test_baseline() -> audio_domain::recovery::Baseline {
        audio_domain::recovery::Baseline {
            pid: TEST_PID,
            nominal_rate: 44_100.0,
            physical: test_format(),
        }
    }

    impl Engine {
        /// O modo, a faixa aberta, o device negociado e um ring que já entregou `DELIVERED`
        /// frames a partir de `ORIGIN`.
        fn hold_position_for_test(&self, mode: OutputMode) {
            /// Com o ring à frente do device: o que a produtora leu e ainda não saiu não conta.
            const WRITTEN: u64 = 8_820;
            let mut inner = self.lock();
            inner.mode = mode;
            self.status.set_output_mode(mode);
            inner.source = Some(AudioSource::open(&test_track()).expect("a fixture deveria abrir"));
            inner.device = Some(test_output(TEST_DEVICE, "device de teste"));
            let client = AudioStreamBasicDescription {
                mSampleRate: 44_100.0,
                mFormatID: audio_hal::ffi::kAudioFormatLinearPCM,
                mFormatFlags: audio_hal::ffi::kAudioFormatFlagIsFloat,
                mBytesPerPacket: 8,
                mFramesPerPacket: 1,
                mBytesPerFrame: 8,
                mChannelsPerFrame: 2,
                mBitsPerChannel: 32,
                mReserved: 0,
            };
            let playback = Playback::new(1 << 20, &client, false, 0, self.status());
            playback.ring.write(&vec![0u8; WRITTEN as usize * 8]);
            playback.ring.read(&mut vec![0u8; DELIVERED as usize * 8]);
            inner.playback = Some(Arc::new(playback));
            inner.origin_frame = ORIGIN;
            self.status.set_track_from(264_600, 44_100.0, ORIGIN);
        }
    }

    pub fn engine_holding_with_track(
        state: PlayerState,
        path: &str,
    ) -> (Engine, FakeProbe, Arc<WatchState>) {
        let probe = fake_probe(healthy_signals());
        let engine = Engine::with_probe(Box::new(probe.clone()));
        let watch = Arc::new(WatchState::new());
        engine.hold_for_test(state, test_baseline(), Arc::clone(&watch), path);
        (engine, probe, watch)
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::assert_is_empty,
        clippy::items_after_statements,
        reason = "o `assert!` confere só a presença, e os `use` ficam junto do que explicam"
    )]

    use super::testing::*;
    use super::*;

    #[test]
    fn engine_novo_comeca_em_idle() {
        let engine = Engine::new();
        assert_eq!(engine.state(), PlayerState::Idle);
    }

    #[test]
    fn ler_a_fila_nao_espera_um_comando_que_segura_o_engine() {
        let engine = Engine::new();
        engine.append_tracks(vec!["/tmp/a.flac".to_string()]);

        // Um comando restaurando ou adquirindo o device segura este lock por segundos.
        let comando = engine.lock();
        assert!(engine.try_queue_entries().is_none());
        drop(comando);

        assert_eq!(engine.try_queue_entries().map(|fila| fila.len()), Some(1));
    }

    #[test]
    fn arquivo_inexistente_falha_sem_mudar_de_estado() {
        // O arquivo é aberto antes de qualquer consulta ao device: um caminho inválido não
        // pode chegar perto do hardware.
        let engine = Engine::new();
        let erro = engine.load("/tmp/nao-existe-mesmo-12345.flac").unwrap_err();
        assert!(!erro.is_empty());
        assert_eq!(engine.state(), PlayerState::Idle);
    }

    #[test]
    fn play_sem_carregar_e_erro() {
        let engine = Engine::new();
        assert!(engine.play().is_err());
        assert_eq!(engine.state(), PlayerState::Idle);
    }

    #[test]
    fn pause_sem_tocar_e_erro() {
        let engine = Engine::new();
        assert!(engine.pause().is_err());
    }

    #[test]
    fn a_posicao_de_inicio_vale_ate_o_fim_exato_da_faixa() {
        let engine = Engine::new();
        engine.load_without_device_for_test(&audio_hal::fixtures::path("t44_16.flac"));
        let total = 6 * 44_100;

        assert!(engine.set_start_frame(total + 1).is_err());
        assert_eq!(engine.start_frame_for_test(), 0, "a recusa não muda nada");
        engine
            .set_start_frame(total)
            .expect("o fim exato é uma posição");
        assert_eq!(engine.start_frame_for_test(), total);
    }

    #[test]
    fn a_posicao_de_inicio_exige_a_faixa_carregada() {
        let engine = Engine::new();
        assert!(engine.set_start_frame(10).is_err());

        let (tocando, _sonda, _watch) = engine_holding(PlayerState::Playing);
        assert!(tocando.set_start_frame(10).is_err());
    }

    #[test]
    fn perder_o_device_no_exclusivo_esquece_a_posicao_de_inicio() {
        let (engine, sonda, _watch) = engine_holding(PlayerState::Finished);
        engine.lock().start_frame = 1_000;
        sonda.set_signals(dead_device_signals());
        engine.status().set_device_suspect(true);

        assert!(engine.recover().is_some());

        assert_eq!(engine.state(), PlayerState::Loaded);
        assert_eq!(engine.start_frame_for_test(), 0);
    }

    #[test]
    fn shutdown_de_engine_parado_e_inofensivo() {
        let engine = Engine::new();
        assert!(engine.shutdown().is_ok());
        assert_eq!(engine.state(), PlayerState::Idle);
    }

    #[test]
    fn append_preserva_ordem_e_incrementa_versao_uma_vez() {
        let engine = Engine::new();
        assert_eq!(
            engine.append_tracks(vec!["b.flac".to_string(), "a.wav".to_string()]),
            2
        );
        let entries = engine.queue_entries();
        let paths: Vec<&str> = entries.iter().map(|entry| entry.path.as_str()).collect();
        assert_eq!(paths, ["b.flac", "a.wav"]);
        assert!(entries.iter().all(|entry| entry.failure.is_none()));
        assert_eq!(engine.status().queue_len(), 2);
        assert_eq!(engine.status().queue_version(), 1);
    }

    #[test]
    fn cada_entrada_ganha_um_id_unico_e_crescente_mesmo_com_caminho_repetido() {
        let engine = Engine::new();
        engine.append_tracks(vec!["a.flac".to_string(), "a.flac".to_string()]);
        engine.append_tracks(vec!["b.flac".to_string()]);

        let ids: Vec<u64> = engine
            .queue_entries()
            .iter()
            .map(|entry| entry.id)
            .collect();
        assert_eq!(ids.len(), 3);
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "{ids:?}");
    }

    #[test]
    fn limpar_a_fila_nao_reaproveita_ids() {
        let engine = Engine::new();
        engine.append_tracks(vec!["a.flac".to_string()]);
        let antes = engine.queue_entries()[0].id;

        engine.clear_queue_entries();
        engine.append_tracks(vec!["a.flac".to_string()]);

        assert!(engine.queue_entries()[0].id > antes);
    }

    #[test]
    fn o_indice_de_um_id_acompanha_as_remocoes() {
        let engine = Engine::new();
        engine.append_tracks(vec![
            "a.flac".to_string(),
            "b.flac".to_string(),
            "c.flac".to_string(),
        ]);
        let ids: Vec<u64> = engine
            .queue_entries()
            .iter()
            .map(|entry| entry.id)
            .collect();

        engine
            .remove_queue_entry(0)
            .expect("deveria remover a primeira");

        assert_eq!(engine.queue_index_of(ids[0]), None);
        assert_eq!(engine.queue_index_of(ids[2]), Some(1));
    }

    #[test]
    fn remover_fora_do_intervalo_nao_muda_a_fila() {
        let engine = Engine::new();
        engine.append_tracks(vec!["a.flac".to_string()]);
        let before = engine.queue_entries();
        let version = engine.status().queue_version();

        assert!(engine.remove_queue_entry(7).is_err());
        assert_eq!(engine.queue_entries(), before);
        assert_eq!(engine.status().queue_version(), version);
    }

    /// Uma fila de duas faixas com a primeira tocando, e a produtora já sabendo que ela veio curta.
    fn engine_with_a_short_track() -> Engine {
        let (engine, _sonda, _watch) = exclusive_engine(PlayerState::Playing);
        engine.append_tracks(vec!["/tmp/a.flac".to_string(), "/tmp/b.flac".to_string()]);
        engine.set_current_index(Some(0));
        let playback = engine.lock().playback.clone().expect("playback de teste");
        playback.early_end.get_or_init(|| "veio curta".to_string());
        engine
    }

    fn marks(engine: &Engine) -> Vec<Option<TrackFailure>> {
        let mut marks = Vec::new();
        for entry in engine.queue_entries() {
            marks.push(entry.failure);
        }
        marks
    }

    /// Quando a música já saiu, a pausa não gasta o resto do prazo. Aqui ele é o maior, o do rate
    /// desconhecido, e quem o esperasse levaria 1 s.
    #[test]
    fn a_pausa_acaba_assim_que_o_device_toca_tudo() {
        let (engine, _sonda, _watch) = exclusive_engine(PlayerState::Playing);
        let playback = engine.lock().playback.clone().expect("playback de teste");
        playback.begin_pause();
        audio_hal::playback::testing::request_block(&playback, &mut [0u8; 64]);

        let started = Instant::now();
        wait_for_drain(&playback, 0.0);

        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    /// No device de verdade o silêncio sai no ritmo do som, e um prazo curto demais cortaria a música. O
    /// device simulado não acusa: ele pede os blocos muito mais depressa.
    #[test]
    fn o_prazo_da_pausa_cobre_o_que_o_device_guarda_ate_um_segundo() {
        for (in_flight, sample_rate, milliseconds) in [
            (720, 48_000.0, 145),      // guarda 15 ms, como o fone do Mac
            (9_600, 48_000.0, 700),    // 200 ms
            (24_000, 48_000.0, 1_000), // 500 ms
            (240_000, 48_000.0, 1_000),
            (720, 0.0, 1_000),
        ] {
            assert_eq!(
                drain_limit(in_flight, sample_rate),
                std::time::Duration::from_millis(milliseconds),
                "{in_flight} frames a {sample_rate} Hz"
            );
        }
    }

    #[test]
    fn a_faixa_curta_so_e_marcada_quando_o_som_acaba() {
        let engine = engine_with_a_short_track();
        engine.poll_finished();
        assert_eq!(marks(&engine), [None, None], "ainda toca");
        assert_eq!(engine.early_end(), None);
        let version = engine.status().queue_version();

        engine.force_finished_for_test();

        let short = TrackFailure::EndedEarly("veio curta".to_string());
        assert_eq!(marks(&engine), [Some(short), None]);
        assert_eq!(engine.status().problem().as_deref(), Some("veio curta"));
        assert_ne!(engine.status().queue_version(), version, "a tela relê");
    }

    #[test]
    fn partir_do_meio_so_apaga_a_marca_de_que_nao_toca() {
        let engine = engine_with_a_short_track();
        engine.force_finished_for_test();
        let short = marks(&engine);
        assert!(short[0].is_some());

        engine.clear_old_mark(&mut engine.lock(), 1);
        assert_eq!(marks(&engine), short);

        engine.mark_unplayable(0, "não abre".to_string());
        engine.clear_old_mark(&mut engine.lock(), 1);
        assert_eq!(marks(&engine), [None, None]);
    }

    /// Entre a remoção e a carga da seguinte, o índice atual já é o da outra faixa.
    #[test]
    fn a_faixa_curta_que_saiu_da_fila_nao_marca_a_que_ficou_no_lugar() {
        let engine = engine_with_a_short_track();
        engine.remove_queue_entry(0).expect("a faixa está na fila");
        assert_eq!(engine.queue_position(), (Some(0), 1));

        engine.force_finished_for_test();

        assert_eq!(marks(&engine), [None]);
        assert_eq!(engine.status().problem(), None);
        assert_eq!(engine.early_end(), None);
    }

    /// O mesmo na partida: quem partiu foi a faixa que saiu, e da que ficou no lugar nada se sabe.
    #[test]
    fn a_partida_da_faixa_que_saiu_da_fila_nao_apaga_a_marca_da_que_ficou_no_lugar() {
        let engine = engine_with_a_short_track();
        engine.mark_unplayable(1, "não abre".to_string());
        engine.remove_queue_entry(0).expect("a faixa está na fila");
        assert_eq!(engine.queue_position(), (Some(0), 1));
        let marked = marks(&engine);
        assert!(marked[0].is_some());

        engine.clear_old_mark(&mut engine.lock(), 0);

        assert_eq!(marks(&engine), marked);
    }

    #[test]
    fn limpar_as_entradas_esvazia_a_fila_e_incrementa_a_versao() {
        let engine = Engine::new();
        engine.append_tracks(vec!["a.flac".to_string()]);
        engine.set_current_index(Some(0));
        let version = engine.status().queue_version();

        engine.clear_queue_entries();

        assert!(engine.queue_entries().is_empty());
        assert_eq!(engine.status().current_index(), None);
        assert_eq!(engine.status().queue_len(), 0);
        assert_eq!(engine.status().queue_version(), version + 1);
        assert_eq!(engine.state(), PlayerState::Idle);
    }

    #[test]
    fn perda_notificada_so_marca_suspeita_no_poll() {
        let (engine, sonda, watch) = engine_holding(PlayerState::Playing);
        sonda.set_signals(dead_device_signals());
        watch.record(Watched::Alive);

        engine.poll_finished();

        // O poll roda na main thread: soltar e restaurar o device ali travaria a janela.
        assert!(engine.status().device_suspect());
        assert!(engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Playing);
    }

    #[test]
    fn sem_notificacao_o_poll_nao_le_o_device() {
        let (engine, sonda, _watch) = engine_holding(PlayerState::Paused);

        engine.poll_finished();
        engine.poll_finished();
        engine.poll_finished();

        assert_eq!(sonda.signal_reads(), 0);
    }

    #[test]
    fn notificacao_com_device_igual_ao_da_aquisicao_nao_e_suspeita() {
        // O próprio acquire gera notificações de rate e formato, que podem chegar depois dele.
        let (engine, sonda, watch) = engine_holding(PlayerState::Playing);
        watch.record(Watched::NominalRate);

        engine.poll_finished();

        assert_eq!(sonda.signal_reads(), 1);
        assert!(!engine.status().device_suspect());
    }

    #[test]
    fn mudanca_de_volume_ou_mudo_nao_faz_o_poll_ler_o_device() {
        // O slider escreve o volume a cada quadro do arrasto; nada disso diz respeito à perda.
        let (engine, sonda, watch) = engine_holding(PlayerState::Playing);
        watch.record(Watched::Volume);
        watch.record(Watched::Mute);

        engine.poll_finished();

        assert_eq!(sonda.signal_reads(), 0);
    }

    #[test]
    fn volume_mudado_por_fora_e_adotado_para_a_proxima_faixa() {
        let (engine, sonda, watch) = engine_holding(PlayerState::Playing);
        engine.status().set_volume(0.5);
        sonda.set_volume(Some(0.25), Some(false));
        watch.record(Watched::Volume);

        engine.poll_finished();

        // A faixa seguinte não pode reaplicar os 50% por cima de quem baixou para 25%.
        assert_eq!(engine.status().volume(), Some(0.25));
        assert_eq!(engine.requested_volume_for_test(), Some(0.25));
    }

    #[test]
    fn o_proprio_volume_notificado_nao_vira_pedido() {
        let (engine, sonda, watch) = engine_holding(PlayerState::Playing);
        engine.status().set_volume(0.5);
        sonda.set_volume(Some(0.5), Some(false));
        watch.record(Watched::Volume);

        engine.poll_finished();

        assert_eq!(engine.requested_volume_for_test(), None);
    }

    #[test]
    fn mudo_por_fora_aparece_no_status() {
        let (engine, sonda, watch) = engine_holding(PlayerState::Paused);
        sonda.set_volume(Some(0.5), Some(true));
        watch.record(Watched::Mute);

        engine.poll_finished();

        assert!(engine.status().muted());
    }

    #[test]
    fn sem_notificacao_de_volume_o_poll_nao_le_o_volume() {
        let (engine, sonda, _watch) = engine_holding(PlayerState::Playing);
        engine.poll_finished();
        engine.poll_finished();
        assert_eq!(sonda.volume_reads(), 0);
    }

    #[test]
    fn volume_mudado_sem_notificacao_e_lido_antes_de_soltar_o_device() {
        // A notificação pode não ter chegado quando a faixa acaba: a restauração devolveria o
        // volume de antes e a mudança se perderia.
        let (engine, sonda, _watch) = engine_holding(PlayerState::Finished);
        engine.status().set_volume(0.5);
        sonda.set_volume(Some(0.25), Some(false));

        engine.shutdown().expect("shutdown sem hardware");

        assert_eq!(engine.requested_volume_for_test(), Some(0.25));
    }

    #[test]
    fn retomar_com_formato_mudado_e_partida_que_falha_volta_a_loaded() {
        // Sem isto o player ficava pausado sem device, e o Play seguinte só dizia "recarregue".
        let (engine, sonda, _watch) = engine_holding_with_track(
            PlayerState::Paused,
            "/tmp/hog-audio-nao-existe-retomar.flac",
        );
        sonda.set_signals(LiveSignals {
            nominal_rate: Some(48_000.0),
            ..healthy_signals()
        });

        assert!(engine.play_classified().is_err());

        assert_eq!(engine.state(), PlayerState::Loaded);
        assert_eq!(engine.status().state(), PlayerState::Loaded);
        assert!(!engine.holds_device_for_test());
    }

    #[test]
    fn com_o_device_sob_suspeita_o_volume_so_fica_pedido() {
        // Entre a suspeita e o `recover`, o device pode ser de outro app: escrever nele mexeria
        // no áudio de quem tomou o hog.
        let (engine, _sonda, _watch) = engine_holding(PlayerState::Playing);
        engine.status().set_device_suspect(true);

        engine
            .set_volume(0.3)
            .expect("o pedido deveria ficar guardado");

        assert_eq!(engine.requested_volume_for_test(), Some(f64::from(0.3f32)));
    }

    #[test]
    fn volume_de_quem_tomou_o_hog_nao_vira_pedido() {
        let (engine, sonda, _watch) = engine_holding(PlayerState::Playing);
        engine.status().set_volume(0.3);
        sonda.set_signals(LiveSignals {
            hog_owner: Some(99),
            ..healthy_signals()
        });
        sonda.set_volume(Some(0.9), Some(false));
        engine.status().set_device_suspect(true);

        assert!(engine.recover().is_some());

        assert_eq!(engine.requested_volume_for_test(), None);
    }

    #[test]
    fn recover_confirma_a_perda_e_volta_a_loaded_com_a_faixa() {
        let (engine, sonda, _watch) = engine_holding(PlayerState::Paused);
        sonda.set_signals(dead_device_signals());
        engine.status().set_device_suspect(true);
        engine.status().add_frames(1_000);

        let problema = engine.recover().expect("a perda deveria ser confirmada");

        assert!(problema.contains("desconectado"), "{problema}");
        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Loaded);
        assert_eq!(engine.status().state(), PlayerState::Loaded);
        assert!(!engine.status().device_suspect());
        assert_eq!(engine.status().problem_seq(), 1);
        assert_eq!(
            engine.status().problem().as_deref(),
            Some(problema.as_str())
        );
        assert_eq!(engine.status().frames_rendered(), 0);
        assert_eq!(
            engine.loaded_path_for_test(),
            Some(audio_hal::fixtures::path("t44_16.flac"))
        );
    }

    #[test]
    fn recover_com_device_bom_so_limpa_a_suspeita() {
        let (engine, _sonda, _watch) = engine_holding(PlayerState::Playing);
        engine.status().set_device_suspect(true);

        assert_eq!(engine.recover(), None);

        assert!(engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Playing);
        assert!(!engine.status().device_suspect());
        assert_eq!(engine.status().problem_seq(), 0);
    }

    /// Entre o aviso e a resposta do HAL, a tela não pode voltar a afirmar nada do device.
    #[test]
    fn a_suspeita_so_sai_depois_da_conferencia() {
        let (engine, sonda, _watch) = engine_holding(PlayerState::Playing);
        let status = engine.status();
        status.set_device_suspect(true);
        let during = Arc::new(Mutex::new(Vec::new()));
        let (seen, watched) = (Arc::clone(&during), engine.status());
        sonda.when_signals_are_read(move || {
            seen.lock().expect("lista").push(watched.device_suspect());
        });

        assert_eq!(engine.recover(), None);

        assert_eq!(*during.lock().expect("lista"), [true]);
        assert!(!status.device_suspect());
    }

    #[test]
    fn carregar_outra_faixa_com_o_device_perdido_e_erro_de_device() {
        // É o caminho de advance, navigate, select e remove: nenhum deles pode seguir para
        // outro device por conta própria.
        let (engine, sonda, _watch) = engine_holding(PlayerState::Finished);
        sonda.set_signals(dead_device_signals());

        let resultado = engine.load_classified(&audio_hal::fixtures::path("t96_24.flac"));

        assert!(matches!(resultado, Err(LoadFailure::DeviceLost(_))));
        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Loaded);
        assert_eq!(engine.status().problem_seq(), 1);
    }

    #[test]
    fn frames_parados_tocando_fazem_o_poll_conferir_o_device() {
        let (engine, sonda, _watch) = engine_holding(PlayerState::Playing);
        engine.poll_finished();
        assert_eq!(sonda.signal_reads(), 0);

        engine.backdate_watchdog_for_test(std::time::Duration::from_millis(600));
        engine.poll_finished();
        assert_eq!(sonda.signal_reads(), 1);
        assert!(!engine.status().device_suspect());

        sonda.set_signals(dead_device_signals());
        engine.backdate_watchdog_for_test(std::time::Duration::from_millis(600));
        engine.poll_finished();
        assert!(engine.status().device_suspect());
    }

    #[test]
    fn frames_andando_nao_disparam_o_watchdog() {
        let (engine, sonda, _watch) = engine_holding(PlayerState::Playing);
        engine.backdate_watchdog_for_test(std::time::Duration::from_millis(600));
        engine.status().add_frames(512);

        engine.poll_finished();

        assert_eq!(sonda.signal_reads(), 0);
    }

    #[test]
    fn finish_with_error_preserva_o_erro_original_quando_nao_ha_nada_a_restaurar() {
        // Não precisa de hardware: um `HoggedDevice` que nunca passou por `acquire()` não tem
        // nada para `finish()` desfazer, e `finish()` devolve `Ok(())`. O que isto prova é que
        // `finish_with_error` não inventa sucesso nem troca o erro original por outra coisa
        // nesse caminho. A volta que falha de verdade está no `failures.rs` do `audio-simulated-device`.
        let hogged = HoggedDevice::new();
        let engine = Engine::new();
        let erro = engine
            .lock()
            .finish_with_error(hogged, "erro original".to_string());
        assert_eq!(erro, "erro original");
    }

    #[test]
    #[ignore = "precisa de um device de saída real"]
    fn load_de_flac_valido_vai_para_loaded() {
        audio_hal::device::testing::wait_for_settled_output();
        let path = audio_hal::fixtures::path("t96_24.flac");
        let engine = Engine::new();
        let track = engine.load(&path).expect("deveria carregar");

        assert_eq!(engine.state(), PlayerState::Loaded);
        assert_eq!(track.sample_rate, 96000.0);
        assert_eq!(track.bit_depth, Some(24));
        assert_eq!(track.bitrate_kbps, None);
        assert_eq!(track.channels, 2);
        assert_eq!(track.codec, "flac");
        assert!(!track.device_name.is_empty());
        assert!((track.total_seconds - 6.0).abs() < 0.1);
        assert!((engine.status().total_seconds() - 6.0).abs() < 0.1);
    }

    #[test]
    #[ignore = "precisa de um device de saída real"]
    fn load_de_aac_negocia_float32_no_rate_do_arquivo() {
        audio_hal::device::testing::wait_for_settled_output();
        let engine = Engine::new();
        let track = engine
            .load(&audio_hal::fixtures::path("t44_aac.m4a"))
            .expect("deveria carregar o AAC");

        assert_eq!(engine.state(), PlayerState::Loaded);
        assert_eq!(track.bit_depth, None);
        assert!(track.bitrate_kbps.is_some());
        let report = engine.device_report().expect("deveria ter negociado");
        assert_eq!(report.negotiated.mSampleRate, 44_100.0);
        assert_eq!(report.negotiated.mBitsPerChannel, 32);
        assert_ne!(
            report.negotiated.mFormatFlags & audio_hal::ffi::kAudioFormatFlagIsFloat,
            0
        );
    }

    #[test]
    #[ignore = "precisa de um device de saída real"]
    fn carregar_de_novo_substitui_a_faixa_anterior() {
        audio_hal::device::testing::wait_for_settled_output();
        let a = audio_hal::fixtures::path("t96_24.flac");
        let b = audio_hal::fixtures::path("t44_16.flac");
        let engine = Engine::new();
        engine.load(&a).expect("deveria carregar o primeiro");
        let track = engine.load(&b).expect("deveria carregar o segundo");
        assert_eq!(track.sample_rate, 44100.0);
        assert_eq!(engine.state(), PlayerState::Loaded);
    }

    #[test]
    #[ignore = "precisa de um device de saída real"]
    fn negociacao_recusada_preserva_a_faixa_carregada() {
        audio_hal::device::testing::wait_for_settled_output();
        // 192 kHz não está entre os rates do device built-in: a negociação recusa antes de
        // qualquer teardown acontecer.
        let anterior = audio_hal::fixtures::path("t96_24.flac");
        let recusado = audio_hal::fixtures::path("t192_24.flac");
        let engine = Engine::new();
        engine
            .load(&anterior)
            .expect("deveria carregar a primeira faixa");

        assert!(engine.load(&recusado).is_err());

        // O que dá valor ao teste: a faixa anterior sobrevive à tentativa recusada, em vez de
        // deixar o engine em Loaded com nada de fato carregado.
        assert_eq!(engine.state(), PlayerState::Loaded);
        assert!((engine.status().total_seconds() - 6.0).abs() < 0.1);

        // `state()` e `total_seconds()` sozinhos não provam nada: teardown() nunca mexe em
        // `self.status`, e a atribuição de `state` só acontece depois da negociação aceitar —
        // então os dois ficam iguais tanto na ordem certa quanto na errada. Só o campo
        // privado `source`, acessível porque `tests` é submódulo de `engine`, revela se o
        // teardown rodou cedo demais e apagou a faixa que devia continuar tocável.
        assert!(
            engine.lock().source.is_some(),
            "a fonte da faixa anterior não pode ser descartada por uma negociação que falhou"
        );
    }

    #[test]
    #[ignore = "precisa de um device de saída real; toma o device por alguns segundos"]
    fn carregar_segunda_faixa_com_device_retido_nao_troca_de_hardware() {
        audio_hal::device::testing::wait_for_settled_output();
        // Sob hog mode, o macOS aponta "o device de saída padrão" para outro hardware — o
        // mesmo efeito documentado no README (seção Volume) e que fez o teste de mutação da
        // Correção 1 desta onda ter que sair do nível de `Engine`. Sem a correção que reusa
        // `inner.device` quando `inner.hogged.is_some()`, carregar uma segunda faixa com a
        // primeira ainda tocando faria a negociação (e a aquisição seguinte) mirar outro
        // device físico — o som mudaria de saída sem o usuário pedir. Neste Mac, com fone
        // conectado, isso é observável de forma direta: o id/nome do device muda de "Fones de
        // Ouvido Externos" para "Alto-falantes (MacBook Air)" quando `load()` volta a
        // consultar o default enquanto o fone está retido.
        let primeira = audio_hal::fixtures::path("t96_24.flac");
        let segunda = audio_hal::fixtures::path("t44_16.flac");

        let engine = Engine::new();
        engine
            .load(&primeira)
            .expect("deveria carregar a primeira faixa");
        engine.play().expect("deveria tocar a primeira faixa");
        assert_eq!(engine.state(), PlayerState::Playing);

        let (id_antes, nome_antes) = {
            let inner = engine.lock();
            let d = inner
                .device
                .as_ref()
                .expect("device deveria estar consultado");
            (d.id, d.name.clone())
        };

        // Carrega a segunda faixa com a primeira ainda tocando/retida: é exatamente a
        // condição em que o "device de saída padrão" do sistema mente.
        engine
            .load(&segunda)
            .expect("deveria carregar a segunda faixa");
        assert_eq!(engine.state(), PlayerState::Loaded);

        let (id_depois, nome_depois) = {
            let inner = engine.lock();
            let d = inner
                .device
                .as_ref()
                .expect("device deveria estar consultado");
            (d.id, d.name.clone())
        };

        assert_eq!(
            id_antes, id_depois,
            "load() deveria reutilizar o device retido ({nome_antes}, id {id_antes}), mas \
             passou a usar outro ({nome_depois}, id {id_depois}) — sinal de que voltou a \
             consultar o default output device com a primeira faixa ainda retida"
        );
        assert_eq!(
            nome_antes, nome_depois,
            "o nome do device também trocou — mesmo sintoma, checagem independente do id"
        );

        engine.shutdown().expect("deveria restaurar o device");
        assert_eq!(engine.state(), PlayerState::Idle);
    }

    #[test]
    #[ignore = "precisa de um device de saída real; toma o device por alguns segundos"]
    fn ciclo_play_pause_play_shutdown() {
        audio_hal::device::testing::wait_for_settled_output();
        let path = audio_hal::fixtures::path("t96_24.flac");
        let engine = Engine::new();
        engine.load(&path).expect("deveria carregar");

        engine.play().expect("deveria tocar");
        assert_eq!(engine.state(), PlayerState::Playing);
        std::thread::sleep(std::time::Duration::from_millis(400));
        let decorrido = engine.status().elapsed_seconds();
        assert!(decorrido > 0.0, "o tempo decorrido deveria avançar tocando");

        engine.pause().expect("deveria pausar");
        assert_eq!(engine.state(), PlayerState::Paused);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let parado = engine.status().elapsed_seconds();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            (engine.status().elapsed_seconds() - parado).abs() < 1e-6,
            "o tempo não pode avançar com o player pausado"
        );

        engine.play().expect("deveria retomar");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            engine.status().elapsed_seconds() > parado,
            "o tempo deveria voltar a avançar depois de retomar"
        );

        engine.shutdown().expect("deveria restaurar o device");
        assert_eq!(engine.state(), PlayerState::Idle);
    }

    #[test]
    #[ignore = "precisa de um device de saída real; toma o device por alguns segundos"]
    fn tocar_de_novo_apos_o_fim_nao_duplica_a_posse_do_device() {
        audio_hal::device::testing::wait_for_settled_output();
        // Verificação estrutural, não de fumaça: sob o defeito antigo, o Drop do
        // HoggedDevice velho reverte hog mode e sample rate por baixo da sessão nova, e toda
        // chamada envolvida retorna noErr — estado do engine (Playing, tempo avançando,
        // shutdown sem erro) continuaria parecendo saudável mesmo corrompido. Só a leitura
        // direta do hardware denuncia; por isso as duas asserções finais leem
        // kAudioDevicePropertyHogMode e kAudioDevicePropertyNominalSampleRate no meio da
        // segunda reprodução, antes do shutdown (que solta o device de propósito e apagaria o
        // sintoma).
        use audio_hal::ffi::{
            get_property, kAudioDevicePropertyHogMode, kAudioDevicePropertyNominalSampleRate,
            kAudioObjectPropertyScopeGlobal, pid_t, property_address,
        };

        let path = audio_hal::fixtures::path("t44_16.flac");
        let engine = Engine::new();
        engine.load(&path).expect("deveria carregar");

        engine.play().expect("deveria tocar a primeira vez");
        assert_eq!(engine.state(), PlayerState::Playing);

        // Força o fim sem esperar a faixa inteira: é a mesma flag que o IOProc real marca
        // (`playback.rs`, quando a produtora terminou e o ring esvaziou), então
        // `poll_finished` segue exatamente o caminho de um fim de faixa de verdade — inclusive
        // deixando `inner.hogged`/`playback`/`producer` retidos, que é o estado que expõe o
        // bug: um segundo `play()` aqui criava um `HoggedDevice` novo sobre o antigo ainda
        // vivo.
        {
            let inner = engine.lock();
            inner
                .playback
                .as_ref()
                .expect("deveria ter playback depois de tocar")
                .finished
                .store(true, std::sync::atomic::Ordering::Release);
        }
        engine.poll_finished();
        assert_eq!(engine.state(), PlayerState::Finished);

        engine
            .play()
            .expect("a segunda reprodução deveria funcionar depois do fim da primeira");
        assert_eq!(engine.state(), PlayerState::Playing);
        std::thread::sleep(std::time::Duration::from_millis(400));
        assert!(
            engine.status().elapsed_seconds() > 0.0,
            "o tempo decorrido deveria avançar na segunda reprodução"
        );

        let device_id = engine
            .lock()
            .device
            .as_ref()
            .expect("device deveria estar consultado")
            .id;

        // Fato 1: o dono do hog mode é este processo. Se o Drop do HoggedDevice antigo
        // tivesse liberado o hog por baixo da sessão nova, isto leria outro dono (ou nenhum).
        let hog_address =
            property_address(kAudioDevicePropertyHogMode, kAudioObjectPropertyScopeGlobal);
        let owner: pid_t =
            get_property(device_id, &hog_address).expect("deveria ler o dono do hog mode");
        assert_eq!(
            owner,
            std::process::id().cast_signed(),
            "o hog mode deveria pertencer a este processo depois da segunda reprodução; um              dono diferente denuncia o Drop do HoggedDevice antigo liberando por baixo da              sessão nova"
        );

        // Fato 2: o sample rate do device é o da faixa (44100 Hz). Se o Drop antigo tivesse
        // revertido o rate, isto leria o valor pré-hog em vez do negociado.
        let rate_address = property_address(
            kAudioDevicePropertyNominalSampleRate,
            kAudioObjectPropertyScopeGlobal,
        );
        let rate: f64 =
            get_property(device_id, &rate_address).expect("deveria ler o sample rate nominal");
        assert!(
            (rate - 44100.0).abs() < 0.5,
            "o sample rate deveria continuar em 44100 Hz (o negociado) durante a segunda              reprodução; {rate} Hz denunciaria o Drop do HoggedDevice antigo revertendo para              a taxa pré-hog"
        );

        engine
            .shutdown()
            .expect("deveria restaurar o device depois da segunda reprodução");
        assert_eq!(engine.state(), PlayerState::Idle);
    }

    #[test]
    #[ignore = "precisa de um device de saída real; toma o device por alguns segundos e mexe no volume"]
    fn volume_baixado_durante_a_reproducao_sobrevive_ao_fim_da_faixa() {
        audio_hal::device::testing::wait_for_settled_output();
        // Reproduz o bug: o usuário baixa o volume enquanto o device está retido (`hogged` é
        // `Some`), a faixa termina, e o player toca de novo. Sem persistir o pedido em
        // `inner.volume` nesse ramo, `stop_and_release` restaura o volume pré-hog e a
        // aquisição seguinte aplica só o teto sobre essa leitura — o volume escolhido pelo
        // usuário some, e pode até subir.
        let path = audio_hal::fixtures::path("t96_24.flac");

        let engine = Engine::new();
        engine.load(&path).expect("deveria carregar");
        engine.play().expect("deveria tocar");
        assert_eq!(engine.state(), PlayerState::Playing);

        // Bem abaixo do teto padrão (50%): se o pedido não persistir, a aquisição seguinte
        // aplicaria o teto sobre a leitura pré-hog, que fica livre para ficar bem acima disto.
        engine
            .set_volume(0.05)
            .expect("deveria conseguir baixar o volume com o device na mão");
        assert!(
            engine
                .requested_volume_for_test()
                .is_some_and(|value| (value - 0.05).abs() < 1e-9),
            "o pedido de volume deveria ficar guardado em inner.volume mesmo com o device retido"
        );

        // Força o fim da faixa do jeito que o IOProc real marcaria — mesma técnica do teste
        // `tocar_de_novo_apos_o_fim_nao_duplica_a_posse_do_device` logo acima.
        {
            let inner = engine.lock();
            inner
                .playback
                .as_ref()
                .expect("deveria ter playback depois de tocar")
                .finished
                .store(true, std::sync::atomic::Ordering::Release);
        }
        engine.poll_finished();
        assert_eq!(engine.state(), PlayerState::Finished);

        engine
            .play()
            .expect("a segunda reprodução deveria funcionar depois do fim da primeira");
        assert_eq!(engine.state(), PlayerState::Playing);

        let outcome = engine
            .volume_outcome()
            .expect("deveria ter um resultado de volume depois da segunda aquisição");
        assert!(
            (outcome.scalar - 0.05).abs() < 0.02,
            "o volume da segunda reprodução deveria continuar em torno de 5% (o pedido do \
             usuário), está em {:.0}% — sinal de que o pedido foi descartado e o teto foi \
             aplicado por cima da leitura pré-hog",
            outcome.scalar * 100.0
        );

        engine
            .shutdown()
            .expect("deveria restaurar o device depois da segunda reprodução");
        assert_eq!(engine.state(), PlayerState::Idle);
    }
}

#[cfg(test)]
mod tuning_tests {
    #![expect(
        clippy::cast_possible_truncation,
        reason = "a senoide sai em `f32` de propósito"
    )]

    use super::*;
    use audio_domain::tuning::curve::CurvePoint;

    fn client_float32(channels: u32) -> AudioStreamBasicDescription {
        AudioStreamBasicDescription {
            mSampleRate: 48000.0,
            mFormatID: audio_hal::ffi::kAudioFormatLinearPCM,
            mFormatFlags: audio_hal::ffi::kAudioFormatFlagIsFloat
                | audio_hal::ffi::kAudioFormatFlagIsPacked,
            mBytesPerPacket: 4 * channels,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4 * channels,
            mChannelsPerFrame: channels,
            mBitsPerChannel: 32,
            mReserved: 0,
        }
    }

    fn client_int24_in_32(channels: u32) -> AudioStreamBasicDescription {
        let mut client = client_float32(channels);
        client.mFormatFlags = audio_hal::ffi::kAudioFormatFlagIsSignedInteger;
        client.mBitsPerChannel = 24;
        client
    }

    fn curve(points: &[(f64, f64)]) -> Curve {
        let points = points
            .iter()
            .map(|&(hz, db)| CurvePoint { hz, db })
            .collect();
        Curve::from_points(points).expect("curva do teste")
    }

    /// A entrega vira float32 quando a afinação está ligada, mantendo taxa e canais. Se voltasse
    /// o formato do device, o filtro receberia inteiro empacotado e leria lixo como amostra.
    #[test]
    fn a_entrega_afinada_e_float32_com_os_canais_do_device() {
        let delivery = float_delivery_for(&client_int24_in_32(2));

        assert_eq!(delivery.mBitsPerChannel, 32);
        assert_eq!(delivery.mBytesPerFrame, 8);
        assert_eq!(delivery.mChannelsPerFrame, 2);
        assert_eq!(delivery.mSampleRate, 48000.0);
        assert!(delivery.mFormatFlags & audio_hal::ffi::kAudioFormatFlagIsFloat != 0);
    }

    /// O cabeçalho da Apple diz que essa marca só vale para falar com o HAL (`CoreAudioBaseTypes.h`): um
    /// decodificador que passasse a recusá-la deixaria de tocar todo arquivo de 32 bits.
    #[test]
    fn a_marca_de_nao_misturavel_nao_vai_ao_decodificador() {
        let known = client_int24_in_32(2);
        let stream = AudioStreamBasicDescription {
            mFormatFlags: known.mFormatFlags | audio_hal::ffi::kAudioFormatFlagIsNonMixable,
            ..known
        };

        let (client, _) = client_format_for(&stream, 48000.0);

        assert_eq!(client.mFormatFlags, known.mFormatFlags);
        assert!(assert_same_delivery(&client, &stream).is_ok());
    }

    /// Cada diferença, sozinha, já estraga o som: o decodificador escreveria um passo e o callback
    /// leria outro, ou a música sairia noutra velocidade.
    #[test]
    fn entrega_diferente_do_que_o_device_espera_e_recusada() {
        let client = client_int24_in_32(2);
        let different = |change: fn(&mut AudioStreamBasicDescription)| {
            let mut effective = client;
            change(&mut effective);
            assert_same_delivery(&effective, &client).is_err()
        };

        assert!(assert_same_delivery(&client, &client).is_ok());
        assert!(different(|f| f.mBitsPerChannel = 16));
        assert!(different(|f| f.mBytesPerFrame = 6));
        assert!(different(|f| f.mChannelsPerFrame = 1));
        assert!(different(|f| f.mSampleRate = 44100.0));
        assert!(different(|f| {
            f.mFormatFlags = audio_hal::ffi::kAudioFormatFlagIsFloat;
        }));
    }

    /// O container por canal vem de `mBytesPerFrame / canais`, nunca de `bits / 8`: 24 bits em
    /// container de 32 é o caso comum, e deduzir empacotamento desloca cada amostra.
    #[test]
    fn o_formato_de_saida_sai_do_que_o_device_publica() {
        let format = output_format_for(&client_int24_in_32(2));

        assert_eq!(format.sample_type, format::SampleType::Integer);
        assert_eq!(format.bits_per_channel, 24);
        assert_eq!(format.bytes_per_sample, 4);

        let format = output_format_for(&client_float32(2));

        assert_eq!(format.sample_type, format::SampleType::Float);
        assert_eq!(format.bytes_per_sample, 4);
    }

    /// Uma curva com ganho positivo tem de ser normalizada antes de virar filtro. Sem isso, o
    /// grave levantado em 12 dB estoura o fundo de escala e o que chega ao DAC é distorção —
    /// e nada no caminho reclamaria, porque saturar não é erro, é só som ruim.
    #[test]
    fn a_curva_e_normalizada_antes_de_virar_filtro() {
        let client = client_float32(1);
        let (mut processor, _) = build_tuning(&curve(&[(20.0, 12.0), (20000.0, 0.0)]), &client)
            .expect("deveria montar a afinação");

        // Senoide de 20 Hz, onde a curva pede os 12 dB, com folga de escala. Sem normalizar, o
        // ganho de 4x levaria isto a 2,0 — o dobro do que cabe.
        let mut samples: Vec<f32> = (0..4096)
            .map(|n| {
                let fase = 2.0 * std::f64::consts::PI * 20.0 * f64::from(n) / 48000.0;
                0.5 * fase.sin() as f32
            })
            .collect();
        processor.process(&mut samples).expect("deveria filtrar");

        assert_eq!(processor.clipped(), 0, "a curva saturou o fundo de escala");
        let pico = samples.iter().fold(0.0f32, |max, &v| max.max(v.abs()));
        assert!(pico <= 0.55, "pico de {pico} acima do sinal de entrada");
    }

    /// Cada um devolve o motivo, que é o que vira aviso. Calados, a faixa acabaria no meio como se
    /// tivesse chegado ao fim.
    #[test]
    fn filtro_ou_quantizador_que_para_no_meio_diz_por_que() {
        let client = client_float32(2);
        let flat = curve(&[(20.0, 0.0), (20000.0, 0.0)]);
        let tune = || build_tuning(&flat, &client).expect("deveria montar");
        let fir = design(&flat, 48000.0, DEFAULT_TAPS).expect("deveria desenhar");
        let small_blocks = Processor::new(&fir, 2, 100).expect("deveria montar");

        for (production, reason) in [
            (
                TunedProduction {
                    processor: small_blocks,
                    quantizer: tune().1,
                    channels: 2,
                    device_bytes_per_frame: 8,
                },
                "excede o máximo",
            ),
            (
                TunedProduction {
                    processor: tune().0,
                    quantizer: tune().1,
                    channels: 2,
                    device_bytes_per_frame: 1,
                },
                "não comporta",
            ),
        ] {
            let path = audio_hal::fixtures::path("t44_16.flac");
            let mut source = AudioSource::open(&path).expect("abrir");
            source.set_client_format(&client).expect("formato");
            let status = Arc::new(SharedStatus::new());
            let playback = Playback::new(1 << 20, &client, false, 0, Arc::clone(&status));
            let running = AtomicBool::new(false);

            let produced = produce_tuned(&mut source, &playback, &running, &status, production);

            let error = produced.expect_err("deveria parar com o motivo");
            assert!(error.contains(reason), "{error}");
            assert_eq!(playback.ring.available_to_read(), 0, "{reason}");
        }
    }

    #[test]
    fn curva_impossivel_de_realizar_e_recusada_na_montagem() {
        let mut client = client_float32(2);
        client.mBitsPerChannel = 20; // fora do byte: o quantizador não tem o que fazer
        client.mFormatFlags = audio_hal::ffi::kAudioFormatFlagIsSignedInteger;

        assert!(build_tuning(&curve(&[(20.0, 0.0), (20000.0, 0.0)]), &client).is_err());
    }
}
