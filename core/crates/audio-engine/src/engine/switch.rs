//! A troca de modo na hora (ADR 0005). Tocando, a reprodução continua da mesma posição
//! no modo novo; pausado ou no fim, o device é solto na hora, e o próximo Play adquire no modo
//! novo. A troca nunca muda o volume que se ouve.

use super::{Engine, EngineInner, RequestedVolume};
use audio_domain::output_mode::OutputMode;
use audio_domain::transitions::PlayerState;
use audio_hal::device::HoggedDevice;

impl Engine {
    /// Escolhe o modo e troca na hora. `Err` quando o modo novo recusou a faixa que tocava: o
    /// player fica pausado sem device, na posição.
    pub fn set_output_mode(&self, mode: OutputMode) -> Result<(), String> {
        let mut inner = self.lock();
        if inner.mode == mode {
            return Ok(());
        }
        inner.mode = mode;
        self.status.set_output_mode(mode);
        if inner.hogged.is_none() {
            // A negociação feita para o outro modo é esquecida: a próxima partida negocia de
            // novo com a saída padrão.
            inner.device = None;
            inner.decision = None;
            return Ok(());
        }
        if inner.state == PlayerState::Playing {
            return self.switch_while_playing(&mut inner, mode);
        }
        // Pausado ou no fim: indo para o compartilhado, o hog sai na hora, para os outros apps
        // voltarem ao device; indo para o exclusivo, nada é tomado até o próximo Play.
        let warning = self.release_for_switch(&mut inner).1;
        inner.device = None;
        inner.decision = None;
        self.enter_released_state(&mut inner);
        if let Some(warning) = warning {
            self.status.publish_problem(warning);
        }
        Ok(())
    }

    /// A soltura completa no modo atual e a aquisição no novo, da mesma posição. Indo para o
    /// compartilhado, a saída padrão depois de o macOS devolvê-la ao device solto; indo para o
    /// exclusivo, o device que o compartilhado usava.
    fn switch_while_playing(
        &self,
        inner: &mut EngineInner,
        mode: OutputMode,
    ) -> Result<(), String> {
        let released = inner.hogged.as_ref().map(HoggedDevice::device_id);
        let (from, warning) = self.release_for_switch(inner);
        let target = match mode {
            OutputMode::Shared => self.probe.default_output(released),
            OutputMode::Exclusive => inner
                .device
                .clone()
                .or_else(|| self.probe.default_output(None)),
        };
        let started = target
            .ok_or_else(|| "não encontrei a saída padrão".to_string())
            .and_then(|device| self.start_on(inner, device, from));
        // Depois da partida: ela limpa o problema publicado antes dela.
        if let Some(warning) = warning {
            self.status.publish_problem(warning);
        }
        let Err(reason) = started else {
            return Ok(());
        };
        inner.device = None;
        inner.decision = None;
        self.enter_released_state(inner);
        Err(format!(
            "não consegui trocar para o modo {}: {reason}; a reprodução pausou",
            mode.label()
        ))
    }

    /// Solta o device sem mudar o volume que se ouve e guarda a posição. O volume atual segue
    /// como pedido explícito para o modo novo, no device em que se ouvia. Devolve a posição e o
    /// aviso de uma restauração que falhou.
    fn release_for_switch(&self, inner: &mut EngineInner) -> (u64, Option<String>) {
        self.carry_volume(inner);
        if let Some(held) = inner.hogged.as_mut() {
            held.keep_current_volume();
        }
        let (position, restored) = self.release_at_position(inner);
        let warning = restored
            .err()
            .map(|error| format!("a troca de modo soltou o device, mas {error}"));
        (position, warning)
    }

