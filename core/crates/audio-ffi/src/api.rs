//! A superfície que o Swift enxerga. Só controle e leitura de estado atravessam esta
//! fronteira: nenhum dado de áudio passa por aqui, e o IOProc nunca a alcança.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use audio_domain::bit_perfect::Verdict;
use audio_domain::output_mode::OutputMode;
use audio_domain::queue::{
    QueueAction, TrackFailure, next_playable, on_navigate, on_next, on_previous,
};
use audio_domain::transitions::PlayerState;
use audio_domain::volume::{VolumeRequest, VolumeUnit, parse_volume};
use audio_engine::engine::{Engine, LoadFailure, LoadedTrack, PlayFailure, QueueEntry};
use audio_hal::source::AudioSource;

#[derive(Debug, uniffi::Record)]
pub struct Snapshot {
    pub state: PlayerState,
    pub elapsed_seconds: f64,
    pub total_seconds: f64,
    pub underruns: u64,
    /// `None` antes de haver device e para device sem controle de volume.
    pub volume_scalar: Option<f32>,
    pub muted: bool,
    pub current_index: Option<u32>,
    pub queue_len: u32,
    pub queue_version: u64,
    /// O device parece perdido: a interface chama `recover` para confirmar e parar.
    pub device_suspect: bool,
    /// Avança a cada aviso publicado, até no repetido: o da faixa que acabou antes da hora sai de novo
    /// depois que a próxima começa. O texto vem de `last_problem`.
    pub problem_seq: u64,
    /// O modo escolhido, que o botão mostra.
    pub output_mode: OutputMode,
    /// O device está seguro em modo exclusivo agora, que o selo mostra.
    pub hog_held: bool,
    /// Se o que sai agora é bit-perfect e, se não, por quê (ADR 0008). Muda com o volume, no meio da faixa.
    /// `None` quando o player não usa device nenhum, como com a faixa só carregada. Só mostre "bit-perfect" a
    /// partir daqui.
    #[uniffi(default = None)]
    pub verdict: Option<Verdict>,
}

/// `id` é a identidade da linha: único no processo e nunca reaproveitado, nem depois de
/// limpar a fila. O índice muda a cada remoção, e a fila que a interface tem pode estar
/// defasada em relação à do engine.
#[derive(Debug, uniffi::Record)]
pub struct QueueItem {
    pub id: u64,
    pub path: String,
    pub failure: Option<String>,
}

#[derive(Debug, uniffi::Record)]
pub struct TrackFormat {
    pub sample_rate: f64,
    /// `None` na faixa com perda: o arquivo não tem profundidade de bits (ADR 0004).
    pub bit_depth: Option<u32>,
    /// Só na faixa com perda: o bitrate médio que o arquivo publica.
    pub bitrate_kbps: Option<u32>,
    pub channels: u32,
    pub codec: String,
    pub device_name: String,
    pub total_seconds: f64,
}

#[derive(Debug, uniffi::Record)]
pub struct TrackProbe {
    pub sample_rate: f64,
    /// `None` na faixa com perda: o arquivo não tem profundidade de bits (ADR 0004).
    pub bit_depth: Option<u32>,
    /// Só na faixa com perda: o bitrate médio que o arquivo publica.
    pub bitrate_kbps: Option<u32>,
    pub channels: u32,
    pub codec: String,
    pub total_seconds: f64,
}

/// Quanto cada etapa do último comando de transporte levou, em milissegundos. `reopen` é a
/// segunda abertura do arquivo, a que alimenta a produtora.
#[derive(Debug, uniffi::Record)]
pub struct TransitionTimings {
    pub open_ms: f64,
    pub release_ms: f64,
    pub reopen_ms: f64,
    pub acquire_ms: f64,
    pub volume_ms: f64,
    pub prefill_ms: f64,
    pub start_ms: f64,
}

#[derive(uniffi::Error, Debug)]
pub enum PlayerError {
    Load { message: String },
    Device { message: String },
    State { message: String },
}

impl std::fmt::Display for PlayerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlayerError::Load { message }
            | PlayerError::Device { message }
            | PlayerError::State { message } => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for PlayerError {}

#[derive(uniffi::Object)]
#[expect(
    missing_debug_implementations,
    reason = "guarda o `Engine`, que não implementa `Debug`"
)]
pub struct AudioPlayer {
    engine: Engine,
    commands: Mutex<()>,
    shutting_down: AtomicBool,
}

