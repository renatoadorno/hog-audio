public import Domain
import HogAudioBindings

// O único arquivo que fala com o core. Os tipos gerados pelo uniffi não passam daqui: cada um vira o do Domain
// de mesmo nome. Os `switch` não têm `default`, para um caso novo no core não compilar até ganhar tradução.

/// O player do core. Cada chamada é repassada como veio; só os tipos mudam.
public final class CorePlayer: Domain.AudioPlayer {
    private let core: any AudioPlayerProtocol

    public convenience init() { self.init(core: HogAudioBindings.AudioPlayer()) }

    /// Com um dublê no lugar do core, o teste vê cada repasse sem tomar o device.
    init(core: any AudioPlayerProtocol) { self.core = core }

    public func snapshot() -> Domain.Snapshot { .init(core.snapshot()) }

    public func queueItems() -> [Domain.QueueItem] { core.queueItems().map { .init($0) } }
    public func tryQueueItems() -> [Domain.QueueItem]? {
        core.tryQueueItems()?.map { .init($0) }
    }
    public func appendTracks(paths: [String]) -> UInt32 { core.appendTracks(paths: paths) }
    public func removeTrackId(id: UInt64) throws -> Domain.TrackFormat? {
        try translatingErrors { try core.removeTrackId(id: id) }.map { .init($0) }
    }
    public func clearQueue() throws { try translatingErrors { try core.clearQueue() } }

    public func selectTrack(index: UInt32) throws -> Domain.TrackFormat {
        .init(try translatingErrors { try core.selectTrack(index: index) })
    }
    public func selectTrackId(id: UInt64) throws -> Domain.TrackFormat {
        .init(try translatingErrors { try core.selectTrackId(id: id) })
    }
    public func navigate(steps: Int32) throws -> Domain.TrackFormat {
        .init(try translatingErrors { try core.navigate(steps: steps) })
    }
    public func advance() throws -> Domain.TrackFormat? {
        try translatingErrors { try core.advance() }.map { .init($0) }
    }

    public func play() throws { try translatingErrors { try core.play() } }
    public func pause() throws { try translatingErrors { try core.pause() } }
    public func loadedTrack() -> Domain.TrackFormat? { core.loadedTrack().map { .init($0) } }

    public func setOutputMode(mode: Domain.OutputMode) throws {
        try translatingErrors { try core.setOutputMode(mode: .init(mode)) }
    }
    public func setVolume(scalar: Float) throws {
        try translatingErrors { try core.setVolume(scalar: scalar) }
    }

    public func recover() throws -> Bool { try translatingErrors { try core.recover() } }
    public func lastProblem() -> String? { core.lastProblem() }
    public func lastTimings() -> Domain.TransitionTimings { .init(core.lastTimings()) }

    public func shutdown() throws { try translatingErrors { try core.shutdown() } }
}

/// O formato do arquivo, pelo mesmo `AudioSource` que o engine usa. Bloqueia enquanto lê.
func probeFormat(path: String) throws -> Domain.TrackProbe {
    .init(try translatingErrors { try probeTrack(path: path) })
}

private func translatingErrors<T>(_ call: () throws -> T) throws -> T {
    do {
        return try call()
    } catch let error as HogAudioBindings.PlayerError {
        throw Domain.PlayerError(error)
    }
}

extension Domain.PlayerError {
    init(_ error: HogAudioBindings.PlayerError) {
        self =
            switch error {
            case .Load(let message): .load(message: message)
            case .Device(let message): .device(message: message)
            case .State(let message): .state(message: message)
            }
    }
}