    fn carry_volume(&self, inner: &mut EngineInner) {
        let live = inner
            .hogged
            .as_ref()
            .filter(|hogged| self.may_adopt_volume(inner, hogged.device_id()))
            .and_then(HoggedDevice::read_volume)
            .map(|(scalar, _)| scalar);
        // Sem o do device, vale o da tela: o pedido que já está guardado, com a origem dele, ou o volume em que a
        // faixa partiu.
        if live.is_none() && inner.volume.is_some() {
            return;
        }
        let Some(scalar) = live.or_else(|| self.status.volume()) else {
            return;
        };
        let uid = inner.device_uid();
        inner.volume = Some(RequestedVolume::read_from_device(scalar, uid));
        self.status.set_volume(scalar);
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::cast_precision_loss,
        reason = "as posições destes testes são pequenas"
    )]

    use super::super::testing::*;
    use super::super::{Engine, PlayerState};
    use audio_domain::output_mode::OutputMode;

    const OTHER_OUTPUT: u32 = 77;

    fn assert_paused_without_device_at_position(engine: &Engine, state: PlayerState) {
        assert_eq!(engine.state(), state);
        assert_eq!(engine.status().state(), state);
        assert!(!engine.holds_device_for_test(), "o device foi solto");
        assert!(!engine.status().hog_held());
        assert_eq!(engine.current_device_id_for_test(), None);
        assert_eq!(engine.lock().start_frame, ORIGIN + DELIVERED);
    }

    #[test]
    fn pausado_no_exclusivo_ir_para_o_compartilhado_solta_o_hog_na_hora() {
        let (engine, _sonda, _watch) = exclusive_engine(PlayerState::Paused);
        engine.status().set_volume(0.4);
        assert!(engine.status().hog_held());

        engine
            .set_output_mode(OutputMode::Shared)
            .expect("pausado, a troca não adquire nada");

        assert_paused_without_device_at_position(&engine, PlayerState::Paused);
        assert!((published_position(&engine) - (ORIGIN + DELIVERED) as f64).abs() < 0.5);
        assert_eq!(engine.output_mode(), OutputMode::Shared);
        assert_eq!(engine.status().output_mode(), OutputMode::Shared);
        assert_eq!(
            engine.requested_volume_for_test(),
            Some(f64::from(0.4f32)),
            "o volume que se ouvia segue como pedido para o modo novo"
        );
    }

    #[test]
    fn no_fim_da_faixa_ir_para_o_compartilhado_solta_o_hog_e_fica_no_fim() {
        let (engine, _sonda, _watch) = exclusive_engine(PlayerState::Finished);

        engine
            .set_output_mode(OutputMode::Shared)
            .expect("no fim, a troca não adquire nada");

        assert_eq!(engine.state(), PlayerState::Finished);
        assert!(!engine.holds_device_for_test());
        assert!(!engine.status().hog_held());
    }

    #[test]
    fn pausado_no_compartilhado_ir_para_o_exclusivo_solta_o_device_e_espera_o_play() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Paused);

        engine
            .set_output_mode(OutputMode::Exclusive)
            .expect("pausado, a troca não adquire nada");

        assert_paused_without_device_at_position(&engine, PlayerState::Paused);
        assert_eq!(engine.output_mode(), OutputMode::Exclusive);
        assert_eq!(engine.status().output_mode(), OutputMode::Exclusive);
        assert_eq!(
            sonda.default_output_reads(),
            0,
            "nada é consultado até o Play"
        );
    }

    /// Sem hardware, a saída recusa a faixa na negociação: é o que prova que o player soltou o
    /// hog, esperou a saída padrão voltar ao device solto e tentou nela, da posição.
    #[test]
    fn tocando_no_exclusivo_ir_para_o_compartilhado_negocia_na_saida_que_voltou() {
        let (engine, sonda, _watch) = exclusive_engine(PlayerState::Playing);
        engine.status().set_volume(0.4);
        sonda.set_default_output(Some(test_output(OTHER_OUTPUT, "Fones de Ouvido Externos")));

        let erro = engine
            .set_output_mode(OutputMode::Shared)
            .expect_err("a saída de teste recusa a faixa");

        assert!(
            erro.contains("compartilhado") && erro.contains("pausou"),
            "{erro}"
        );
        assert!(
            erro.contains("formato atual"),
            "a razão é a da negociação: {erro}"
        );
        assert_eq!(
            sonda.awaited_return(),
            Some(TEST_DEVICE),
            "a leitura espera a saída voltar ao device solto"
        );
        assert_paused_without_device_at_position(&engine, PlayerState::Paused);
        assert_eq!(engine.requested_volume_for_test(), Some(f64::from(0.4f32)));
        assert_eq!(engine.output_mode(), OutputMode::Shared);
    }

    #[test]
    fn tocando_no_compartilhado_ir_para_o_exclusivo_negocia_no_mesmo_device() {
        let (engine, sonda, _watch) = shared_engine(PlayerState::Playing);

        let erro = engine
            .set_output_mode(OutputMode::Exclusive)
            .expect_err("o device de teste recusa a faixa");

        assert!(
            erro.contains("exclusivo") && erro.contains("pausou"),
            "{erro}"
        );
        assert!(
            erro.contains("o device não publica nenhum formato físico em PCM"),
            "a negociação do exclusivo: {erro}"
        );
        assert_eq!(
            sonda.default_output_reads(),
            0,
            "o exclusivo fica no device que o compartilhado usava"
        );
        assert_paused_without_device_at_position(&engine, PlayerState::Paused);
        assert_eq!(engine.output_mode(), OutputMode::Exclusive);
    }

    #[test]
    fn carregado_o_modo_novo_vale_no_proximo_play() {
        let engine = Engine::new();
        engine.load_without_device_for_test(&audio_hal::fixtures::path("t44_16.flac"));

        engine
            .set_output_mode(OutputMode::Shared)
            .expect("sem device, só registra");

        assert_eq!(engine.state(), PlayerState::Loaded);
        assert_eq!(engine.output_mode(), OutputMode::Shared);
        assert_eq!(engine.status().output_mode(), OutputMode::Shared);
    }

    fn device_volume(device: u32) -> f32 {
        audio_hal::ffi::get_property::<f32>(
            device,
            &audio_hal::ffi::property_address(
                audio_hal::ffi::kAudioDevicePropertyVolumeScalar,
                audio_hal::ffi::kAudioObjectPropertyScopeOutput,
            ),
        )
        .expect("ler o volume do device")
    }

    /// Troca e confere o que não pode mudar: o device, a posição e o volume que se ouve.
    fn switch_and_check(engine: &Engine, mode: OutputMode, device: u32, volume: f32) {
        let before = engine.status().elapsed_seconds();
        engine
            .set_output_mode(mode)
            .unwrap_or_else(|error| panic!("a troca para o {} falhou: {error}", mode.label()));
        let after = engine.status().elapsed_seconds();

        assert_eq!(engine.state(), PlayerState::Playing);
        assert_eq!(
            engine.current_device_id_for_test(),
            Some(device),
            "o mesmo device"
        );
        assert!(
            after >= before - 0.05 && after < before + 0.5,
            "a posição deveria continuar: {before:.3} s antes, {after:.3} s depois"
        );
        let now = device_volume(device);
        assert!(
            (now - volume).abs() < 0.01,
            "o volume deveria ficar em {volume}, está em {now}"
        );
    }

    /// Mede o que a troca do exclusivo para o compartilhado espera: o tempo até o macOS devolver
    /// a saída padrão ao device depois de soltar o hog. Toma o device sem IOProc, sem som.
    #[test]
    #[ignore = "toma o device em exclusivo por um instante, sem som; mede a volta da saída padrão"]
    fn a_saida_padrao_volta_ao_device_depois_de_soltar_o_hog() {
        use audio_hal::device::{
            DEFAULT_OUTPUT_RETURN_LIMIT, query_default_output_device, wait_for_default_output,
        };
        use std::time::{Duration, Instant};
        audio_hal::device::testing::wait_for_settled_output();
        let watch = audio_hal::device_watch::default_output_watch().expect("deveria registrar");
        let device = query_default_output_device().expect("device");
        let engine = Engine::new();
        engine
            .load(&audio_hal::fixtures::path("t44_16.flac"))
            .expect("deveria carregar");
        engine.start_offline().expect("deveria tomar o device");
        let desviada = query_default_output_device().map(|device| device.id).ok();
        let inicio = Instant::now();

        engine.shutdown().expect("deveria soltar o device");
        let soltura = inicio.elapsed();
        let voltou = wait_for_default_output(device.id, Some(&watch), Duration::from_secs(3));
        let volta = inicio.elapsed();

        eprintln!(
            "saída padrão: {} sob o hog era {desviada:?}; soltura em {soltura:?}; de volta em \
             {volta:?}",
            device.id
        );
        assert!(voltou, "a saída padrão não voltou ao device em 3 s");
        assert!(
            volta.saturating_sub(soltura) < DEFAULT_OUTPUT_RETURN_LIMIT,
            "a troca para o compartilhado espera no máximo {DEFAULT_OUTPUT_RETURN_LIMIT:?}"
        );
    }

    #[test]
    #[ignore = "precisa de um device de saída real; toca e troca de modo duas vezes"]
    fn trocar_de_modo_tocando_mantem_o_device_a_posicao_e_o_volume() {
        audio_hal::device::testing::wait_for_settled_output();
        let device = audio_hal::device::query_default_output_device().expect("device");
        if device.volume < 0.0 {
            eprintln!("pulando: device sem controle de volume");
            return;
        }
        let me = std::process::id().cast_signed();
        let engine = Engine::new();
        engine
            .load(&audio_hal::fixtures::path("t44_longo.flac"))
            .expect("deveria carregar");
        engine.play().expect("deveria tocar no exclusivo");
        std::thread::sleep(std::time::Duration::from_millis(400));
        let volume = device_volume(device.id);
        assert_eq!(audio_hal::device::hog_owner(device.id), Some(me));

        switch_and_check(&engine, OutputMode::Shared, device.id, volume);
        assert_eq!(
            audio_hal::device::hog_owner(device.id),
            Some(-1),
            "o hog saiu"
        );
        assert!(!engine.status().hog_held());
        std::thread::sleep(std::time::Duration::from_millis(400));

        switch_and_check(&engine, OutputMode::Exclusive, device.id, volume);
        assert_eq!(
            audio_hal::device::hog_owner(device.id),
            Some(me),
            "o hog voltou"
        );
        assert!(engine.status().hog_held());
        std::thread::sleep(std::time::Duration::from_millis(400));

        let fechou = engine.shutdown();
        let endereco = audio_hal::ffi::property_address(
            audio_hal::ffi::kAudioDevicePropertyVolumeScalar,
            audio_hal::ffi::kAudioObjectPropertyScopeOutput,
        );
        audio_hal::ffi::set_property(device.id, &endereco, &device.volume);
        fechou.expect("a soltura final deveria funcionar");
    }

    #[test]
    fn o_mesmo_modo_nao_muda_nada() {
        let (engine, _sonda, _watch) = exclusive_engine(PlayerState::Playing);

        engine
            .set_output_mode(OutputMode::Exclusive)
            .expect("já está no exclusivo");

        assert!(engine.holds_device_for_test());
        assert!(engine.status().hog_held());
        assert_eq!(engine.state(), PlayerState::Playing);
    }
}