#[uniffi::export]
impl AudioPlayer {
    /// Cria um player novo, em repouso (`Idle`) e sem device nenhum tomado — só `load` toca no
    /// hardware.
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            engine: Engine::new(),
            commands: Mutex::new(()),
            shutting_down: AtomicBool::new(false),
        })
    }

    pub fn append_tracks(&self, paths: Vec<String>) -> u32 {
        let _command = self.command_lock();
        if self.shutting_down.load(Ordering::Acquire) {
            return 0;
        }
        let was_empty = self.engine.queue_position().1 == 0;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a fila não chega perto de 2^32 faixas"
        )]
        let count = self.engine.append_tracks(paths) as u32;
        if was_empty && count > 0 {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "devolve só a contagem; a falha volta no `select_track`, que a interface chama em seguida"
            )]
            let _ = self.load_queue_index(0, false, true);
        }
        count
    }

    pub fn queue_items(&self) -> Vec<QueueItem> {
        self.engine
            .queue_entries()
            .into_iter()
            .map(queue_item)
            .collect()
    }

    /// Como `queue_items`, mas nunca espera: `None` enquanto um comando segura o engine. É o
    /// que a interface usa no poll, para a janela não congelar durante uma troca de device.
    pub fn try_queue_items(&self) -> Option<Vec<QueueItem>> {
        self.engine
            .try_queue_entries()
            .map(|entries| entries.into_iter().map(queue_item).collect())
    }

    /// O formato da faixa carregada, ou `None` se nenhuma foi negociada com um device. Leia de novo depois
    /// de um comando que faz tocar, porque ele pode reabrir o arquivo, trocado no disco desde a carga, e
    /// depois de um que falha. Espera o comando em curso, e por isso não serve ao poll.
    pub fn loaded_track(&self) -> Option<TrackFormat> {
        self.engine.loaded_track().map(track_format)
    }

    /// Next/Previous somados: `steps` positivo avança, negativo volta, com a regra de
    /// rebobinar valendo só para o primeiro passo para trás. Carrega uma faixa só, por mais
    /// cliques que a interface tenha juntado.
    pub fn navigate(&self, steps: i32) -> Result<TrackFormat, PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        self.engine.reset_timings();
        let (current, len) = self.engine.queue_position();
        let elapsed = self.engine.status().elapsed_seconds();
        let action = on_navigate(current, len, elapsed, steps).ok_or_else(|| {
            #[expect(
                clippy::comparison_chain,
                reason = "são três mensagens, uma por direção"
            )]
            let message = if steps > 0 {
                "já está na última faixa"
            } else if steps < 0 {
                "já está no início da fila"
            } else {
                "nenhum passo para navegar"
            };
            PlayerError::State {
                message: message.to_string(),
            }
        })?;
        self.execute_manual_action(action)
    }

    pub fn select_track(&self, index: u32) -> Result<TrackFormat, PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        self.engine.reset_timings();
        let was_playing = self.engine.state() == PlayerState::Playing;
        self.load_queue_index(index as usize, was_playing, true)
    }

    /// O índice é resolvido aqui, sob o lock de comandos: toda mudança na fila passa por ele,
    /// então o id não troca de posição entre a busca e a carga.
    pub fn select_track_id(&self, id: u64) -> Result<TrackFormat, PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        self.engine.reset_timings();
        let index = self.index_of(id)?;
        let was_playing = self.engine.state() == PlayerState::Playing;
        self.load_queue_index(index, was_playing, true)
    }

    pub fn next_track(&self) -> Result<TrackFormat, PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        self.engine.reset_timings();
        let (current, len) = self.engine.queue_position();
        let action = on_next(current, len).ok_or_else(|| PlayerError::State {
            message: "já está na última faixa".to_string(),
        })?;
        self.execute_manual_action(action)
    }

    pub fn previous_track(&self) -> Result<TrackFormat, PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        self.engine.reset_timings();
        let (current, _) = self.engine.queue_position();
        let action =
            on_previous(current, self.engine.status().elapsed_seconds()).ok_or_else(|| {
                PlayerError::State {
                    message: "já está no início da fila".to_string(),
                }
            })?;
        self.execute_manual_action(action)
    }

    pub fn advance(&self) -> Result<Option<TrackFormat>, PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        self.engine.reset_timings();
        // A partida da próxima faixa apaga o aviso da que acabou, e a tela só o mostraria por uns
        // décimos de segundo. Por isso ele sai de novo depois dela.
        let early_end = self.engine.early_end();
        let (current, len) = self.engine.queue_position();
        let Some(current) = current else {
            return Ok(None);
        };
        let mut from = current.saturating_add(1);
        loop {
            let unplayable = self.engine.unplayable_tracks();
            let Some(index) = next_playable(from, &unplayable, len) else {
                return Ok(None);
            };
            match self.load_queue_index(index, true, false) {
                Ok(track) => {
                    if let Some(warning) = early_end {
                        self.engine.status().publish_problem(warning);
                    }
                    return Ok(Some(track));
                }
                Err(PlayerError::Load { .. }) => from = index.saturating_add(1),
                Err(error) => return Err(error),
            }
        }
    }

    /// Devolve o formato da faixa que assumiu a posição quando a removida era a atual: a
    /// interface não precisa carregá-la de novo, o que soltaria e tomaria o device outra vez.
    pub fn remove_track_id(&self, id: u64) -> Result<Option<TrackFormat>, PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        self.engine.reset_timings();
        let index = self.index_of(id)?;
        let was_playing = self.engine.state() == PlayerState::Playing;
        let (reload, current) = self
            .engine
            .remove_queue_entry(index)
            .map_err(|message| PlayerError::State { message })?;
        if !reload {
            return Ok(None);
        }
        match current {
            Some(current) => self.load_queue_index(current, was_playing, true).map(Some),
            None => self
                .engine
                .shutdown()
                .map(|()| None)
                .map_err(|message| PlayerError::Device { message }),
        }
    }

    pub fn clear_queue(&self) -> Result<(), PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        let result = self
            .engine
            .shutdown()
            .map_err(|message| PlayerError::Device { message });
        self.engine.clear_queue_entries();
        result
    }

    /// Começa ou retoma a reprodução. As três causas de falha chegam com tipos diferentes de
    /// propósito: `PlayerError::State` quando o pedido não faz sentido no estado atual (nada
    /// carregado, ou uma falha anterior que só se resolve recarregando); `PlayerError::Load` quando o
    /// problema é do arquivo, que pode ter mudado no disco desde a carga, e aí a faixa fica marcada;
    /// `PlayerError::Device` quando o device recusou ou não respondeu.
    pub fn play(&self) -> Result<(), PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        self.engine.reset_timings();
        match self.engine.play_classified() {
            Ok(()) => Ok(()),
            Err(PlayFailure::State(message)) => Err(PlayerError::State { message }),
            Err(PlayFailure::Track(message)) => {
                if let Some(index) = self.engine.queue_position().0 {
                    self.engine.mark_unplayable(index, message.clone());
                }
                Err(PlayerError::Load { message })
            }
            Err(PlayFailure::Device(message)) => Err(PlayerError::Device { message }),
        }
    }

    /// Suspende a reprodução sem soltar o device — retomar depois com `play` é rápido porque o
    /// hog mode continua ativo. Só existe uma causa de falha aqui, a transição de estado, então
    /// chega sempre como `PlayerError::State`.
    pub fn pause(&self) -> Result<(), PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        self.engine
            .pause()
            .map_err(|message| PlayerError::State { message })
    }

    /// Pede o volume ao device: o player não o aplica nas amostras, mas o macOS pode aplicar. No fone do
    /// Mac ele o faz depois do callback, e por isso abaixo de 100% o `verdict` do `snapshot` nunca é
    /// bit-perfect. `scalar` é grampeado em 0..1, então o Swift não precisa validar o próprio input.
    pub fn set_volume(&self, scalar: f32) -> Result<(), PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        let scalar = scalar.clamp(0.0, 1.0);
        self.engine
            .set_volume(scalar)
            .map_err(|message| PlayerError::Device { message })
    }

    /// Nunca espera o engine, mesmo com um `play` lento segurando o mutex dele na aquisição do hog. É o que
    /// permite a interface consultar dez vezes por segundo sem travar. O device só é lido quando avisa que
    /// algo mudou, como o volume mexido por fora, enquanto um volume pedido não chegou a ele, quando a música
    /// para de andar ou, se ele não avisa nada, de tempos em tempos.
    pub fn snapshot(&self) -> Snapshot {
        self.engine.poll_finished();
        let status = self.engine.status();
        Snapshot {
            state: status.state(),
            elapsed_seconds: status.elapsed_seconds(),
            total_seconds: status.total_seconds(),
            underruns: status.underruns(),
            volume_scalar: status.volume(),
            muted: status.muted(),
            current_index: status.current_index(),
            queue_len: status.queue_len(),
            queue_version: status.queue_version(),
            device_suspect: status.device_suspect(),
            problem_seq: status.problem_seq(),
            output_mode: status.output_mode(),
            hog_held: status.hog_held(),
            verdict: status.verdict(),
        }
    }

    /// Troca o modo na hora (ADR 0005). Tocando, a reprodução continua da mesma posição
    /// no modo novo, com o mesmo volume; pausado, indo para o compartilhado, o hog sai na hora.
    /// `PlayerError::Device` quando o modo novo recusou a faixa: o player fica pausado na
    /// posição. O core não guarda a escolha entre sessões; quem guarda é a interface.
    pub fn set_output_mode(&self, mode: OutputMode) -> Result<(), PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        self.engine.reset_timings();
        self.engine
            .set_output_mode(mode)
            .map_err(|message| PlayerError::Device { message })
    }

    /// Confirma ao vivo a suspeita que o `snapshot` levantou e, confirmada, para e solta o
    /// device, com a faixa carregada. `true` quando houve perda; o texto sai em
    /// `last_problem`. Nunca toca em outro device.
    pub fn recover(&self) -> Result<bool, PlayerError> {
        let _command = self.command_lock();
        self.ensure_running()?;
        Ok(self.engine.recover().is_some())
    }

    /// Não pega o lock de comandos: o texto tem mutex próprio.
    pub fn last_problem(&self) -> Option<String> {
        self.engine.status().problem()
    }

    /// Não pega o lock de comandos: a medição tem mutex próprio, então dá para ler logo depois
    /// de um comando sem esperar o seguinte.
    pub fn last_timings(&self) -> TransitionTimings {
        let timings = self.engine.timings();
        TransitionTimings {
            open_ms: timings.open_ms,
            release_ms: timings.release_ms,
            reopen_ms: timings.reopen_ms,
            acquire_ms: timings.acquire_ms,
            volume_ms: timings.volume_ms,
            prefill_ms: timings.prefill_ms,
            start_ms: timings.start_ms,
        }
    }

    /// Solta o device e devolve-o ao estado original — sample rate, formato e volume. Propaga
    /// a falha de restauração em vez de engolir: sem isso o app fecharia e o Mac podia ficar
    /// com outro sample rate sem ninguém saber.
    pub fn shutdown(&self) -> Result<(), PlayerError> {
        self.shutting_down.store(true, Ordering::Release);
        let _command = self.command_lock();
        self.engine
            .shutdown()
            .map_err(|message| PlayerError::Device { message })
    }
}

