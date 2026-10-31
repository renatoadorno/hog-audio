//! Como o player usa o device (ADR 0003 do core).

/// O exclusivo é o padrão e não muda. O compartilhado toca sem tomar o hog, e o macOS mistura
/// o som dele com o dos outros apps; por isso nunca se declara bit-perfect.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Enum)]
pub enum OutputMode {
    #[default]
    Exclusive,
    Shared,
}

impl OutputMode {
    /// Como as mensagens chamam o modo.
    pub fn label(self) -> &'static str {
        match self {
            OutputMode::Exclusive => "exclusivo",
            OutputMode::Shared => "compartilhado",
        }
    }
}
