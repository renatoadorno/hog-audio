//! Os enums do domínio que o Swift enxerga. O domínio não conhece o uniffi, então cada um é descrito de novo aqui:
//! o compilador reprova a variante que faltar ou sobrar, e a documentação daqui é a que chega ao Swift.

use audio_domain::bit_perfect::{Alteration, Doubt, Verdict};
use audio_domain::output_mode::OutputMode;
use audio_domain::transitions::PlayerState;

/// O exclusivo é o padrão e não muda. O compartilhado toca sem tomar o hog, e o macOS mistura
/// o som dele com o dos outros apps; por isso nunca se declara bit-perfect.
#[uniffi::remote(Enum)]
pub enum OutputMode {
    Exclusive,
    Shared,
}

#[uniffi::remote(Enum)]
pub enum PlayerState {
    Idle,
    Loaded,
    Playing,
    Paused,
    Finished,
    Failed,
}

/// O que o player pode dizer do som. Só `judge` decide qual é.
#[uniffi::remote(Enum)]
pub enum Verdict {
    BitPerfect,
    Altered {
        cause: Alteration,
    },
    /// Nada prova que altere, e nada prova que não.
    Unknown {
        doubt: Doubt,
    },
}

/// Por que não é bit-perfect.
#[uniffi::remote(Enum)]
pub enum Alteration {
    LossyTrack,
    Tuned,
    SharedMode,
    Speakers,
    Bluetooth,
    AirPlay,
    EndedEarly,
    Underrun,
    HeadphonesMuted,
    HeadphonesVolume,
}

/// Por que não dá para afirmar.
#[uniffi::remote(Enum)]
pub enum Doubt {
    DeviceUnconfirmed,
    UnrecognizedOutput,
    MoreThanTwoChannels,
    UnreadableVolume,
    ExternalMuted,
    ExternalVolume,
    GainAtFullVolume,
    Balance,
}
