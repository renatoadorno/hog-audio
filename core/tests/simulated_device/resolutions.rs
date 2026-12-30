//! O que o arquivo guarda decide onde ele toca: as recusas e os casos em que só uma saída serve.

use crate::device::Device;
use crate::hal;
use crate::mac::Rig;
use crate::track::{Container, Spec, Track};

#[test]
fn mu_law_e_a_law_sao_recusados_como_os_outros_codecs_com_perda() {
    let track = Track::noise(Spec::stereo24(44_100, 2));
    for (container, codec) in [(Container::MuLawWav, "ulaw"), (Container::ALawCaf, "alaw")] {
        let rig = Rig::with(Device::headphones());

        let error = rig
            .engine
            .load(track.stored_as(container).path())
            .expect_err("o codec tem perda");

        assert!(
            error.starts_with(codec) && error.contains("fora dos codecs com perda suportados"),
            "{container:?}: {error}"
        );
        assert_eq!(hal::writes(), []);
    }
}
