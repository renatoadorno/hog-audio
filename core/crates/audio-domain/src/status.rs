//! Os campos que a interface consulta continuamente. Ficam fora do mutex do engine de
//! propósito: a interface lê dez vezes por segundo, e um comando lento — a aquisição do hog
//! leva centenas de milissegundos — travaria a janela se disputasse o mesmo lock.
//!
//! O IOProc escreve `frames_rendered` e `underruns` daqui. Por isso tudo é atômico: são as
//! únicas operações que um callback de tempo real pode fazer com segurança.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::bit_perfect::{Output, Playing, SoundPath, Verdict, VolumeLevel, judge};
use crate::output_mode::OutputMode;
use crate::transitions::PlayerState;

/// O caminho do som num `u32` só: lido em pedaços, ele poderia misturar duas faixas e dizer bit-perfect sem
/// ser. Zero é não haver caminho. Uma saída ou um volume fora da lista vira dúvida.
mod packed_path {
    use super::{Output, OutputMode, SoundPath, VolumeLevel};

    const PRESENT: u32 = 1;
    const LOSSY: u32 = 1 << 1;
    const TUNED: u32 = 1 << 2;
    const SHARED: u32 = 1 << 3;
    const OUTPUT_SHIFT: u32 = 4;
    const VOLUME_SHIFT: u32 = 8;
    const CHANNELS_SHIFT: u32 = 16;
    const NIBBLE: u32 = 0xF;

    // Na ordem em que cada enum os declara.
    const OUTPUTS: [Output; 6] = [
        Output::Headphones,
        Output::Speakers,
        Output::External,
        Output::Bluetooth,
        Output::AirPlay,
        Output::Unrecognized,
    ];
    const VOLUMES: [VolumeLevel; 7] = [
        VolumeLevel::NoControl,
        VolumeLevel::Unreadable,
        VolumeLevel::Muted,
        VolumeLevel::BelowFull,
        VolumeLevel::FullWithGain,
        VolumeLevel::Unbalanced,
        VolumeLevel::Full,
    ];

    pub(super) fn pack(path: Option<SoundPath>) -> u32 {
        let Some(path) = path else {
            return 0;
        };
        let SoundPath {
            lossy,
            tuned,
            mode,
            output,
            channels,
            volume,
        } = path;
        let mut packed = PRESENT;
        if lossy {
            packed |= LOSSY;
        }
        if tuned {
            packed |= TUNED;
        }
        if mode == OutputMode::Shared {
            packed |= SHARED;
        }
        packed
            | (output as u32) << OUTPUT_SHIFT
            | (volume as u32) << VOLUME_SHIFT
            | channels.min(u32::from(u16::MAX)) << CHANNELS_SHIFT
    }

    pub(super) fn unpack(packed: u32) -> Option<SoundPath> {
        if packed & PRESENT == 0 {
            return None;
        }
        let output = packed >> OUTPUT_SHIFT & NIBBLE;
        let volume = packed >> VOLUME_SHIFT & NIBBLE;
        Some(SoundPath {
            lossy: packed & LOSSY != 0,
            tuned: packed & TUNED != 0,
            mode: if packed & SHARED == 0 {
                OutputMode::Exclusive
            } else {
                OutputMode::Shared
            },
            output: OUTPUTS
                .get(output as usize)
                .copied()
                .unwrap_or(Output::Unrecognized),
            channels: packed >> CHANNELS_SHIFT,
            volume: VOLUMES
                .get(volume as usize)
                .copied()
                .unwrap_or(VolumeLevel::Unreadable),
        })
    }
}

#[derive(Debug)]
pub struct SharedStatus {
    state: AtomicU8,
    /// O frame do arquivo em que a reprodução atual começou. Fica fora de `frames_rendered`,
    /// que o watchdog lê para saber se o IOProc continua sendo chamado.
    start_frame: AtomicU64,
    frames_rendered: AtomicU64,
    underruns: AtomicU64,
    /// A faixa desta partida acabou antes da hora.
    ended_early: AtomicBool,
    clipped: AtomicU64,
    total_frames: AtomicI64,
    sample_rate_bits: AtomicU64,
    volume_bits: AtomicU32,
    muted: AtomicBool,
    current_index: AtomicU64,
    queue_len: AtomicU32,
    queue_version: AtomicU64,
    device_suspect: AtomicBool,
    problem_seq: AtomicU64,
    /// Mutex próprio, que o IOProc nunca toca: só o engine escreve e só a interface lê.
    problem: Mutex<Option<String>>,
    /// O modo escolhido, que o botão mostra.
    shared_mode: AtomicBool,
    /// O device está seguro em modo exclusivo agora, que o selo mostra.
    hog_held: AtomicBool,
    /// O caminho do som no device retido (ver `packed_path`). Só o engine escreve, com o lock dele.
    sound_path: AtomicU32,
}