extension Domain.Snapshot {
    init(_ snapshot: HogAudioBindings.Snapshot) {
        self.init(
            state: .init(snapshot.state),
            elapsedSeconds: snapshot.elapsedSeconds,
            totalSeconds: snapshot.totalSeconds,
            underruns: snapshot.underruns,
            volumeScalar: snapshot.volumeScalar,
            muted: snapshot.muted,
            currentIndex: snapshot.currentIndex,
            queueLen: snapshot.queueLen,
            queueVersion: snapshot.queueVersion,
            deviceSuspect: snapshot.deviceSuspect,
            problemSeq: snapshot.problemSeq,
            outputMode: .init(snapshot.outputMode),
            hogHeld: snapshot.hogHeld,
            verdict: snapshot.verdict.map { .init($0) }
        )
    }
}

extension Domain.PlayerState {
    init(_ state: HogAudioBindings.PlayerState) {
        self =
            switch state {
            case .idle: .idle
            case .loaded: .loaded
            case .playing: .playing
            case .paused: .paused
            case .finished: .finished
            case .failed: .failed
            }
    }
}

extension Domain.OutputMode {
    init(_ mode: HogAudioBindings.OutputMode) {
        self =
            switch mode {
            case .exclusive: .exclusive
            case .shared: .shared
            }
    }
}

extension HogAudioBindings.OutputMode {
    init(_ mode: Domain.OutputMode) {
        self =
            switch mode {
            case .exclusive: .exclusive
            case .shared: .shared
            }
    }
}

extension Domain.Verdict {
    init(_ verdict: HogAudioBindings.Verdict) {
        self =
            switch verdict {
            case .bitPerfect: .bitPerfect
            case .altered(let cause): .altered(cause: .init(cause))
            case .unknown(let doubt): .unknown(doubt: .init(doubt))
            }
    }
}

extension Domain.Alteration {
    init(_ cause: HogAudioBindings.Alteration) {
        self =
            switch cause {
            case .lossyTrack: .lossyTrack
            case .tuned: .tuned
            case .sharedMode: .sharedMode
            case .speakers: .speakers
            case .bluetooth: .bluetooth
            case .airPlay: .airPlay
            case .endedEarly: .endedEarly
            case .underrun: .underrun
            case .headphonesMuted: .headphonesMuted
            case .headphonesVolume: .headphonesVolume
            }
    }
}

extension Domain.Doubt {
    init(_ doubt: HogAudioBindings.Doubt) {
        self =
            switch doubt {
            case .deviceUnconfirmed: .deviceUnconfirmed
            case .unrecognizedOutput: .unrecognizedOutput
            case .moreThanTwoChannels: .moreThanTwoChannels
            case .unreadableVolume: .unreadableVolume
            case .externalMuted: .externalMuted
            case .externalVolume: .externalVolume
            case .gainAtFullVolume: .gainAtFullVolume
            case .balance: .balance
            }
    }
}

extension Domain.QueueItem {
    init(_ item: HogAudioBindings.QueueItem) {
        self.init(id: item.id, path: item.path, failure: item.failure)
    }
}

extension Domain.TrackFormat {
    init(_ format: HogAudioBindings.TrackFormat) {
        self.init(
            sampleRate: format.sampleRate,
            bitDepth: format.bitDepth,
            bitrateKbps: format.bitrateKbps,
            channels: format.channels,
            codec: format.codec,
            deviceName: format.deviceName,
            totalSeconds: format.totalSeconds
        )
    }
}

extension Domain.TrackProbe {
    init(_ probe: HogAudioBindings.TrackProbe) {
        self.init(
            sampleRate: probe.sampleRate,
            bitDepth: probe.bitDepth,
            bitrateKbps: probe.bitrateKbps,
            channels: probe.channels,
            codec: probe.codec,
            totalSeconds: probe.totalSeconds
        )
    }
}

extension Domain.TransitionTimings {
    init(_ timings: HogAudioBindings.TransitionTimings) {
        self.init(
            openMs: timings.openMs,
            releaseMs: timings.releaseMs,
            reopenMs: timings.reopenMs,
            acquireMs: timings.acquireMs,
            volumeMs: timings.volumeMs,
            prefillMs: timings.prefillMs,
            startMs: timings.startMs
        )
    }
}