impl AudioPlayer {
    #[cfg(test)]
    fn with_engine(engine: Engine) -> Arc<Self> {
        Arc::new(Self {
            engine,
            commands: Mutex::new(()),
            shutting_down: AtomicBool::new(false),
        })
    }

    fn command_lock(&self) -> MutexGuard<'_, ()> {
        self.commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn ensure_running(&self) -> Result<(), PlayerError> {
        if self.shutting_down.load(Ordering::Acquire) {
            Err(PlayerError::State {
                message: "o player está encerrando".to_string(),
            })
        } else {
            Ok(())
        }
    }

    fn index_of(&self, id: u64) -> Result<usize, PlayerError> {
        self.engine
            .queue_index_of(id)
            .ok_or_else(|| PlayerError::State {
                message: "a faixa não está mais na fila".to_string(),
            })
    }

    fn execute_manual_action(&self, action: QueueAction) -> Result<TrackFormat, PlayerError> {
        let was_playing = self.engine.state() == PlayerState::Playing;
        let index = match action {
            QueueAction::Load(index) => index,
            QueueAction::Restart => {
                self.engine
                    .queue_position()
                    .0
                    .ok_or_else(|| PlayerError::State {
                        message: "nenhuma faixa selecionada".to_string(),
                    })?
            }
            QueueAction::Stop => {
                return Err(PlayerError::State {
                    message: "fim da fila".to_string(),
                });
            }
        };
        self.load_queue_index(index, was_playing, true)
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "cada comando decide os dois: se toca depois de carregar e se para na falha"
    )]
    fn load_queue_index(
        &self,
        index: usize,
        should_play: bool,
        stop_on_track_failure: bool,
    ) -> Result<TrackFormat, PlayerError> {
        let path = self
            .engine
            .queue_path(index)
            .ok_or_else(|| PlayerError::State {
                message: "índice da fila fora do intervalo".to_string(),
            })?;
        let loaded = match self.engine.load_classified(&path) {
            Ok(track) => track,
            Err(LoadFailure::Track(message)) => {
                self.engine.mark_unplayable(index, message.clone());
                if stop_on_track_failure {
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "o erro que importa é o da faixa, devolvido logo abaixo"
                    )]
                    let _ = self.engine.shutdown();
                    self.engine.set_current_index(Some(index));
                }
                return Err(PlayerError::Load { message });
            }
            Err(LoadFailure::Device(message)) => {
                return Err(PlayerError::Device { message });
            }
            Err(LoadFailure::DeviceLost(message)) => {
                // A faixa pedida ficou carregada, sem device: a fila aponta para ela.
                self.engine.set_current_index(Some(index));
                return Err(PlayerError::Device { message });
            }
        };

        self.engine.set_current_index(Some(index));
        self.engine.clear_unplayable_mark(index);
        if should_play {
            match self.engine.play_classified() {
                Ok(()) => {}
                Err(PlayFailure::Track(message)) => {
                    self.engine.mark_unplayable(index, message.clone());
                    if stop_on_track_failure {
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "o erro que importa é o da faixa, devolvido logo abaixo"
                        )]
                        let _ = self.engine.shutdown();
                        self.engine.set_current_index(Some(index));
                    }
                    return Err(PlayerError::Load { message });
                }
                Err(PlayFailure::State(message)) => {
                    return Err(PlayerError::State { message });
                }
                Err(PlayFailure::Device(message)) => {
                    return Err(PlayerError::Device { message });
                }
            }
        }
        Ok(self.loaded_track().unwrap_or_else(|| track_format(loaded)))
    }
}