fn state_to_u8(state: PlayerState) -> u8 {
    match state {
        PlayerState::Idle => 0,
        PlayerState::Loaded => 1,
        PlayerState::Playing => 2,
        PlayerState::Paused => 3,
        PlayerState::Finished => 4,
        PlayerState::Failed => 5,
    }
}

fn state_from_u8(value: u8) -> PlayerState {
    match value {
        1 => PlayerState::Loaded,
        2 => PlayerState::Playing,
        3 => PlayerState::Paused,
        4 => PlayerState::Finished,
        5 => PlayerState::Failed,
        _ => PlayerState::Idle,
    }
}

impl SharedStatus {
    pub fn new() -> Self {
        Self {
            state: AtomicU8::new(state_to_u8(PlayerState::Idle)),
            start_frame: AtomicU64::new(0),
            frames_rendered: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            ended_early: AtomicBool::new(false),
            clipped: AtomicU64::new(0),
            total_frames: AtomicI64::new(0),
            sample_rate_bits: AtomicU64::new(0f64.to_bits()),
            // Negativo é "sem volume": nada foi aplicado ainda.
            volume_bits: AtomicU32::new((-1f32).to_bits()),
            muted: AtomicBool::new(false),
            current_index: AtomicU64::new(u64::MAX),
            queue_len: AtomicU32::new(0),
            queue_version: AtomicU64::new(0),
            device_suspect: AtomicBool::new(false),
            problem_seq: AtomicU64::new(0),
            problem: Mutex::new(None),
            shared_mode: AtomicBool::new(false),
            hog_held: AtomicBool::new(false),
            sound_path: AtomicU32::new(packed_path::pack(None)),
        }
    }

    /// `None` ao soltar o device.
    pub fn set_sound_path(&self, path: Option<SoundPath>) {
        self.sound_path
            .store(packed_path::pack(path), Ordering::Release);
    }

    pub fn sound_path(&self) -> Option<SoundPath> {
        packed_path::unpack(self.sound_path.load(Ordering::Acquire))
    }

    /// O que o player pode dizer do som de agora. `None` sem device retido: ainda não há o que conferir.
    pub fn verdict(&self) -> Option<Verdict> {
        // Antes do caminho: uma troca de faixa entre as duas leituras zera estes, e o caminho antigo
        // apareceria sem os problemas dele.
        let playing = Playing {
            ended_early: self.ended_early.load(Ordering::Acquire),
            underruns: self.underruns(),
            confirmed: !self.device_suspect(),
        };
        let path = self.sound_path()?;
        Some(judge(&path, playing))
    }

    pub fn set_output_mode(&self, mode: OutputMode) {
        self.shared_mode
            .store(mode == OutputMode::Shared, Ordering::Release);
    }

    pub fn output_mode(&self) -> OutputMode {
        if self.shared_mode.load(Ordering::Acquire) {
            OutputMode::Shared
        } else {
            OutputMode::Exclusive
        }
    }

    pub fn set_hog_held(&self, held: bool) {
        self.hog_held.store(held, Ordering::Release);
    }

    pub fn hog_held(&self) -> bool {
        self.hog_held.load(Ordering::Acquire)
    }

    pub fn set_state(&self, state: PlayerState) {
        self.state.store(state_to_u8(state), Ordering::Release);
    }

    pub fn state(&self) -> PlayerState {
        state_from_u8(self.state.load(Ordering::Acquire))
    }

    pub fn set_track(&self, total_frames: i64, sample_rate: f64) {
        self.set_track_from(total_frames, sample_rate, 0);
    }

