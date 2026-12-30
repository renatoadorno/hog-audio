//! O modo compartilhado no engine (ADR 0005): o mesmo IOProc, ring e produtora do
//! exclusivo, com outra aquisição, outra soltura, outro volume e outro veredito. A perda do
//! device aqui pausa na mesma posição, em vez de parar.

use audio_hal::ffi::AudioObjectID;

use super::{Engine, EngineInner, PlayFailure, VolumeOutcome, VolumeStart, begin_explicit_volume};
use audio_domain::format::same_rate;
use audio_domain::recovery::{Problem, describe_shared};
use audio_domain::transitions::{Command, PlayerState, next_state};
use audio_domain::volume::VolumeRequest;
use audio_hal::device::{HoggedDevice, OutputDevice, process_name};

/// O rate do device antes do player, lido na primeira aquisição no compartilhado, e o que o
/// player pôs por último. A soltura final compara os dois com o device ao vivo.
pub(super) struct SharedSession {
    device: AudioObjectID,
    uid: String,
    original_rate: f64,
    imposed_rate: f64,
}

impl SharedSession {
    fn is_for(&self, device: &OutputDevice) -> bool {
        self.device == device.id && self.uid == device.uid
    }
}

impl Engine {
    /// O rate original atravessa as faixas: só a primeira aquisição no device o grava.
    pub(super) fn record_shared_session(
        inner: &mut EngineInner,
        device: &OutputDevice,
        rate_before: f64,
        imposed_rate: f64,
    ) {
        if let Some(session) = inner.shared_session.as_mut()
            && session.is_for(device)
        {
            session.imposed_rate = imposed_rate;
            return;
        }
        // Antes da soltura abaixo: o device já está no rate da faixa, e cobrar a dívida dele agora o tiraria dali.
        let original_rate = Self::take_unreturned_rate(inner, device, rate_before);
        // Outro device: o anterior recebe a soltura final antes de o novo ganhar sessão.
        #[expect(
            clippy::let_underscore_must_use,
            reason = "o device anterior que não aceita o rate de volta não pode impedir o uso do novo"
        )]
        let _ = Self::end_shared_session(inner);
        inner.shared_session = Some(SharedSession {
            device: device.id,
            uid: device.uid.clone(),
            original_rate,
            imposed_rate,
        });
    }

    /// O rate de antes do player em `device`. Se uma volta anterior falhou e o device continua onde o player o
    /// deixou, é o que ela ainda deve; se alguém o mudou depois, vale o de agora.
    fn take_unreturned_rate(
        inner: &mut EngineInner,
        device: &OutputDevice,
        rate_before: f64,
    ) -> f64 {
        let owed = inner
            .unreturned_rates
            .iter()
            .position(|session| session.is_for(device))
            .map(|index| inner.unreturned_rates.remove(index));
        match owed {
            Some(session) if same_rate(session.imposed_rate, rate_before) => session.original_rate,
            Some(_) | None => rate_before,
        }
    }

    /// A soltura final do compartilhado: devolve o rate de antes do player se o device ainda
    /// estiver no rate que ele pôs. A volta que falha fica guardada, e a próxima soltura final a tenta de novo:
    /// esquecida, o `shutdown` diria que deu certo. Devolve o erro mais antigo.
    ///
    /// Cada device que aceita o rate e não o assume segura o lock por até 2 s, que é o prazo de `wait_for_rate`. Só
    /// há mais de um quando uma volta anterior já falhou.
    pub(super) fn end_shared_session(inner: &mut EngineInner) -> Result<(), String> {
        let mut sessions = std::mem::take(&mut inner.unreturned_rates);
        sessions.extend(inner.shared_session.take());
        let mut oldest = Ok(());
        for session in sessions {
            let returned = audio_hal::device::restore_shared_rate(
                session.device,
                session.original_rate,
                session.imposed_rate,
            );
            if returned.is_err() {
                inner.unreturned_rates.push(session);
            }
            if oldest.is_ok() {
                oldest = returned;
            }
        }
        oldest
    }

    /// O último frame do arquivo que chegou ao device. O ring guarda até 2 s à frente da
    /// reprodução, e o silêncio de underrun não sai dele, então a conta vem do que ele entregou.
    pub(super) fn position_frames(&self, inner: &EngineInner) -> u64 {
        let Some(playback) = inner.playback.as_ref() else {
            return inner.start_frame;
        };
        let delivered = playback
            .ring()
            .consumed()
            .checked_div(playback.bytes_per_frame() as usize)
            .unwrap_or(0) as u64;
        let position = inner.origin_frame + delivered;
        match u64::try_from(self.status.total_frames()) {
            // Um FLAC pode não declarar a duração, e ela chega como 0: não é um limite.
            Ok(0) | Err(_) => position,
            Ok(total) => position.min(total),
        }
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
            Problem::Disconnected
            | Problem::HogLost { .. }
            | Problem::FormatChanged
            | Problem::RateChanged => None,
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
        let (position, _) = self.release_at_position(inner);
        inner.device = None;
        inner.decision = None;
        position
    }

    /// Solta o device do modo em vigor e guarda a posição, sem mudar o estado nem esquecer o
    /// device negociado; no compartilhado, é a soltura final. Devolve a posição e o que a
    /// restauração relatou.
    pub(super) fn release_at_position(&self, inner: &mut EngineInner) -> (u64, Result<(), String>) {
        let position = self.position_frames(inner);
        // Sem adotar o volume: no compartilhado ele nunca vira pedido, e a troca de modo o leva
        // por conta própria.
        let released = self.release_device(inner, false);
        let ended = Self::end_shared_session(inner);
        inner.client = None;
        inner.rate_changed_outside = false;
        inner.start_frame = position;
        self.status.hold_position(position);
        (position, released.and(ended))
    }

    pub(super) fn enter_released_state(&self, inner: &mut EngineInner) {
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
            .default_output(None)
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
        let Err(reason) = self.start_on(inner, target, from) else {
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

    /// Parte de `from` em `device`, no modo escolhido.
    pub(super) fn start_on(
        &self,
        inner: &mut EngineInner,
        device: OutputDevice,
        from: u64,
    ) -> Result<(), String> {
        inner.device = Some(device);
        self.start_common(inner, from)
            .map_err(PlayFailure::into_message)
    }

    /// O Play de quem está pausado com o device do compartilhado na mão.
    pub(super) fn resume_shared(&self, inner: &mut EngineInner) -> Result<(), PlayFailure> {
        match self.live_problem(inner) {
            None => {
                self.deliver_volume(inner).map_err(PlayFailure::Device)?;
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
                let started = self.start_common(inner, from);
                if started.is_err() {
                    self.drop_shared_device(inner);
                }
                started
            }
            // Perdido enquanto pausado: este Play é o que adquire a saída padrão.
            Some(Problem::Disconnected | Problem::HogLost { .. }) => {
                self.drop_shared_device(inner);
                let from = inner.start_frame;
                self.start_common(inner, from)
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
    let (scalar, decibels) = held.read_volume().unwrap_or((device.volume, f64::NAN));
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
    #![expect(
        clippy::cast_precision_loss,
        reason = "as posições destes testes são pequenas"
    )]

    use super::super::testing::*;
    use super::super::{Engine, LoadFailure};
    use audio_domain::recovery::LiveSignals;
    use audio_domain::transitions::PlayerState;
    use audio_hal::device_watch::Watched;

    #[test]
    fn rate_trocado_por_fora_pausa_sem_soltar_o_device() {
        let (engine, sonda, watch) = shared_engine(PlayerState::Playing);
        sonda.set_signals(LiveSignals {
            nominal_rate: Some(48_000.0),
            ..shared_signals()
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
            ORIGIN + DELIVERED,
            "a posição é a do que chegou ao device"
        );
        assert_eq!(engine.status().problem_seq(), 1);
    }

    #[test]
    fn o_rate_trocado_avisa_uma_vez_so() {
        let (engine, sonda, watch) = shared_engine(PlayerState::Playing);
        sonda.set_signals(LiveSignals {
            nominal_rate: Some(48_000.0),
            ..shared_signals()
        });
        watch.record(Watched::NominalRate);
        engine.poll_finished();
        engine.recover();

        sonda.set_signals(LiveSignals {
            nominal_rate: Some(88_200.0),
            ..shared_signals()
        });
        watch.record(Watched::NominalRate);
        engine.poll_finished();

        assert!(!engine.status().device_suspect());
        assert_eq!(engine.recover(), None);
        assert_eq!(engine.status().problem_seq(), 1);
    }

    #[test]
    fn volume_por_fora_no_compartilhado_nao_faz_nada() {
        let (engine, sonda, watch) = shared_engine(PlayerState::Playing);
        engine.status().set_volume(0.5);
        sonda.set_volume(Some(0.25), Some(true));
        watch.record(Watched::Volume);
        watch.record(Watched::Mute);

        engine.poll_finished();

        assert_eq!(engine.status().volume(), Some(0.25), "a tela acompanha");
        assert!(engine.status().muted());
        assert_eq!(engine.requested_volume_for_test(), None, "não vira pedido");
        assert!(!engine.status().device_suspect());
        assert_eq!(sonda.signal_reads(), 0, "volume não é suspeita de perda");
        assert_eq!(engine.state(), PlayerState::Playing);
    }

    #[test]
    fn hog_de_outro_processo_e_perda_com_a_posicao_mantida() {
        let (engine, sonda, watch) = shared_engine(PlayerState::Playing);
        sonda.set_signals(LiveSignals {
            hog_owner: Some(99),
            ..shared_signals()
        });
        watch.record(Watched::HogMode);

        engine.poll_finished();
        assert!(engine.status().device_suspect());
        let aviso = engine.recover().expect("o hog de outro deveria ser perda");

        assert!(aviso.contains("99") && aviso.contains("pausou"), "{aviso}");
        assert_eq!(engine.state(), PlayerState::Paused);
        assert_eq!(engine.status().state(), PlayerState::Paused);
        assert!(!engine.holds_device_for_test(), "o que restou foi solto");
        assert_eq!(engine.lock().start_frame, ORIGIN + DELIVERED);
        assert!((published_position(&engine) - (ORIGIN + DELIVERED) as f64).abs() < 0.5);
        assert_eq!(engine.current_device_id_for_test(), None);
    }

    #[test]
    fn device_que_sumiu_no_compartilhado_pausa_na_mesma_posicao() {
        let (engine, sonda, watch) = shared_engine(PlayerState::Playing);
        sonda.set_signals(LiveSignals {
            alive: Some(false),
            ..shared_signals()
        });
        watch.record(Watched::Alive);
        engine.poll_finished();

        let aviso = engine.recover().expect("a perda deveria ser confirmada");

        assert!(aviso.contains("desconectado"), "{aviso}");
        assert_eq!(engine.state(), PlayerState::Paused);
        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.lock().start_frame, ORIGIN + DELIVERED);
    }

    #[test]
    fn depois_do_rate_trocado_o_device_que_some_ainda_e_perda() {
        let (engine, sonda, watch) = shared_engine(PlayerState::Playing);
        sonda.set_signals(LiveSignals {
            nominal_rate: Some(48_000.0),
            ..shared_signals()
        });
        watch.record(Watched::NominalRate);
        engine.poll_finished();
        engine.recover();

        sonda.set_signals(LiveSignals {
            alive: Some(false),
            ..shared_signals()
        });
        watch.record(Watched::Alive);
        engine.poll_finished();

        assert!(engine.status().device_suspect());
        assert!(engine.recover().is_some());
        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Paused);
        assert_eq!(engine.lock().start_frame, ORIGIN + DELIVERED);
    }

    #[test]
    fn perder_o_device_no_fim_da_faixa_mantem_o_fim() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Finished);
        sonda.set_signals(LiveSignals {
            alive: Some(false),
            ..shared_signals()
        });

        assert!(engine.recover().is_some());

        // O Play depois do fim recomeça a faixa, com ou sem device.
        assert_eq!(engine.state(), PlayerState::Finished);
        assert!(!engine.holds_device_for_test());
    }

    #[test]
    fn carregar_outra_faixa_com_o_rate_trocado_carrega_sem_device() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Finished);
        sonda.set_signals(LiveSignals {
            nominal_rate: Some(48_000.0),
            ..shared_signals()
        });

        let resultado = engine.load_classified(&audio_hal::fixtures::path("t96_24.flac"));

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
            Some(audio_hal::fixtures::path("t96_24.flac"))
        );
    }

    const OTHER_OUTPUT: u32 = 77;

    /// Plugar o fone: a saída padrão muda para outro device, e o listener avisa.
    fn switch_to_other_output(probe: &FakeProbe) {
        probe.set_default_output(Some(test_output(OTHER_OUTPUT, "Fones de Ouvido Externos")));
        probe.notify_default_output();
    }

    #[test]
    fn a_saida_padrao_que_muda_no_compartilhado_e_suspeita() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Playing);
        switch_to_other_output(&sonda);

        engine.poll_finished();

        assert!(engine.status().device_suspect());
        assert_eq!(
            sonda.default_output_reads(),
            0,
            "o poll não lê a saída padrão; quem lê é o recover"
        );
    }

    #[test]
    fn no_exclusivo_a_saida_padrao_que_muda_e_ignorada() {
        let (engine, sonda, _watch) = engine_holding(PlayerState::Playing);
        switch_to_other_output(&sonda);

        engine.poll_finished();
        assert!(!engine.status().device_suspect());
        assert_eq!(engine.recover(), None);

        assert!(engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Playing);
        assert_eq!(sonda.default_output_reads(), 0);
    }

    /// Sem hardware, a saída nova recusa a faixa na negociação: é o que prova que o player
    /// soltou o device atual e tentou o novo, a partir da posição.
    #[test]
    fn tocando_a_saida_padrao_nova_que_recusa_a_faixa_pausa_na_posicao() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Playing);
        switch_to_other_output(&sonda);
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
        assert_eq!(engine.lock().start_frame, ORIGIN + DELIVERED);
        assert!((published_position(&engine) - (ORIGIN + DELIVERED) as f64).abs() < 0.5);
        assert_eq!(
            engine.current_device_id_for_test(),
            None,
            "o próximo Play consulta a saída padrão de novo"
        );
        assert_eq!(engine.status().problem_seq(), 1);
    }

    #[test]
    fn pausado_a_saida_padrao_nova_solta_o_device_na_posicao() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Paused);
        switch_to_other_output(&sonda);
        engine.poll_finished();

        assert_eq!(engine.recover(), None, "seguir a saída não é problema");

        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Paused);
        assert_eq!(engine.lock().start_frame, ORIGIN + DELIVERED);
        assert_eq!(engine.current_device_id_for_test(), None);
        assert_eq!(engine.status().problem_seq(), 0);
    }

    #[test]
    fn no_fim_da_faixa_a_saida_padrao_nova_solta_o_device_e_fica_no_fim() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Finished);
        switch_to_other_output(&sonda);
        engine.poll_finished();

        assert_eq!(engine.recover(), None);

        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Finished);
    }

    #[test]
    fn o_device_que_sumiu_vence_a_saida_padrao_que_mudou() {
        let (engine, sonda, watch) = shared_engine(PlayerState::Playing);
        switch_to_other_output(&sonda);
        sonda.set_signals(LiveSignals {
            alive: Some(false),
            ..shared_signals()
        });
        watch.record(Watched::Alive);
        engine.poll_finished();

        let aviso = engine.recover().expect("a perda deveria ser confirmada");

        assert!(aviso.contains("desconectado"), "{aviso}");
        assert_eq!(engine.state(), PlayerState::Paused);
        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.lock().start_frame, ORIGIN + DELIVERED);
        assert_eq!(sonda.default_output_reads(), 0, "nem chegou a ler a saída");
    }

    /// Ao desplugar o fone, o aviso da saída padrão pode chegar antes do da perda.
    #[test]
    fn o_device_que_some_enquanto_a_saida_padrao_assenta_ainda_vence() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Playing);
        switch_to_other_output(&sonda);
        sonda.signals_on_output_read(LiveSignals {
            alive: Some(false),
            ..shared_signals()
        });
        engine.poll_finished();

        let aviso = engine.recover().expect("a perda deveria vencer");

        assert!(
            aviso.contains("desconectado") && !aviso.contains("Fones"),
            "{aviso}"
        );
        assert_eq!(engine.state(), PlayerState::Paused);
        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.lock().start_frame, ORIGIN + DELIVERED);
        assert_eq!(sonda.default_output_reads(), 1);
    }

    #[test]
    fn a_saida_padrao_que_assenta_no_mesmo_device_nao_muda_nada() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Playing);
        sonda.notify_default_output();
        engine.poll_finished();

        assert_eq!(engine.recover(), None);

        assert!(engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Playing);
        assert_eq!(sonda.default_output_reads(), 1);
    }

    #[test]
    fn sem_aviso_da_saida_padrao_o_recover_nao_a_le() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Playing);
        engine.status().set_device_suspect(true);

        assert_eq!(engine.recover(), None);

        assert!(engine.holds_device_for_test());
        assert_eq!(sonda.default_output_reads(), 0);
    }

    /// Pausado pelo rate trocado, o player ainda segura o device: a saída nova o solta.
    #[test]
    fn pausado_pelo_rate_trocado_a_saida_padrao_nova_ainda_solta_o_device() {
        let (engine, sonda, watch) = shared_engine(PlayerState::Playing);
        sonda.set_signals(LiveSignals {
            nominal_rate: Some(48_000.0),
            ..shared_signals()
        });
        watch.record(Watched::NominalRate);
        engine.poll_finished();
        engine.recover().expect("o rate trocado pausa");

        switch_to_other_output(&sonda);
        engine.poll_finished();
        assert!(engine.status().device_suspect());
        assert_eq!(engine.recover(), None);

        assert!(!engine.holds_device_for_test());
        assert_eq!(engine.state(), PlayerState::Paused);
        assert_eq!(engine.lock().start_frame, ORIGIN + DELIVERED);
    }

    fn loud_device() -> audio_hal::device::OutputDevice {
        audio_hal::device::OutputDevice {
            id: audio_hal::ffi::kAudioObjectUnknown,
            stream_id: audio_hal::ffi::kAudioObjectUnknown,
            name: "caixas".to_string(),
            uid: "caixas".to_string(),
            caps: audio_domain::format::DeviceCaps::default(),
            physical_formats: Vec::new(),
            nominal_rate: 44_100.0,
            volume: 0.9,
            volume_adjustable: true,
            current_family: None,
        }
    }

    /// Um device que nunca passou por aquisição recusa qualquer escrita de volume: é assim que
    /// o teste vê se o compartilhado tentou escrever.
    #[test]
    fn sem_pedido_o_compartilhado_nao_escreve_volume_nem_aplica_o_teto() {
        let device = loud_device();
        let mut held = audio_hal::device::HoggedDevice::new();

        let inicio = super::begin_apply_shared_volume(&mut held, &device, None)
            .expect("sem pedido, nada é escrito");

        let super::VolumeStart::Decided(outcome) = inicio else {
            panic!("sem pedido não há escrita à espera de conferência");
        };
        assert_eq!(outcome.scalar, 0.9, "fica o volume do sistema");
        assert!(!outcome.lowered_by_ceiling);
        let pedido = audio_domain::volume::parse_volume("20");
        assert!(
            super::begin_apply_shared_volume(&mut held, &device, Some(&pedido)).is_err(),
            "com pedido, o compartilhado escreve"
        );
    }

    /// O rate do device agora, lido direto do HAL.
    fn device_rate(device: u32) -> f64 {
        audio_hal::ffi::get_property::<f64>(
            device,
            &audio_hal::ffi::property_address(
                audio_hal::ffi::kAudioDevicePropertyNominalSampleRate,
                audio_hal::ffi::kAudioObjectPropertyScopeGlobal,
            ),
        )
        .expect("ler o rate do device")
    }

    fn same_rate(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.5
    }

    /// Uma faixa cujo rate é diferente do atual, para a troca de rate acontecer de verdade.
    fn track_at_other_rate(current_rate: f64) -> (String, f64) {
        if same_rate(current_rate, 44_100.0) {
            (audio_hal::fixtures::path("t96_24.flac"), 96_000.0)
        } else {
            (audio_hal::fixtures::path("t44_16.flac"), 44_100.0)
        }
    }

    fn playing_shared() -> (Engine, u32, f64, f64) {
        let device = audio_hal::device::query_default_output_device().expect("device");
        let (track, track_rate) = track_at_other_rate(device.nominal_rate);
        let engine = Engine::new();
        engine
            .set_output_mode(audio_domain::output_mode::OutputMode::Shared)
            .expect("sem device, só registra");
        engine.load(&track).expect("deveria carregar");
        engine.play().expect("deveria tocar no compartilhado");
        (engine, device.id, device.nominal_rate, track_rate)
    }

    #[test]
    #[ignore = "precisa de um device de saída real; troca o rate dele por alguns segundos"]
    fn no_compartilhado_o_hog_fica_sem_dono_e_o_rate_e_o_da_faixa() {
        audio_hal::device::testing::wait_for_settled_output();
        let (engine, device, rate_original, rate_da_faixa) = playing_shared();
        std::thread::sleep(std::time::Duration::from_millis(300));

        assert_eq!(
            audio_hal::device::hog_owner(device),
            Some(-1),
            "ninguém tem o hog"
        );
        let tocando = device_rate(device);
        assert!(same_rate(tocando, rate_da_faixa), "rate {tocando} tocando");
        assert!(engine.status().elapsed_seconds() > 0.0, "o IOProc anda");

        engine
            .shutdown()
            .expect("a soltura final deveria funcionar");
        let depois = device_rate(device);
        assert!(
            same_rate(depois, rate_original),
            "a soltura final deveria devolver {rate_original} Hz, está em {depois} Hz"
        );
    }

    #[test]
    #[ignore = "precisa de um device de saída real; troca o rate dele por alguns segundos"]
    fn a_soltura_final_nao_devolve_o_rate_que_outro_app_trocou() {
        audio_hal::device::testing::wait_for_settled_output();
        let (engine, device, rate_original, rate_da_faixa) = playing_shared();
        let rate_de_outro = [48_000.0, 88_200.0]
            .into_iter()
            .find(|&rate| !same_rate(rate, rate_original) && !same_rate(rate, rate_da_faixa))
            .expect("um terceiro rate");
        let endereco = audio_hal::ffi::property_address(
            audio_hal::ffi::kAudioDevicePropertyNominalSampleRate,
            audio_hal::ffi::kAudioObjectPropertyScopeGlobal,
        );
        audio_hal::ffi::set_property(device, &endereco, &rate_de_outro);
        std::thread::sleep(std::time::Duration::from_millis(500));

        engine
            .shutdown()
            .expect("a soltura final não deveria falhar");
        let depois = device_rate(device);

        audio_hal::ffi::set_property(device, &endereco, &rate_original);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(
            same_rate(depois, rate_de_outro),
            "o rate de quem trocou ({rate_de_outro} Hz) deveria ficar, está em {depois} Hz"
        );
    }

    #[test]
    fn sem_device_o_volume_pedido_fica_para_o_proximo_play() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Playing);
        sonda.set_signals(LiveSignals {
            alive: Some(false),
            ..shared_signals()
        });
        engine.recover();

        engine
            .set_volume(0.3)
            .expect("sem device, o pedido só fica guardado");

        assert_eq!(engine.requested_volume_for_test(), Some(f64::from(0.3f32)));
    }
}