fn queue_item(entry: QueueEntry) -> QueueItem {
    QueueItem {
        id: entry.id,
        path: entry.path,
        failure: entry.failure.map(TrackFailure::into_message),
    }
}

fn track_format(track: LoadedTrack) -> TrackFormat {
    TrackFormat {
        sample_rate: track.sample_rate,
        bit_depth: track.bit_depth,
        bitrate_kbps: track.bitrate_kbps,
        channels: track.channels,
        codec: track.codec,
        device_name: track.device_name,
        total_seconds: track.total_seconds,
    }
}

/// O formato de um arquivo, lido sem carregá-lo no player. Função livre de propósito: não
/// passa pelo `Engine` nem pelo lock de comandos, nunca toca no device e pode rodar em
/// paralelo — é o que a fila usa para mostrar a qualidade de cada faixa.
#[uniffi::export]
#[expect(
    clippy::needless_pass_by_value,
    reason = "o uniffi entrega a `String` por valor"
)]
pub fn probe_track(path: String) -> Result<TrackProbe, PlayerError> {
    let source = AudioSource::open(&path).map_err(|message| PlayerError::Load { message })?;
    let format = source.format();
    Ok(TrackProbe {
        sample_rate: format.sample_rate,
        bit_depth: format.bit_depth(),
        bitrate_kbps: format.bitrate_kbps(),
        channels: format.channels,
        codec: source.codec_name().to_string(),
        #[expect(
            clippy::cast_precision_loss,
            reason = "a contagem de frames fica muito abaixo de 2^53, até onde o `f64` é exato"
        )]
        total_seconds: source.total_frames() as f64 / format.sample_rate,
    })
}