    /// Como `set_track`, com a reprodução partindo de `start_frame` do arquivo.
    pub fn set_track_from(&self, total_frames: i64, sample_rate: f64, start_frame: u64) {
        // A interface lê estes campos concorrentemente, sem lock e sem esperar este método
        // terminar. Zerar o progresso antes de publicar total/taxa é o que garante isso: na
        // ordem inversa, uma leitura intercalada veria o total da faixa nova com o decorrido
        // da faixa anterior e mostraria a faixa nova já no fim. A posição vem por último pelo
        // mesmo motivo.
        self.reset_progress();
        self.sample_rate_bits
            .store(sample_rate.to_bits(), Ordering::Release);
        self.total_frames.store(total_frames, Ordering::Release);
        self.start_frame.store(start_frame, Ordering::Release);
    }

    /// O player soltou o device e guardou a posição: o decorrido fica nela até o próximo Play.
    pub fn hold_position(&self, frame: u64) {
        self.frames_rendered.store(0, Ordering::Release);
        self.start_frame.store(frame, Ordering::Release);
    }

    pub fn total_frames(&self) -> i64 {
        self.total_frames.load(Ordering::Acquire)
    }

    pub fn reset_progress(&self) {
        self.start_frame.store(0, Ordering::Release);
        self.frames_rendered.store(0, Ordering::Release);
        self.underruns.store(0, Ordering::Release);
        self.ended_early.store(false, Ordering::Release);
        self.clipped.store(0, Ordering::Release);
    }

