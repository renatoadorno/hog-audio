//! A ordem das escritas no device, na partida e na volta. Os `tools/verify*` comparam bytes e não
//! percebem uma ordem trocada.

use audio_domain::output_mode::OutputMode;

use crate::device::{CallbackFormat, Device, Fault, Sample};
use crate::hal::{self, Write};
use crate::mac::{Rig, assert_whole, playback_leftovers};
use crate::track::{Spec, Track};

/// Acima do teto de 50%, para a partida ter de baixar.
const LOUD: f32 = 0.9;

#[test]
fn a_partida_toma_o_hog_e_depois_ajusta_rate_formato_e_volume() {
    let track = Track::noise(Spec::stereo24(96_000, 2));
    let rig = Rig::with(Device::dac().with_volume(Some(LOUD)));

    rig.play(&track);

    assert_eq!(
        hal::writes(),
        [
            Write::TakeHog,
            Write::Rate(96_000.0),
            Write::PhysicalFormat(Some(Sample::Int24)),
            Write::CallbackFormat(Some(Sample::Int24)),
            Write::Volume(0.5),
            Write::RegisterCallback,
            Write::Start,
        ]
    );
    let settings = hal::settings();
    assert!(settings.hogged);
    assert_eq!(settings.physical.sample, Sample::Int24);
    assert_eq!(settings.volume, Some(0.5));
    assert!(rig.engine.status().hog_held());
}

#[test]
fn soltar_o_device_devolve_rate_formato_e_volume_antes_do_hog() {
    // Maior que o ring: a produtora ainda está trabalhando na hora da soltura.
    let track = Track::noise(Spec::stereo24(96_000, 40));
    let rig = Rig::with(
        Device::dac()
            .with_volume(Some(LOUD))
            .with_callback_format(CallbackFormat::SameAsPhysical),
    );
    let before = hal::settings();
    rig.play(&track);
    let started = hal::writes().len();
    assert_ne!(playback_leftovers(&rig.engine), 0);

    rig.engine.shutdown().expect("deveria soltar o device");

    assert_eq!(
        hal::writes()[started..],
        [
            Write::Stop,
            Write::DestroyCallback,
            Write::Rate(44_100.0),
            Write::PhysicalFormat(Some(Sample::Int16)),
            Write::CallbackFormat(Some(Sample::Int16)),
            Write::Volume(LOUD),
            Write::ReleaseHog,
        ]
    );
    assert_eq!(hal::settings(), before);
    assert!(!rig.engine.status().hog_held());
    assert_eq!(playback_leftovers(&rig.engine), 0);
}

/// No compartilhado o device é de todos: só o rate muda, e só ele volta.
#[test]
fn no_compartilhado_so_o_rate_e_escrito_e_devolvido() {
    let track = Track::noise(Spec::stereo24(96_000, 2));
    let rig = Rig::with(Device::headphones().with_volume(Some(LOUD)));
    let before = hal::settings();
    rig.engine
        .set_output_mode(OutputMode::Shared)
        .expect("parado, a troca só escolhe");

    rig.play(&track);
    assert!(!rig.engine.status().hog_held());
    rig.listen_to_end();
    rig.engine.shutdown().expect("deveria soltar o device");

    assert_eq!(
        hal::writes(),
        [
            Write::Rate(96_000.0),
            Write::RegisterCallback,
            Write::Start,
            Write::Stop,
            Write::DestroyCallback,
            Write::Rate(44_100.0),
        ]
    );
    assert_eq!(hal::settings(), before);
}

/// Fechar o app sem `shutdown` cai no `Drop` do engine, que tem de devolver o mesmo.
#[test]
fn engine_que_cai_tocando_tambem_devolve_o_device() {
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let track = Track::noise(Spec::stereo24(96_000, 2));
        let rig = Rig::with(Device::headphones());
        let before = hal::settings();
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.play(&track);

        let Rig { engine, mac: _mac } = rig;
        drop(engine);

        assert_eq!(hal::settings(), before, "{mode:?}");
        assert_eq!(hal::registered_callbacks(), 0, "{mode:?}");
    }
}

/// Na carga o device já estava no rate da faixa. Quem se fia nisso não troca o rate, e o Play é recusado até a faixa
/// ser carregada de novo.
#[test]
fn o_rate_trocado_entre_a_carga_e_o_play_nao_impede_a_partida() {
    for mode in [OutputMode::Exclusive, OutputMode::Shared] {
        let track = Track::noise(Spec::stereo24(44_100, 2));
        let rig = Rig::with(Device::headphones());
        rig.engine
            .set_output_mode(mode)
            .expect("parado, a troca só escolhe");
        rig.engine.load(track.path()).expect("deveria carregar");
        hal::change_rate_by_other_app(48_000.0);

        rig.engine.play().expect("deveria tocar");
        rig.listen_to_end();
        rig.engine.shutdown().expect("deveria soltar o device");

        assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Float32));
        assert_eq!(hal::settings().rate, 48_000.0, "{mode:?}: o rate de antes");
    }
}

/// O HAL responde `noErr` antes de o hardware mudar. Quem não espera configura o formato sobre o rate
/// velho, ou lê o formato velho e entrega ruído.
#[test]
fn a_partida_espera_o_device_assumir_o_rate_e_o_formato() {
    let track = Track::noise(Spec::stereo24(96_000, 2));
    let device = Device::dac()
        .with_callback_format(CallbackFormat::SameAsPhysical)
        .with_faults(&[Fault::SettlesLate]);
    let rig = Rig::with(device);
    let before = hal::settings();

    rig.play(&track);
    rig.listen_to_end();
    rig.engine.shutdown().expect("deveria soltar o device");

    assert_whole(&rig.mac.heard(), &track.in_stereo(Sample::Int24));
    assert_eq!(hal::settings(), before);
}

/// Conferido antes da hora, o volume seria o do cache do HAL, e a faixa sairia nos 90% de antes do player.
#[test]
fn a_conferencia_do_volume_espera_o_cache_do_hal() {
    let device = Device::headphones()
        .with_volume(Some(LOUD))
        .with_faults(&[Fault::FirstVolumeOnlyCached]);
    let rig = Rig::with(device);

    rig.play(&Track::noise(Spec::stereo24(44_100, 1)));

    assert_eq!(hal::settings().volume, Some(0.5));
}

/// O HAL descarta em silêncio a primeira mudança de volume depois de reconfigurar o formato. Nada
/// pode sair antes de o volume baixar de verdade.
#[test]
fn volume_que_o_device_descartou_e_reescrito_antes_do_start() {
    let track = Track::noise(Spec::stereo24(44_100, 2));
    let device = Device::headphones()
        .with_volume(Some(LOUD))
        .with_faults(&[Fault::FirstVolumeIgnored]);
    let rig = Rig::with(device);

    rig.play(&track);

    assert_eq!(hal::settings().volume, Some(0.5));
    assert_eq!(
        hal::writes(),
        [
            Write::TakeHog,
            Write::PhysicalFormat(Some(Sample::Float32)),
            Write::CallbackFormat(Some(Sample::Float32)),
            Write::Volume(0.5),
            Write::Volume(0.5),
            Write::RegisterCallback,
            Write::Start,
        ]
    );
}