/// Interpreta `35`, `35%` ou `-18dB` do mesmo jeito que a linha de comando, para a interface
/// não precisar reimplementar a regra.
#[uniffi::export]
#[expect(
    clippy::needless_pass_by_value,
    reason = "o uniffi entrega a `String` por valor"
)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "a tela recebe o volume em `f32`"
)]
pub fn parse_volume_text(text: String) -> Option<f32> {
    let parsed: VolumeRequest = parse_volume(&text);
    if !parsed.valid || parsed.unit != VolumeUnit::Percent {
        return None;
    }
    // `value` já vem como escalar de 0 a 1; dividir por 100 aqui daria 0,0035 para "35".
    Some(parsed.value as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use audio_hal::ffi::{
        get_property, kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal,
        property_address,
    };

    #[test]
    fn a_perda_do_device_atravessa_a_fronteira() {
        use audio_engine::engine::testing::{dead_device_signals, engine_holding};
        let (engine, sonda, watch) = engine_holding(PlayerState::Playing);
        let player = AudioPlayer::with_engine(engine);
        sonda.set_signals(dead_device_signals());
        watch.record(audio_hal::device_watch::Watched::Alive);

        let suspeita = player.snapshot();
        assert!(suspeita.device_suspect);
        assert_eq!(suspeita.problem_seq, 0);

        assert!(player.recover().expect("recover não deveria falhar"));

        let depois = player.snapshot();
        assert_eq!(depois.state, PlayerState::Loaded);
        assert!(!depois.device_suspect);
        assert_eq!(depois.problem_seq, 1);
        assert!(
            player
                .last_problem()
                .is_some_and(|texto| texto.contains("desconectado"))
        );
    }

    #[test]
    fn remover_a_atual_com_o_device_perdido_deixa_carregada_a_que_assumiu() {
        use audio_engine::engine::testing::{dead_device_signals, engine_holding};
        let (engine, sonda, _watch) = engine_holding(PlayerState::Playing);
        let primeira = audio_hal::fixtures::path("t44_16.flac");
        let segunda = audio_hal::fixtures::path("t96_24.flac");
        engine.append_tracks(vec![primeira, segunda.clone()]);
        engine.set_current_index(Some(0));
        let player = AudioPlayer::with_engine(engine);
        sonda.set_signals(dead_device_signals());
        let atual = player.queue_items()[0].id;

        assert!(matches!(
            player.remove_track_id(atual),
            Err(PlayerError::Device { .. })
        ));

        // A tela mostra a segunda como atual; o Play seguinte não pode tocar a que saiu.
        assert_eq!(player.snapshot().current_index, Some(0));
        assert_eq!(player.snapshot().state, PlayerState::Loaded);
        assert_eq!(player.engine.loaded_path_for_test(), Some(segunda));
    }

    #[test]
    fn o_modo_e_o_hog_seguro_atravessam_a_fronteira() {
        use audio_engine::engine::testing::exclusive_engine;
        let (engine, _sonda, _watch) = exclusive_engine(PlayerState::Paused);
        let player = AudioPlayer::with_engine(engine);
        let antes = player.snapshot();
        assert_eq!(antes.output_mode, OutputMode::Exclusive);
        assert!(antes.hog_held);

        player
            .set_output_mode(OutputMode::Shared)
            .expect("pausado, a troca não adquire nada");

        let depois = player.snapshot();
        assert_eq!(depois.output_mode, OutputMode::Shared);
        assert!(!depois.hog_held, "o hog saiu na hora");
        assert_eq!(depois.state, PlayerState::Paused);
    }

    #[test]
    fn trocar_de_modo_depois_do_shutdown_e_recusado() {
        let player = AudioPlayer::new();
        player
            .shutdown()
            .expect("shutdown em idle deveria funcionar");

        assert!(matches!(
            player.set_output_mode(OutputMode::Shared),
            Err(PlayerError::State { .. })
        ));
    }

    #[test]
    fn recover_sem_device_retido_nao_faz_nada() {
        let player = AudioPlayer::new();
        assert!(!player.recover().expect("recover não deveria falhar"));
        assert_eq!(player.last_problem(), None);
    }

    #[test]
    fn shutdown_fecha_a_fronteira_para_comandos_posteriores() {
        let player = AudioPlayer::new();
        player
            .shutdown()
            .expect("shutdown em idle deveria funcionar");

        assert_eq!(player.append_tracks(vec!["a.flac".to_string()]), 0);
        assert!(matches!(
            player.select_track(0),
            Err(PlayerError::State { .. })
        ));
        assert_eq!(player.snapshot().state, PlayerState::Idle);
        assert_eq!(player.snapshot().queue_len, 0);
    }

    /// Caminhos que não existem: a carga falha na abertura do arquivo, antes de consultar o
    /// device, então o teste não precisa de hardware.
    fn queue_of_missing_files(names: &[&str]) -> Arc<AudioPlayer> {
        let player = AudioPlayer::new();
        player.append_tracks(
            names
                .iter()
                .map(|name| format!("/tmp/hog-audio-id-{name}.flac"))
                .collect(),
        );
        player
    }

    fn queue_paths(player: &AudioPlayer) -> Vec<String> {
        player
            .queue_items()
            .into_iter()
            .map(|item| item.path)
            .collect()
    }

    #[test]
    fn remover_por_id_atinge_a_faixa_certa_depois_de_outra_remocao() {
        let player = queue_of_missing_files(&["a", "b", "c"]);
        let itens = player.queue_items();
        let (b, c) = (itens[1].id, itens[2].id);

        // Com índices, a interface defasada mandaria "remover 1" duas vezes e apagaria b e c
        // só por coincidência; com ids, cada pedido diz qual linha é.
        assert!(
            player
                .remove_track_id(b)
                .expect("deveria remover b")
                .is_none()
        );
        assert!(
            player
                .remove_track_id(c)
                .expect("deveria remover c")
                .is_none()
        );

        assert_eq!(queue_paths(&player), ["/tmp/hog-audio-id-a.flac"]);
    }

    #[test]
    fn id_que_ja_saiu_da_fila_e_recusado_sem_mudar_nada() {
        let player = queue_of_missing_files(&["a", "b"]);
        let b = player.queue_items()[1].id;
        player.remove_track_id(b).expect("deveria remover b");
        let versao = player.snapshot().queue_version;

        assert!(matches!(
            player.remove_track_id(b),
            Err(PlayerError::State { .. })
        ));
        assert!(matches!(
            player.select_track_id(b),
            Err(PlayerError::State { .. })
        ));
        assert_eq!(queue_paths(&player), ["/tmp/hog-audio-id-a.flac"]);
        assert_eq!(player.snapshot().queue_version, versao);
    }

    #[test]
    fn selecionar_por_id_carrega_a_faixa_desse_id() {
        let player = queue_of_missing_files(&["a", "b", "c"]);
        let c = player.queue_items()[2].id;

        // O arquivo não existe: a carga falha, mas a faixa de c passa a ser a atual e fica
        // marcada — é isso que prova que o id chegou à linha certa.
        assert!(matches!(
            player.select_track_id(c),
            Err(PlayerError::Load { .. })
        ));
        assert_eq!(player.snapshot().current_index, Some(2));
        assert!(player.queue_items()[2].failure.is_some());
    }

    #[test]
    fn sondar_devolve_o_formato_que_o_engine_vai_ver() {
        let probe = probe_track(audio_hal::fixtures::path("t96_24.flac")).expect("deveria sondar");
        assert_eq!(probe.sample_rate, 96_000.0);
        assert_eq!(probe.bit_depth, Some(24));
        assert_eq!(probe.bitrate_kbps, None);
        assert_eq!(probe.channels, 2);
        assert_eq!(probe.codec, "flac");
        assert!(
            (probe.total_seconds - 6.0).abs() < 0.01,
            "{}",
            probe.total_seconds
        );
    }

    #[test]
    fn sondar_aac_devolve_bitrate_sem_bit_depth() {
        let probe =
            probe_track(audio_hal::fixtures::path("t44_aac.m4a")).expect("deveria sondar o AAC");

        assert_eq!(probe.bit_depth, None);
        assert!(probe.bitrate_kbps.is_some_and(|kbps| kbps > 0));
        assert_eq!(probe.codec, "aac");
        assert_eq!(probe.sample_rate, 44_100.0);
    }

    #[test]
    fn sondar_arquivo_que_nao_abre_e_falha_de_carga() {
        let result = probe_track("/tmp/hog-audio-nao-existe-sonda.flac".to_string());
        assert!(matches!(result, Err(PlayerError::Load { .. })));
    }

    #[test]
    fn cada_comando_de_transporte_mede_do_zero() {
        let player = AudioPlayer::new();
        player.append_tracks(vec!["/tmp/hog-audio-nao-existe-medicao.flac".to_string()]);

        assert!(player.select_track(0).is_err());
        let carga = player.last_timings();
        assert!(carga.open_ms > 0.0, "a abertura que falhou também custa");
        assert_eq!(carga.acquire_ms, 0.0);

        // Nada carregado: o play é recusado pela transição, antes de abrir arquivo ou tocar
        // no device. Se a medição acumulasse entre comandos, a abertura anterior apareceria.
        assert!(matches!(player.play(), Err(PlayerError::State { .. })));
        assert_eq!(player.last_timings().open_ms, 0.0);
    }

    #[test]
    #[ignore = "precisa de um device de saída real; toma o device por alguns segundos"]
    fn tocar_mede_todas_as_etapas_da_partida() {
        audio_hal::device::testing::wait_for_settled_output();
        let player = AudioPlayer::new();
        player.append_tracks(vec![audio_hal::fixtures::path("t96_24.flac")]);
        player.play().expect("deveria tocar");

        let timings = player.last_timings();
        assert!(timings.reopen_ms > 0.0);
        assert!(timings.acquire_ms > 0.0);
        assert!(timings.prefill_ms > 0.0);
        assert!(timings.start_ms > 0.0);
        player.shutdown().expect("deveria restaurar o device");
    }

    #[test]
    #[ignore = "precisa de um device de saída real; toma o device por alguns segundos"]
    fn trocar_faixa_muda_o_rate_fisico_para_o_da_nova_faixa() {
        audio_hal::device::testing::wait_for_settled_output();
        let player = AudioPlayer::new();
        player.append_tracks(vec![
            audio_hal::fixtures::path("t96_24.flac"),
            audio_hal::fixtures::path("t44_16.flac"),
        ]);
        player.play().expect("deveria tocar a primeira faixa");

        let loaded = player
            .next_track()
            .expect("deveria carregar e tocar a segunda");
        assert_eq!(loaded.sample_rate, 44_100.0);
        assert_eq!(player.engine.state(), PlayerState::Playing);

        let device = player
            .engine
            .current_device_id_for_test()
            .expect("deveria manter o device adquirido");
        let address = property_address(
            kAudioDevicePropertyNominalSampleRate,
            kAudioObjectPropertyScopeGlobal,
        );
        let rate: f64 = get_property(device, &address).expect("deveria ler o rate do device");
        assert!((rate - 44_100.0).abs() < 0.5, "rate físico ficou em {rate}");
        player.shutdown().expect("deveria restaurar o device");
    }

    #[test]
    #[ignore = "precisa de um device de saída real; toma o device por alguns segundos"]
    fn auto_avanco_pula_faixa_invalida_e_para_na_ultima() {
        audio_hal::device::testing::wait_for_settled_output();
        let player = AudioPlayer::new();
        player.append_tracks(vec![
            audio_hal::fixtures::path("t96_24.flac"),
            "/tmp/hog-audio-faixa-invalida.flac".to_string(),
            audio_hal::fixtures::path("t44_16.flac"),
        ]);
        player.play().expect("deveria tocar a primeira faixa");
        player.engine.force_finished_for_test();

        let loaded = player
            .advance()
            .expect("avanço não deveria falhar")
            .expect("deveria encontrar a terceira faixa");
        assert_eq!(loaded.sample_rate, 44_100.0);
        assert_eq!(player.snapshot().current_index, Some(2));
        assert!(player.queue_items()[1].failure.is_some());

        player.engine.force_finished_for_test();
        assert!(player.advance().expect("fim da fila não é erro").is_none());
        let snapshot = player.snapshot();
        assert_eq!(snapshot.state, PlayerState::Finished);
        assert_eq!(snapshot.current_index, Some(2));
        player.shutdown().expect("deveria restaurar o device");
    }

    #[test]
    #[ignore = "precisa negociar o formato com um device de saída real"]
    fn remover_a_faixa_atual_devolve_o_formato_de_quem_assumiu() {
        audio_hal::device::testing::wait_for_settled_output();
        let player = AudioPlayer::new();
        player.append_tracks(vec![
            audio_hal::fixtures::path("t96_24.flac"),
            audio_hal::fixtures::path("t44_16.flac"),
        ]);
        let atual = player.queue_items()[0].id;

        let assumiu = player
            .remove_track_id(atual)
            .expect("deveria remover a atual")
            .expect("a segunda deveria assumir");

        assert_eq!(assumiu.sample_rate, 44_100.0);
        assert_eq!(player.snapshot().current_index, Some(0));
        player.shutdown().expect("deveria encerrar");
    }

    #[test]
    #[ignore = "precisa negociar o formato com um device de saída real"]
    fn arquivo_removido_entre_carga_e_play_e_falha_da_faixa() {
        audio_hal::device::testing::wait_for_settled_output();
        let source = audio_hal::fixtures::path("t44_16.flac");
        let path = std::env::temp_dir().join(format!(
            "hog-audio-playlist-disappeared-{}.flac",
            std::process::id()
        ));
        std::fs::copy(&source, &path).expect("deveria copiar a fixture");

        let player = AudioPlayer::new();
        player.append_tracks(vec![path.to_string_lossy().into_owned()]);
        std::fs::remove_file(&path).expect("deveria remover a cópia antes do play");

        assert!(matches!(player.play(), Err(PlayerError::Load { .. })));
        assert!(player.queue_items()[0].failure.is_some());
        assert_eq!(player.snapshot().queue_version, 2);
    }
}