    /// Chamado pelo IOProc. `Relaxed` basta: ninguém sincroniza dados com este contador.
    pub fn add_frames(&self, frames: u64) {
        self.frames_rendered.fetch_add(frames, Ordering::Relaxed);
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "a contagem de frames fica muito abaixo de 2^53, até onde o `f64` é exato"
    )]
    pub fn elapsed_seconds(&self) -> f64 {
        // A taxa é lida uma única vez porque um set_track() pode correr entre dois loads
        // independentes; ler via total_seconds() aqui misturaria o decorrido de uma taxa
        // com o total de outra.
        let rate = f64::from_bits(self.sample_rate_bits.load(Ordering::Acquire));
        if rate <= 0.0 {
            return 0.0;
        }
        let frames =
            self.start_frame.load(Ordering::Acquire) + self.frames_rendered.load(Ordering::Relaxed);
        let elapsed = frames as f64 / rate;
        let total = self.total_frames.load(Ordering::Acquire) as f64 / rate;
        if total > 0.0 && elapsed > total {
            total
        } else {
            elapsed
        }
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "a contagem de frames fica muito abaixo de 2^53, até onde o `f64` é exato"
    )]
    pub fn total_seconds(&self) -> f64 {
        let rate = f64::from_bits(self.sample_rate_bits.load(Ordering::Acquire));
        if rate <= 0.0 {
            return 0.0;
        }
        self.total_frames.load(Ordering::Acquire) as f64 / rate
    }

    pub fn add_underrun(&self) {
        self.underruns.fetch_add(1, Ordering::Relaxed);
    }

    /// `Acquire` por causa de `verdict`: quem lê o contador zerado tem de ver também o caminho já apagado.
    pub fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Acquire)
    }

    pub fn mark_ended_early(&self) {
        self.ended_early.store(true, Ordering::Release);
    }

    /// Amostras que a afinação levou além do fundo de escala. Diferente de underrun: não é
    /// falha de alimentação, é sinal distorcido — e sem contador ninguém descobre, porque
    /// clipping não interrompe nada, só soa pior.
    pub fn add_clipped(&self, count: u64) {
        self.clipped.fetch_add(count, Ordering::Relaxed);
    }

    pub fn clipped(&self) -> u64 {
        self.clipped.load(Ordering::Relaxed)
    }

    pub fn set_volume(&self, scalar: f32) {
        self.volume_bits.store(scalar.to_bits(), Ordering::Release);
    }

    /// `None` antes de haver device e para device sem controle de volume, que o engine
    /// publica como escalar negativo.
    pub fn volume(&self) -> Option<f32> {
        let scalar = f32::from_bits(self.volume_bits.load(Ordering::Acquire));
        (scalar >= 0.0).then_some(scalar)
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Release);
    }

    pub fn muted(&self) -> bool {
        self.muted.load(Ordering::Acquire)
    }

    pub fn set_queue_state(&self, current: Option<usize>, len: usize) {
        self.current_index.store(
            current.map_or(u64::MAX, |index| index as u64),
            Ordering::Release,
        );
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a fila não chega perto de 2^32 faixas"
        )]
        self.queue_len.store(len as u32, Ordering::Release);
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "a fila não chega perto de 2^32 faixas"
    )]
    pub fn current_index(&self) -> Option<u32> {
        let index = self.current_index.load(Ordering::Acquire);
        (index != u64::MAX).then_some(index as u32)
    }

    pub fn queue_len(&self) -> u32 {
        self.queue_len.load(Ordering::Acquire)
    }

    pub fn bump_queue_version(&self) {
        self.queue_version.fetch_add(1, Ordering::AcqRel);
    }

    pub fn queue_version(&self) -> u64 {
        self.queue_version.load(Ordering::Acquire)
    }

    /// Os frames que o IOProc entregou, sem o teto da duração: é o que prova que ele ainda
    /// está sendo chamado.
    pub fn frames_rendered(&self) -> u64 {
        self.frames_rendered.load(Ordering::Relaxed)
    }

    /// Marcada pelo poll quando o device parece perdido; quem confirma e age é o `recover`.
    pub fn set_device_suspect(&self, suspect: bool) {
        self.device_suspect.store(suspect, Ordering::Release);
    }

    pub fn device_suspect(&self) -> bool {
        self.device_suspect.load(Ordering::Acquire)
    }

    /// O texto primeiro e a sequência depois: quem vê a sequência nova já encontra o texto.
    pub fn publish_problem(&self, message: String) {
        *self.problem.lock().unwrap_or_else(PoisonError::into_inner) = Some(message);
        self.problem_seq.fetch_add(1, Ordering::AcqRel);
    }

    pub fn clear_problem(&self) {
        *self.problem.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    pub fn problem_seq(&self) -> u64 {
        self.problem_seq.load(Ordering::Acquire)
    }

    pub fn problem(&self) -> Option<String> {
        self.problem
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Default for SharedStatus {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bit_perfect::Doubt;

    #[test]
    fn todo_estado_sobrevive_a_ida_e_volta_para_u8() {
        // Um mapeamento errado aqui é silencioso: a interface mostraria "pausado" com o
        // player tocando, sem nenhum erro em lugar nenhum.
        for estado in [
            PlayerState::Idle,
            PlayerState::Loaded,
            PlayerState::Playing,
            PlayerState::Paused,
            PlayerState::Finished,
            PlayerState::Failed,
        ] {
            let status = SharedStatus::new();
            status.set_state(estado);
            assert_eq!(status.state(), estado);
        }
    }

    #[test]
    fn comeca_em_idle_e_zerado() {
        let status = SharedStatus::new();
        assert_eq!(status.state(), PlayerState::Idle);
        assert_eq!(status.elapsed_seconds(), 0.0);
        assert_eq!(status.underruns(), 0);
    }

    #[test]
    fn frames_viram_segundos_pela_taxa_de_amostragem() {
        let status = SharedStatus::new();
        status.set_track(96_000 * 10, 96_000.0);
        status.add_frames(48_000);
        assert!((status.elapsed_seconds() - 0.5).abs() < 1e-9);
        assert!((status.total_seconds() - 10.0).abs() < 1e-9);
    }

    #[test]
    fn a_faixa_que_parte_de_uma_posicao_mostra_o_decorrido_desde_o_inicio_do_arquivo() {
        let status = SharedStatus::new();
        status.set_track(1_000, 100.0);
        status.add_frames(300);

        status.set_track_from(1_000, 100.0, 400);
        assert!((status.elapsed_seconds() - 4.0).abs() < 1e-9);
        status.add_frames(50);
        assert!((status.elapsed_seconds() - 4.5).abs() < 1e-9);
        // O watchdog compara os frames do IOProc entre duas leituras: a posição não entra.
        assert_eq!(status.frames_rendered(), 50);
    }

    #[test]
    fn sem_device_o_decorrido_fica_na_posicao_guardada() {
        let status = SharedStatus::new();
        status.set_track_from(1_000, 100.0, 200);
        status.add_frames(300);

        status.hold_position(450);

        assert!((status.elapsed_seconds() - 4.5).abs() < 1e-9);
        assert_eq!(status.frames_rendered(), 0);
        assert_eq!(status.total_frames(), 1_000);
    }

    #[test]
    fn carregar_ou_zerar_o_progresso_volta_ao_inicio_do_arquivo() {
        let status = SharedStatus::new();
        status.set_track_from(1_000, 100.0, 400);
        status.reset_progress();
        assert_eq!(status.elapsed_seconds(), 0.0);

        status.set_track_from(1_000, 100.0, 400);
        status.set_track(1_000, 100.0);
        assert_eq!(status.elapsed_seconds(), 0.0);
    }

    #[test]
    fn o_decorrido_nunca_passa_da_duracao_total() {
        // O último bloco do IOProc conta o silêncio de preenchimento; sem o teto a interface
        // mostraria a faixa passando do fim.
        let status = SharedStatus::new();
        status.set_track(1_000, 1_000.0);
        status.add_frames(5_000);
        assert!((status.elapsed_seconds() - 1.0).abs() < 1e-9);
    }

    /// Zero frames é duração não declarada, como a de um FLAC gravado ao vivo, e não um teto.
    #[test]
    fn sem_duracao_declarada_o_decorrido_continua_contando() {
        let status = SharedStatus::new();
        status.set_track(0, 1_000.0);
        status.add_frames(5_000);
        assert!((status.elapsed_seconds() - 5.0).abs() < 1e-9);
    }

    #[test]
    fn o_modo_o_hog_e_as_amostras_ceifadas_sobrevivem_a_ida_e_volta() {
        let status = SharedStatus::new();
        for mode in [OutputMode::Shared, OutputMode::Exclusive] {
            status.set_output_mode(mode);
            assert_eq!(status.output_mode(), mode);
        }
        for held in [true, false] {
            status.set_hog_held(held);
            assert_eq!(status.hog_held(), held);
        }
        status.add_clipped(3);
        status.add_clipped(4);
        assert_eq!(status.clipped(), 7);
    }

    #[test]
    fn o_veredito_so_existe_com_device_e_duvida_do_device_suspeito() {
        let status = SharedStatus::new();
        assert_eq!(status.verdict(), None);
        status.set_sound_path(Some(SoundPath {
            lossy: false,
            tuned: false,
            mode: OutputMode::Exclusive,
            output: Output::Headphones,
            channels: 2,
            volume: VolumeLevel::Full,
        }));
        assert_eq!(status.verdict(), Some(Verdict::BitPerfect));
        status.set_device_suspect(true);
        let unconfirmed = Verdict::Unknown {
            doubt: Doubt::DeviceUnconfirmed,
        };
        assert_eq!(status.verdict(), Some(unconfirmed));
    }

    #[test]
    fn sem_faixa_carregada_o_decorrido_e_zero() {
        let status = SharedStatus::new();
        status.add_frames(500);
        assert_eq!(status.elapsed_seconds(), 0.0);
    }

    #[test]
    fn reset_zera_o_progresso_mas_preserva_a_faixa() {
        let status = SharedStatus::new();
        status.set_track(96_000, 96_000.0);
        status.add_frames(48_000);
        status.add_underrun();
        status.reset_progress();
        assert_eq!(status.elapsed_seconds(), 0.0);
        assert_eq!(status.underruns(), 0);
        assert!((status.total_seconds() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn o_volume_sobrevive_a_ida_e_volta() {
        let status = SharedStatus::new();
        status.set_volume(0.375);
        assert_eq!(status.volume(), Some(0.375));
    }

    #[test]
    fn sem_device_ou_sem_controle_nao_ha_volume() {
        let status = SharedStatus::new();
        assert_eq!(status.volume(), None);
        // É o que `apply_volume` publica para device sem controle de volume.
        status.set_volume(-1.0);
        assert_eq!(status.volume(), None);
    }

    #[test]
    fn o_mudo_sobrevive_a_ida_e_volta() {
        let status = SharedStatus::new();
        assert!(!status.muted());
        status.set_muted(true);
        assert!(status.muted());
    }

    #[test]
    fn publicar_um_problema_avanca_a_sequencia_e_guarda_o_texto() {
        let status = SharedStatus::new();
        assert_eq!(status.problem_seq(), 0);
        assert_eq!(status.problem(), None);

        status.publish_problem("o device sumiu".to_string());
        assert_eq!(status.problem_seq(), 1);
        assert_eq!(status.problem().as_deref(), Some("o device sumiu"));

        // Limpar não é um problema novo: a interface não pode reexibir nada por causa disto.
        status.clear_problem();
        assert_eq!(status.problem_seq(), 1);
        assert_eq!(status.problem(), None);
    }

    #[test]
    fn a_suspeita_de_device_sobrevive_a_ida_e_volta() {
        let status = SharedStatus::new();
        assert!(!status.device_suspect());
        status.set_device_suspect(true);
        assert!(status.device_suspect());
        status.set_device_suspect(false);
        assert!(!status.device_suspect());
    }

    #[test]
    fn todo_caminho_do_som_sobrevive_a_ida_e_volta() {
        let status = SharedStatus::new();
        assert_eq!(status.sound_path(), None);
        for output in [
            Output::Headphones,
            Output::Speakers,
            Output::External,
            Output::Bluetooth,
            Output::AirPlay,
            Output::Unrecognized,
        ] {
            for volume in [
                VolumeLevel::NoControl,
                VolumeLevel::Unreadable,
                VolumeLevel::Muted,
                VolumeLevel::BelowFull,
                VolumeLevel::FullWithGain,
                VolumeLevel::Unbalanced,
                VolumeLevel::Full,
            ] {
                for (lossy, tuned, mode, channels) in [
                    (false, false, OutputMode::Exclusive, 2),
                    (true, false, OutputMode::Exclusive, 1),
                    (false, true, OutputMode::Exclusive, 8),
                    (false, false, OutputMode::Shared, 6),
                ] {
                    let path = Some(SoundPath {
                        lossy,
                        tuned,
                        mode,
                        output,
                        channels,
                        volume,
                    });
                    status.set_sound_path(path);
                    assert_eq!(status.sound_path(), path);
                }
            }
        }
        status.set_sound_path(None);
        assert_eq!(status.sound_path(), None);
    }

    /// Na troca de faixa o engine apaga o caminho e depois zera os contadores. Um poll que juntasse o caminho
    /// antigo aos contadores já zerados diria bit-perfect de uma faixa que falhou. Num teste comum isso quase
    /// nunca aparece: quem acusa a ordem que falta é o Miri.
    #[test]
    fn o_veredito_nao_junta_o_caminho_antigo_aos_contadores_zerados() {
        // Um de cada vez: com os dois marcados, um deles bastaria para esconder a falta da ordem no outro.
        let failures: [fn(&SharedStatus); 2] =
            [SharedStatus::add_underrun, SharedStatus::mark_ended_early];
        for fail in failures {
            for _ in 0..20 {
                let status = SharedStatus::new();
                status.set_sound_path(Some(SoundPath {
                    lossy: false,
                    tuned: false,
                    mode: OutputMode::Exclusive,
                    output: Output::External,
                    channels: 2,
                    volume: VolumeLevel::Full,
                }));
                fail(&status);

                std::thread::scope(|threads| {
                    threads.spawn(|| {
                        status.set_sound_path(None);
                        status.reset_progress();
                    });
                    while let Some(verdict) = status.verdict() {
                        assert_ne!(verdict, Verdict::BitPerfect);
                        std::thread::yield_now();
                    }
                });
            }
        }
    }

    /// Canais demais para o espaço deles não podem voltar como estéreo.
    #[test]
    fn canais_que_nao_cabem_continuam_sendo_muitos() {
        let status = SharedStatus::new();
        status.set_sound_path(Some(SoundPath {
            lossy: false,
            tuned: false,
            mode: OutputMode::Exclusive,
            output: Output::External,
            channels: (1 << 16) + 2,
            volume: VolumeLevel::Full,
        }));
        assert!(status.sound_path().is_some_and(|path| path.channels > 2));
    }

    #[test]
    fn os_frames_brutos_nao_param_no_total_da_faixa() {
        // O watchdog precisa ver o IOProc andando mesmo depois de o decorrido parar no total.
        let status = SharedStatus::new();
        status.set_track(1_000, 1_000.0);
        status.add_frames(5_000);
        assert_eq!(status.frames_rendered(), 5_000);
    }

    #[test]
    fn estado_barato_da_fila_sobrevive_a_ida_e_volta() {
        let status = SharedStatus::new();
        assert_eq!(status.current_index(), None);
        assert_eq!(status.queue_len(), 0);
        assert_eq!(status.queue_version(), 0);

        status.set_queue_state(Some(7), 12);
        status.bump_queue_version();
        assert_eq!(status.current_index(), Some(7));
        assert_eq!(status.queue_len(), 12);
        assert_eq!(status.queue_version(), 1);
    }
}
