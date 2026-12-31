public enum PlayerState: Equatable, Sendable {
    case idle
    case loaded
    case playing
    case paused
    case finished
    case failed
}

/// Como o player usa o device (ADR 0005).
public enum OutputMode: Equatable, Sendable {
    case exclusive
    case shared
}

/// O estado do player num instante.
public struct Snapshot: Equatable, Sendable {
    public var state: PlayerState
    public var elapsedSeconds: Double
    public var totalSeconds: Double
    public var underruns: UInt64
    /// `nil` antes de haver device e no device sem controle de volume.
    public var volumeScalar: Float?
    public var muted: Bool
    public var currentIndex: UInt32?
    public var queueLen: UInt32
    public var queueVersion: UInt64
    /// O device parece perdido: `recover` confirma.
    public var deviceSuspect: Bool
    /// Avança a cada aviso publicado, até no repetido. O texto vem de `lastProblem`.
    public var problemSeq: UInt64
    /// O modo escolhido, e não o modo em que o device está.
    public var outputMode: OutputMode
    /// O device está seguro em modo exclusivo agora.
    public var hogHeld: Bool
    /// `nil` quando o player não usa device nenhum.
    public var verdict: Verdict?

    public init(
        state: PlayerState,
        elapsedSeconds: Double,
        totalSeconds: Double,
        underruns: UInt64,
        volumeScalar: Float?,
        muted: Bool,
        currentIndex: UInt32?,
        queueLen: UInt32,
        queueVersion: UInt64,
        deviceSuspect: Bool,
        problemSeq: UInt64,
        outputMode: OutputMode,
        hogHeld: Bool,
        verdict: Verdict? = nil
    ) {
        self.state = state
        self.elapsedSeconds = elapsedSeconds
        self.totalSeconds = totalSeconds
        self.underruns = underruns
        self.volumeScalar = volumeScalar
        self.muted = muted
        self.currentIndex = currentIndex
        self.queueLen = queueLen
        self.queueVersion = queueVersion
        self.deviceSuspect = deviceSuspect
        self.problemSeq = problemSeq
        self.outputMode = outputMode
        self.hogHeld = hogHeld
        self.verdict = verdict
    }
}
