//! O modo compartilhado no engine (ADR 0003 do core): o mesmo IOProc, ring e produtora do
//! exclusivo, com outra aquisição, outra soltura, outro volume e outro veredito. A perda do
//! device aqui pausa na mesma posição, em vez de parar.

use coreaudio_sys::AudioObjectID;

use super::{
    Engine, EngineInner, PlayFailure, VolumeOutcome, VolumeStart, begin_explicit_volume,
    negotiate_on,
};
use crate::device::{HoggedDevice, OutputDevice, process_name};
use crate::recovery::{Problem, describe_shared};
use crate::transitions::{Command, PlayerState, next_state};
use crate::volume::VolumeRequest;

/// O rate do device antes do player, lido na primeira aquisição no compartilhado, e o que o
/// player pôs por último. A soltura final compara os dois com o device ao vivo.
pub(super) struct SharedSession {
    device: AudioObjectID,
    uid: String,
    original_rate: f64,
    imposed_rate: f64,
}

impl Engine {
    /// O rate original atravessa as faixas: só a primeira aquisição no device o grava.
    pub(super) fn record_shared_session(
        &self,
        inner: &mut EngineInner,
        device: &OutputDevice,
        rate_before: f64,
        imposed_rate: f64,
    ) {
        let same_device = inner
            .shared_session
            .as_ref()
            .is_some_and(|session| session.device == device.id && session.uid == device.uid);
        if !same_device {
            // Outro device: o anterior recebe a soltura final antes de o novo ganhar sessão.
            let _ = self.end_shared_session(inner);
            inner.shared_session = Some(SharedSession {
                device: device.id,
                uid: device.uid.clone(),
                original_rate: rate_before,
                imposed_rate,
            });
            return;
        }
        if let Some(session) = inner.shared_session.as_mut() {
            session.imposed_rate = imposed_rate;
        }
    }

    /// A soltura final do compartilhado: devolve o rate de antes do player se o device ainda
    /// estiver no rate que ele pôs. Sem sessão, não faz nada.
    pub(super) fn end_shared_session(&self, inner: &mut EngineInner) -> Result<(), String> {
        let Some(session) = inner.shared_session.take() else {
            return Ok(());
        };
        crate::device::restore_shared_rate(
            session.device,
            session.original_rate,
            session.imposed_rate,
        )
    }

    /// O último frame do arquivo que chegou ao device. O ring guarda até 2 s à frente da
    /// reprodução, e o silêncio de underrun não sai dele, então a conta vem do que ele entregou.
    pub(super) fn position_frames(&self, inner: &EngineInner) -> u64 {
        let Some(playback) = inner.playback.as_ref() else {
            return inner.start_frame;
        };
        let delivered = playback
            .ring
            .consumed()
            .checked_div(playback.bytes_per_frame as usize)
            .unwrap_or(0) as u64;
        let total = u64::try_from(self.status.total_frames()).unwrap_or(0);
        (inner.origin_frame + delivered).min(total)
    }

    /// Outro app trocou o rate: o player pausa, mantém o device e a posição, e avisa uma vez.
    /// Brigar pelo rate atropelaria quem o trocou de propósito, como uma DAW.
    pub(super) fn pause_for_rate_change(&self, inner: &mut EngineInner) -> Option<String> {
        if inner.rate_changed_outside {
            return None;
        }
        if let Some(held) = inner.hogged.as_mut() {
            held.stop();
        }
        if inner.state == PlayerState::Playing {
            let target = next_state(inner.state, Command::Pause).unwrap_or(inner.state);
            inner.state = target;
            self.status.set_state(target);
        }
        inner.rate_changed_outside = true;
        let message = describe_shared(Problem::RateChanged, None);
        self.status.publish_problem(message.clone());
        Some(message)
    }

