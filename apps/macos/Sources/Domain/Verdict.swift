/// O que o player pode dizer do som que sai agora (ADR 0008). Quem decide é o core.
public enum Verdict: Equatable, Sendable {
    case bitPerfect
    case altered(cause: Alteration)
    /// Nada prova que altere, e nada prova que não.
    case unknown(doubt: Doubt)
}

/// Por que não é bit-perfect.
public enum Alteration: Equatable, Sendable {
    case lossyTrack
    case tuned
    case sharedMode
    case speakers
    case bluetooth
    case airPlay
    case endedEarly
    case underrun
    case headphonesMuted
    case headphonesVolume
}

/// Por que não dá para afirmar.
public enum Doubt: Equatable, Sendable {
    case deviceUnconfirmed
    case unrecognizedOutput
    case moreThanTwoChannels
    case unreadableVolume
    case externalMuted
    case externalVolume
    case gainAtFullVolume
    case balance
}
