//! Os devices que este Mac não tem. O ring guarda sempre intercalado e no formato do callback; cada
//! device daqui erra um byte se alguém supuser outro.

use crate::device::{CallbackFormat, Device, Sample};
use crate::mac::{Rig, assert_whole};
use crate::track::{Spec, Track};

/// Toca a faixa inteira e confere o que o callback entregou, guardado como `delivered`.
fn arrives_as(device: Device, spec: Spec, delivered: Sample) {
    let track = Track::noise(spec);
    let rig = Rig::with(device);

    rig.play(&track);
    rig.listen_to_end();

    assert_whole(&rig.mac.heard(), &track.in_stereo(delivered));
    assert_eq!(rig.engine.status().underruns(), 0);
}

#[test]
fn device_com_um_buffer_por_canal_recebe_cada_canal_no_seu() {
    for channels in [1, 2] {
        let device = Device::headphones().with_callback_format(CallbackFormat::Float32PerChannel);
        let spec = Spec {
            channels,
            ..Spec::stereo24(96_000, 10)
        };
        arrives_as(device, spec, Sample::Float32);
    }
}

#[test]
fn dac_inteiro_com_callback_em_float32_recebe_float32() {
    for bits in [16, 24] {
        let spec = Spec {
            bits,
            ..Spec::stereo24(96_000, 5)
        };
        arrives_as(Device::dac(), spec, Sample::Float32);
    }
}

/// O DAC não misturável: o callback recebe o próprio formato físico, com o container que ele tiver.
#[test]
fn dac_com_callback_igual_ao_fisico_recebe_os_inteiros_do_arquivo() {
    for (sample, bits) in [
        (Sample::Int16, 16),
        (Sample::Int24, 16),
        (Sample::Int24, 24),
        (Sample::Int24In32, 24),
        (Sample::Int32, 24),
    ] {
        let device = Device::new("DAC simulado", &[44_100.0, 96_000.0], &[sample])
            .with_callback_format(CallbackFormat::SameAsPhysical);
        let spec = Spec {
            bits,
            ..Spec::stereo24(96_000, 5)
        };
        eprintln!("{sample:?} com faixa de {bits} bits");
        arrives_as(device, spec, sample);
    }
}