    /// Device perdido no compartilhado: solta o que restou dele e pausa na mesma posição, sem
    /// device. Desplugar o fone nunca leva o som sozinho para as caixas.
    pub(super) fn lose_shared_device(&self, inner: &mut EngineInner, problem: Problem) -> String {
        self.drop_shared_device(inner);
        let app = match problem {
            Problem::HogLost { owner } if owner > 0 => process_name(owner),
            _ => None,
        };
        let message = describe_shared(problem, app.as_deref());
        self.status.publish_problem(message.clone());
        message
    }

    /// Solta o device com a soltura final e fica pausado sem device, na posição em que estava.
    pub(super) fn drop_shared_device(&self, inner: &mut EngineInner) {
        self.release_shared_device(inner);
        self.enter_released_state(inner);
    }

    /// A soltura final do device, guardando a posição, sem mudar o estado. Devolve a posição.
    fn release_shared_device(&self, inner: &mut EngineInner) -> u64 {
        let position = self.position_frames(inner);
        // Sem adotar o volume: no compartilhado ele nunca vira pedido.
        let _ = self.release_device(inner, false);
        let _ = self.end_shared_session(inner);
        inner.device = None;
        inner.decision = None;
        inner.client = None;
        inner.rate_changed_outside = false;
        inner.start_frame = position;
        self.status.hold_position(position);
        position
    }

    fn enter_released_state(&self, inner: &mut EngineInner) {
        let target = next_state(inner.state, Command::DeviceReleased).unwrap_or(inner.state);
        inner.state = target;
        self.status.set_state(target);
    }

    /// A saída padrão para onde seguir: só com o device do compartilhado na mão, e só quando
    /// ela assentou noutro device.
    pub(super) fn default_output_to_follow(&self, inner: &EngineInner) -> Option<OutputDevice> {
        let held = inner.hogged.as_ref().filter(|held| held.is_shared())?;
        let held_id = held.device_id();
        self.probe
            .default_output()
            .filter(|target| target.id != held_id)
    }

    /// Tocando, a reprodução continua no device novo, da mesma posição. Pausado ou no fim, o
    /// device atual é solto, e o próximo Play adquire o novo. Só a recusa do device novo é
    /// problema: o player para na posição, com o motivo.
    pub(super) fn follow_default_output(
        &self,
        inner: &mut EngineInner,
        target: OutputDevice,
    ) -> Option<String> {
        if inner.state != PlayerState::Playing {
            self.drop_shared_device(inner);
            return None;
        }
        let from = self.release_shared_device(inner);
        let name = target.name.clone();
        let Err(reason) = self.start_shared_on(inner, target, from) else {
            return None;
        };
        inner.device = None;
        inner.decision = None;
        self.enter_released_state(inner);
        let message = format!(
            "não consegui seguir a saída padrão para {name}: {reason}; a reprodução pausou"
        );
        self.status.publish_problem(message.clone());
        Some(message)
    }

    /// Negocia com `device` e parte dele, de `from`.
    fn start_shared_on(
        &self,
        inner: &mut EngineInner,
        device: OutputDevice,
        from: u64,
    ) -> Result<(), String> {
        let file_format = inner
            .source
            .as_ref()
            .map(crate::source::AudioSource::format)
            .ok_or_else(|| "nenhum arquivo carregado".to_string())?;
        let decision = negotiate_on(&device, &file_format, inner.mode)?;
        inner.device = Some(device);
        inner.decision = Some(decision);
        self.start_common(inner, true, from)
            .map_err(PlayFailure::into_message)
    }

    /// O Play de quem está pausado com o device do compartilhado na mão.
    pub(super) fn resume_shared(&self, inner: &mut EngineInner) -> Result<(), PlayFailure> {
        match self.live_problem(inner) {
            None => {
                inner.rate_changed_outside = false;
                let held = inner.hogged.as_mut().ok_or_else(|| {
                    PlayFailure::State("pausado sem device; recarregue a faixa".to_string())
                })?;
                held.resume().map_err(PlayFailure::Device)
            }
            // O Play é o pedido explícito de voltar ao rate da faixa, na mesma posição. Se o
            // device não aceitar mais, fica pausado sem ele, ainda na posição.
            Some(Problem::RateChanged | Problem::FormatChanged) => {
                let from = self.position_frames(inner);
                inner.start_frame = from;
                let started = self.start_common(inner, true, from);
                if started.is_err() {
                    self.drop_shared_device(inner);
                }
                started
            }
            // Perdido enquanto pausado: este Play é o que adquire a saída padrão.
            Some(Problem::Disconnected | Problem::HogLost { .. }) => {
                self.drop_shared_device(inner);
                let from = inner.start_frame;
                self.start_common(inner, true, from)
            }
        }
    }
}

/// O volume do compartilhado é o do sistema: sem pedido explícito, nada é escrito e o teto não
/// vale. Com pedido, a escrita e a conferência são as do exclusivo.
pub(super) fn begin_apply_shared_volume(
    held: &mut HoggedDevice,
    device: &OutputDevice,
    request: Option<&VolumeRequest>,
) -> Result<VolumeStart, String> {
    if let Some(request) = request {
        return begin_explicit_volume(held, device, request);
    }
    let (scalar, decibels) = held
        .read_volume()
        .map_or((device.volume, f64::NAN), |(scalar, decibels)| {
            (scalar, decibels)
        });
    Ok(VolumeStart::Decided(VolumeOutcome {
        scalar,
        decibels,
        previous_scalar: scalar,
        lowered_by_ceiling: false,
        warning: None,
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::testing::*;
    use super::super::{Engine, LoadFailure};
    use crate::device_watch::{WatchState, Watched};
    use crate::playback::Playback;
    use crate::recovery::{LiveSignals, SharedBaseline};
    use crate::transitions::PlayerState;

    const ORIGEM: u64 = 10_000;
    const ENTREGUES: u64 = 4_410;
    /// Com o ring à frente do device: o que a produtora leu e ainda não saiu não conta.
    const ESCRITOS: u64 = 8_820;

    fn sinais_compartilhados() -> LiveSignals {
        LiveSignals {
            hog_owner: Some(-1),
            ..sinais_ok()
        }
    }

    /// Um engine tocando no compartilhado, com o ring tendo entregado `ENTREGUES` frames a
    /// partir de `ORIGEM`.
    fn engine_compartilhado(estado: PlayerState) -> (Engine, SondaFalsa, Arc<WatchState>) {
        let sonda = sonda(sinais_compartilhados());
        let engine = Engine::with_probe(Box::new(sonda.clone()));
        let watch = Arc::new(WatchState::new());
        engine.hold_shared_for_test(
            estado,
            SharedBaseline {
                nominal_rate: 44_100.0,
                physical: formato_de_teste(),
            },
            Arc::clone(&watch),
        );
        (engine, sonda, watch)
    }

    impl Engine {
        fn hold_shared_for_test(
            &self,
            state: PlayerState,
            baseline: SharedBaseline,
            watch: Arc<WatchState>,
        ) {
            let path = crate::fixtures::path("t44_16.flac");
            let exclusive = crate::recovery::Baseline {
                pid: PID_DE_TESTE,
                nominal_rate: baseline.nominal_rate,
                physical: baseline.physical,
            };
            self.hold_for_test(state, exclusive, watch, &path);
            let mut inner = self.lock();
            inner.mode = crate::output_mode::OutputMode::Shared;
            inner.source =
                Some(crate::source::AudioSource::open(&path).expect("a fixture deveria abrir"));
            inner.hogged = Some(crate::device::HoggedDevice::with_shared_baseline_for_test(
                baseline,
            ));
            let client = coreaudio_sys::AudioStreamBasicDescription {
                mSampleRate: 44_100.0,
                mFormatID: coreaudio_sys::kAudioFormatLinearPCM,
                mFormatFlags: coreaudio_sys::kAudioFormatFlagIsFloat,
                mBytesPerPacket: 8,
                mFramesPerPacket: 1,
                mBytesPerFrame: 8,
                mChannelsPerFrame: 2,
                mBitsPerChannel: 32,
                mReserved: 0,
            };
            let playback = Playback::new(1 << 20, &client, false, self.status());
            playback.ring.write(&vec![0u8; ESCRITOS as usize * 8]);
            playback.ring.read(&mut vec![0u8; ENTREGUES as usize * 8]);
            inner.playback = Some(Arc::new(playback));
            inner.origin_frame = ORIGEM;
            self.status.set_track_from(264_600, 44_100.0, ORIGEM);
        }
    }

    fn posicao_publicada(engine: &Engine) -> f64 {
        engine.status().elapsed_seconds() * 44_100.0
    }

    #[test]
    fn rate_trocado_por_fora_pausa_sem_soltar_o_device() {
        let (engine, sonda, watch) = engine_compartilhado(PlayerState::Playing);
        sonda.mudar(LiveSignals {
            nominal_rate: Some(48_000.0),
            ..sinais_compartilhados()
        });
        watch.record(Watched::NominalRate);

        engine.poll_finished();
        assert!(engine.status().device_suspect());
        let aviso = engine
            .recover()
            .expect("o rate trocado deveria ser tratado");

        assert!(aviso.contains("rate"), "{aviso}");
        assert_eq!(engine.state(), PlayerState::Paused);
        assert!(engine.holds_device_for_test(), "o device continua retido");
        assert_eq!(
            engine.position_frames(&engine.lock()),
            ORIGEM + ENTREGUES,
            "a posição é a do que chegou ao device"
        );
        assert_eq!(engine.status().problem_seq(), 1);
    }

    #[test]
    fn o_rate_trocado_avisa_uma_vez_so() {
        let (engine, sonda, watch) = engine_compartilhado(PlayerState::Playing);
        sonda.mudar(LiveSignals {
            nominal_rate: Some(48_000.0),
            ..sinais_compartilhados()
        });
        watch.record(Watched::NominalRate);
        engine.poll_finished();
        engine.recover();

        sonda.mudar(LiveSignals {
            nominal_rate: Some(88_200.0),
            ..sinais_compartilhados()
        });
        watch.record(Watched::NominalRate);
        engine.poll_finished();

        assert!(!engine.status().device_suspect());
        assert_eq!(engine.recover(), None);
        assert_eq!(engine.status().problem_seq(), 1);
    }

    #[test]
    fn volume_por_fora_no_compartilhado_nao_faz_nada() {
        let (engine, sonda, watch) = engine_compartilhado(PlayerState::Playing);
        engine.status().set_volume(0.5);
        sonda.mudar_volume(Some(0.25), Some(true));
        watch.record(Watched::Volume);
        watch.record(Watched::Mute);

        engine.poll_finished();

        assert_eq!(engine.status().volume(), Some(0.25), "a tela acompanha");
        assert!(engine.status().muted());
        assert_eq!(engine.requested_volume_for_test(), None, "não vira pedido");
        assert!(!engine.status().device_suspect());
        assert_eq!(sonda.leituras(), 0, "volume não é suspeita de perda");
        assert_eq!(engine.state(), PlayerState::Playing);
    }

    #[test]
    fn hog_de_outro_processo_e_perda_com_a_posicao_mantida() {
        let (engine, sonda, watch) = engine_compartilhado(PlayerState::Playing);
        sonda.mudar(LiveSignals {
            hog_owner: Some(99),
            ..sinais_compartilhados()
        });
        watch.record(Watched::HogMode);

        engine.poll_finished();
        assert!(engine.status().device_suspect());
        let aviso = engine.recover().expect("o hog de outro deveria ser perda");

        assert!(aviso.contains("99") && aviso.contains("pausou"), "{aviso}");
        assert_eq!(engine.state(), PlayerState::Paused);
        assert_eq!(engine.status().state(), PlayerState::Paused);
        assert!(!engine.holds_device_for_test(), "o que restou foi solto");
        assert_eq!(engine.lock().start_frame, ORIGEM + ENTREGUES);
        assert!((posicao_publicada(&engine) - (ORIGEM + ENTREGUES) as f64).abs() < 0.5);
        assert_eq!(engine.current_device_id_for_test(), None);
    }

    #[test]
    fn device_que_sumiu_no_compartilhado_pausa_na_mesma_posicao() {
        let (engine, sonda, watch) = engine_compartilhado(PlayerState::Playing);
        sonda.mudar(LiveSignals {
            alive: Some(false),
            ..sinais_compartilhados()
        });
        watch.record(Watched::Alive);
        engine.poll_finished();

        let aviso = engine.recover().expect("a perda deveria ser confirmada");

        assert!(aviso.contains("desconectado"), "{aviso}");
        assert_eq!(engine.state(), PlayerState::Paused);
        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.lock().start_frame, ORIGEM + ENTREGUES);
    }

    #[test]
    fn depois_do_rate_trocado_o_device_que_some_ainda_e_perda() {
        let (engine, sonda, watch) = engine_compartilhado(PlayerState::Playing);
        sonda.mudar(LiveSignals {
            nominal_rate: Some(48_000.0),
            ..sinais_compartilhados()
        });
        watch.record(Watched::NominalRate);
        engine.poll_finished();
        engine.recover();

        sonda.mudar(LiveSignals {
            alive: Some(false),
            ..sinais_compartilhados()
        });
        watch.record(Watched::Alive);
        engine.poll_finished();

        assert!(engine.status().device_suspect());
        assert!(engine.recover().is_some());
        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Paused);
        assert_eq!(engine.lock().start_frame, ORIGEM + ENTREGUES);
    }

    #[test]
    fn perder_o_device_no_fim_da_faixa_mantem_o_fim() {
        let (engine, sonda, _watch) = engine_compartilhado(PlayerState::Finished);
        sonda.mudar(LiveSignals {
            alive: Some(false),
            ..sinais_compartilhados()
        });

        assert!(engine.recover().is_some());

        // O Play depois do fim recomeça a faixa, com ou sem device.
        assert_eq!(engine.state(), PlayerState::Finished);
        assert!(!engine.holds_device_for_test());
    }

    #[test]
    fn carregar_outra_faixa_com_o_rate_trocado_carrega_sem_device() {
        let (engine, sonda, _watch) = engine_compartilhado(PlayerState::Finished);
        sonda.mudar(LiveSignals {
            nominal_rate: Some(48_000.0),
            ..sinais_compartilhados()
        });

        let resultado = engine.load_classified(&crate::fixtures::path("t96_24.flac"));

        assert!(matches!(resultado, Err(LoadFailure::DeviceLost(_))));
        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Loaded);
        assert_eq!(engine.status().state(), PlayerState::Loaded);
        assert_eq!(
            engine.start_frame_for_test(),
            0,
            "a faixa nova começa do zero"
        );
        assert_eq!(
            engine.loaded_path_for_test(),
            Some(crate::fixtures::path("t96_24.flac"))
        );
    }

    const OUTRA_SAIDA: u32 = 77;

    /// Plugar o fone: a saída padrão muda para outro device, e o listener avisa.
    fn mudar_para_outra_saida(sonda: &SondaFalsa) {
        sonda.mudar_saida_padrao(Some(saida_de_teste(
            OUTRA_SAIDA,
            "Fones de Ouvido Externos",
        )));
        sonda.avisar_saida_padrao();
    }

    #[test]
    fn a_saida_padrao_que_muda_no_compartilhado_e_suspeita() {
        let (engine, sonda, _watch) = engine_compartilhado(PlayerState::Playing);
        mudar_para_outra_saida(&sonda);

        engine.poll_finished();

        assert!(engine.status().device_suspect());
        assert_eq!(
            sonda.leituras_da_saida_padrao(),
            0,
            "o poll não lê a saída padrão; quem lê é o recover"
        );
    }

    #[test]
    fn no_exclusivo_a_saida_padrao_que_muda_e_ignorada() {
        let (engine, sonda, _watch) = engine_retendo(PlayerState::Playing);
        mudar_para_outra_saida(&sonda);

        engine.poll_finished();
        assert!(!engine.status().device_suspect());
        assert_eq!(engine.recover(), None);

        assert!(engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Playing);
        assert_eq!(sonda.leituras_da_saida_padrao(), 0);
    }

    /// Sem hardware, a saída nova recusa a faixa na negociação: é o que prova que o player
    /// soltou o device atual e tentou o novo, a partir da posição.
    #[test]
    fn tocando_a_saida_padrao_nova_que_recusa_a_faixa_pausa_na_posicao() {
        let (engine, sonda, _watch) = engine_compartilhado(PlayerState::Playing);
        mudar_para_outra_saida(&sonda);
        engine.poll_finished();

        let aviso = engine
            .recover()
            .expect("a recusa da saída nova deveria ser avisada");

        assert!(
            aviso.contains("Fones de Ouvido Externos") && aviso.contains("pausou"),
            "{aviso}"
        );
        assert!(
            aviso.contains("formato atual"),
            "a razão é a da negociação: {aviso}"
        );
        assert_eq!(engine.state(), PlayerState::Paused);
        assert_eq!(engine.status().state(), PlayerState::Paused);
        assert!(
            !engine.holds_device_for_test(),
            "o device anterior foi solto"
        );
        assert_eq!(engine.lock().start_frame, ORIGEM + ENTREGUES);
        assert!((posicao_publicada(&engine) - (ORIGEM + ENTREGUES) as f64).abs() < 0.5);
        assert_eq!(
            engine.current_device_id_for_test(),
            None,
            "o próximo Play consulta a saída padrão de novo"
        );
        assert_eq!(engine.status().problem_seq(), 1);
    }

    #[test]
    fn pausado_a_saida_padrao_nova_solta_o_device_na_posicao() {
        let (engine, sonda, _watch) = engine_compartilhado(PlayerState::Paused);
        mudar_para_outra_saida(&sonda);
        engine.poll_finished();

        assert_eq!(engine.recover(), None, "seguir a saída não é problema");

        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Paused);
        assert_eq!(engine.lock().start_frame, ORIGEM + ENTREGUES);
        assert_eq!(engine.current_device_id_for_test(), None);
        assert_eq!(engine.status().problem_seq(), 0);
    }

    #[test]
    fn no_fim_da_faixa_a_saida_padrao_nova_solta_o_device_e_fica_no_fim() {
        let (engine, sonda, _watch) = engine_compartilhado(PlayerState::Finished);
        mudar_para_outra_saida(&sonda);
        engine.poll_finished();

        assert_eq!(engine.recover(), None);

        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Finished);
    }

    #[test]
    fn o_device_que_sumiu_vence_a_saida_padrao_que_mudou() {
        let (engine, sonda, watch) = engine_compartilhado(PlayerState::Playing);
        mudar_para_outra_saida(&sonda);
        sonda.mudar(LiveSignals {
            alive: Some(false),
            ..sinais_compartilhados()
        });
        watch.record(Watched::Alive);
        engine.poll_finished();

        let aviso = engine.recover().expect("a perda deveria ser confirmada");

        assert!(aviso.contains("desconectado"), "{aviso}");
        assert_eq!(engine.state(), PlayerState::Paused);
        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.lock().start_frame, ORIGEM + ENTREGUES);
        assert_eq!(
            sonda.leituras_da_saida_padrao(),
            0,
            "nem chegou a ler a saída"
        );
    }

    /// Ao desplugar o fone, o aviso da saída padrão pode chegar antes do da perda.
    #[test]
    fn o_device_que_some_enquanto_a_saida_padrao_assenta_ainda_vence() {
        let (engine, sonda, _watch) = engine_compartilhado(PlayerState::Playing);
        mudar_para_outra_saida(&sonda);
        sonda.sinais_ao_ler_a_saida(LiveSignals {
            alive: Some(false),
            ..sinais_compartilhados()
        });
        engine.poll_finished();

        let aviso = engine.recover().expect("a perda deveria vencer");

        assert!(
            aviso.contains("desconectado") && !aviso.contains("Fones"),
            "{aviso}"
        );
        assert_eq!(engine.state(), PlayerState::Paused);
        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.lock().start_frame, ORIGEM + ENTREGUES);
        assert_eq!(sonda.leituras_da_saida_padrao(), 1);
    }

    #[test]
    fn a_saida_padrao_que_assenta_no_mesmo_device_nao_muda_nada() {
        let (engine, sonda, _watch) = engine_compartilhado(PlayerState::Playing);
        sonda.avisar_saida_padrao();
        engine.poll_finished();

        assert_eq!(engine.recover(), None);

        assert!(engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Playing);
        assert_eq!(sonda.leituras_da_saida_padrao(), 1);
    }

    #[test]
    fn sem_aviso_da_saida_padrao_o_recover_nao_a_le() {
        let (engine, sonda, _watch) = engine_compartilhado(PlayerState::Playing);
        engine.status().set_device_suspect(true);

        assert_eq!(engine.recover(), None);

        assert!(engine.holds_device_for_test());
        assert_eq!(sonda.leituras_da_saida_padrao(), 0);
    }

    /// Pausado pelo rate trocado, o player ainda segura o device: a saída nova o solta.
    #[test]
    fn pausado_pelo_rate_trocado_a_saida_padrao_nova_ainda_solta_o_device() {
        let (engine, sonda, watch) = engine_compartilhado(PlayerState::Playing);
        sonda.mudar(LiveSignals {
            nominal_rate: Some(48_000.0),
            ..sinais_compartilhados()
        });
        watch.record(Watched::NominalRate);
        engine.poll_finished();
        engine.recover().expect("o rate trocado pausa");

        mudar_para_outra_saida(&sonda);
        engine.poll_finished();
        assert!(engine.status().device_suspect());
        assert_eq!(engine.recover(), None);

        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Paused);
        assert_eq!(engine.lock().start_frame, ORIGEM + ENTREGUES);
    }

    fn device_de_volume_alto() -> crate::device::OutputDevice {
        crate::device::OutputDevice {
            id: coreaudio_sys::kAudioObjectUnknown,
            stream_id: coreaudio_sys::kAudioObjectUnknown,
            name: "caixas".to_string(),
            uid: "caixas".to_string(),
            caps: crate::format::DeviceCaps::default(),
            physical_formats: Vec::new(),
            nominal_rate: 44_100.0,
            volume: 0.9,
            current_family: None,
        }
    }

    /// Um device que nunca passou por aquisição recusa qualquer escrita de volume: é assim que
    /// o teste vê se o compartilhado tentou escrever.
    #[test]
    fn sem_pedido_o_compartilhado_nao_escreve_volume_nem_aplica_o_teto() {
        let device = device_de_volume_alto();
        let mut held = crate::device::HoggedDevice::new();

        let inicio = super::begin_apply_shared_volume(&mut held, &device, None)
            .expect("sem pedido, nada é escrito");

        let super::VolumeStart::Decided(outcome) = inicio else {
            panic!("sem pedido não há escrita à espera de conferência");
        };
        assert_eq!(outcome.scalar, 0.9, "fica o volume do sistema");
        assert!(!outcome.lowered_by_ceiling);
        let pedido = crate::volume::parse_volume("20");
        assert!(
            super::begin_apply_shared_volume(&mut held, &device, Some(&pedido)).is_err(),
            "com pedido, o compartilhado escreve"
        );
    }

    /// O rate do device agora, lido direto do HAL.
    fn rate_do_device(device: u32) -> f64 {
        crate::ffi::get_property::<f64>(
            device,
            &crate::ffi::property_address(
                coreaudio_sys::kAudioDevicePropertyNominalSampleRate,
                coreaudio_sys::kAudioObjectPropertyScopeGlobal,
            ),
        )
        .expect("ler o rate do device")
    }

    fn mesmo_rate(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.5
    }

    /// Uma faixa cujo rate é diferente do atual, para a troca de rate acontecer de verdade.
    fn faixa_noutro_rate(rate_atual: f64) -> (String, f64) {
        if mesmo_rate(rate_atual, 44_100.0) {
            (crate::fixtures::path("t96_24.flac"), 96_000.0)
        } else {
            (crate::fixtures::path("t44_16.flac"), 44_100.0)
        }
    }

    fn tocando_no_compartilhado() -> (Engine, u32, f64, f64) {
        let device = crate::device::query_default_output_device().expect("device");
        let (faixa, rate_da_faixa) = faixa_noutro_rate(device.nominal_rate);
        let engine = Engine::new();
        engine.set_output_mode(crate::output_mode::OutputMode::Shared);
        engine.load(&faixa).expect("deveria carregar");
        engine.play().expect("deveria tocar no compartilhado");
        (engine, device.id, device.nominal_rate, rate_da_faixa)
    }

    #[test]
    #[ignore = "precisa de um device de saída real; troca o rate dele por alguns segundos"]
    fn no_compartilhado_o_hog_fica_sem_dono_e_o_rate_e_o_da_faixa() {
        let (engine, device, rate_original, rate_da_faixa) = tocando_no_compartilhado();
        std::thread::sleep(std::time::Duration::from_millis(300));

        assert_eq!(
            crate::device::hog_owner(device),
            Some(-1),
            "ninguém tem o hog"
        );
        let tocando = rate_do_device(device);
        assert!(mesmo_rate(tocando, rate_da_faixa), "rate {tocando} tocando");
        assert!(engine.status().elapsed_seconds() > 0.0, "o IOProc anda");

        engine
            .shutdown()
            .expect("a soltura final deveria funcionar");
        let depois = rate_do_device(device);
        assert!(
            mesmo_rate(depois, rate_original),
            "a soltura final deveria devolver {rate_original} Hz, está em {depois} Hz"
        );
    }

    #[test]
    #[ignore = "precisa de um device de saída real; troca o rate dele por alguns segundos"]
    fn a_soltura_final_nao_devolve_o_rate_que_outro_app_trocou() {
        let (engine, device, rate_original, rate_da_faixa) = tocando_no_compartilhado();
        let rate_de_outro = [48_000.0, 88_200.0]
            .into_iter()
            .find(|&rate| !mesmo_rate(rate, rate_original) && !mesmo_rate(rate, rate_da_faixa))
            .expect("um terceiro rate");
        let endereco = crate::ffi::property_address(
            coreaudio_sys::kAudioDevicePropertyNominalSampleRate,
            coreaudio_sys::kAudioObjectPropertyScopeGlobal,
        );
        crate::ffi::set_property(device, &endereco, &rate_de_outro);
        std::thread::sleep(std::time::Duration::from_millis(500));

        engine
            .shutdown()
            .expect("a soltura final não deveria falhar");
        let depois = rate_do_device(device);

        crate::ffi::set_property(device, &endereco, &rate_original);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(
            mesmo_rate(depois, rate_de_outro),
            "o rate de quem trocou ({rate_de_outro} Hz) deveria ficar, está em {depois} Hz"
        );
    }

    #[test]
    fn sem_device_o_volume_pedido_fica_para_o_proximo_play() {
        let (engine, sonda, _watch) = engine_compartilhado(PlayerState::Playing);
        sonda.mudar(LiveSignals {
            alive: Some(false),
            ..sinais_compartilhados()
        });
        engine.recover();

        engine
            .set_volume(0.3)
            .expect("sem device, o pedido só fica guardado");

        assert_eq!(engine.requested_volume_for_test(), Some(f64::from(0.3f32)));
    }
}
