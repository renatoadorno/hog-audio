import Domain
import Foundation
import HogAudioBindings
import Testing

@testable import Infra

/// O core de mentira: anota cada chamada com os argumentos e responde um valor só dela. Nada aqui toca o device.
private final class RecordingCore: AudioPlayerProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var recorded: [String] = []
    var failure: HogAudioBindings.PlayerError?

    /// As chamadas desde a última leitura.
    func takeCalls() -> [String] {
        lock.withLock {
            defer { recorded = [] }
            return recorded
        }
    }

    private func record(_ call: String) { lock.withLock { recorded.append(call) } }
    private func recordOrThrow(_ call: String) throws {
        record(call)
        if let failure { throw failure }
    }
    private func format(_ codec: String) -> HogAudioBindings.TrackFormat {
        .init(
            sampleRate: 96000, bitDepth: 24, bitrateKbps: nil, channels: 2, codec: codec,
            deviceName: "Fone", totalSeconds: 10)
    }
    private func item(_ path: String) -> HogAudioBindings.QueueItem {
        .init(id: 1, path: path, failure: nil)
    }

    func snapshot() -> HogAudioBindings.Snapshot {
        record("snapshot")
        return .init(
            state: .paused, elapsedSeconds: 1, totalSeconds: 2, underruns: 3, volumeScalar: 0.4,
            muted: true, currentIndex: 5, queueLen: 6, queueVersion: 7, deviceSuspect: false,
            problemSeq: 8, outputMode: .shared, hogHeld: true, verdict: .bitPerfect)
    }
    func queueItems() -> [HogAudioBindings.QueueItem] {
        record("queueItems")
        return [item("/fila")]
    }
    func tryQueueItems() -> [HogAudioBindings.QueueItem]? {
        record("tryQueueItems")
        return [item("/fila-sem-espera")]
    }
    func appendTracks(paths: [String]) -> UInt32 {
        record("appendTracks \(paths)")
        return 42
    }
    func removeTrackId(id: UInt64) throws -> HogAudioBindings.TrackFormat? {
        try recordOrThrow("removeTrackId \(id)")
        return format("removida")
    }
    func clearQueue() throws { try recordOrThrow("clearQueue") }
    func selectTrack(index: UInt32) throws -> HogAudioBindings.TrackFormat {
        try recordOrThrow("selectTrack \(index)")
        return format("posição")
    }
    func selectTrackId(id: UInt64) throws -> HogAudioBindings.TrackFormat {
        try recordOrThrow("selectTrackId \(id)")
        return format("id")
    }
    func navigate(steps: Int32) throws -> HogAudioBindings.TrackFormat {
        try recordOrThrow("navigate \(steps)")
        return format("navegada")
    }
    func advance() throws -> HogAudioBindings.TrackFormat? {
        try recordOrThrow("advance")
        return format("avançada")
    }
    func play() throws { try recordOrThrow("play") }
    func pause() throws { try recordOrThrow("pause") }
    func loadedTrack() -> HogAudioBindings.TrackFormat? {
        record("loadedTrack")
        return format("carregada")
    }
    func setOutputMode(mode: HogAudioBindings.OutputMode) throws {
        try recordOrThrow("setOutputMode \(mode)")
    }
    func setVolume(scalar: Float) throws { try recordOrThrow("setVolume \(scalar)") }
    func recover() throws -> Bool {
        try recordOrThrow("recover")
        return true
    }
    func lastProblem() -> String? {
        record("lastProblem")
        return "o problema"
    }
    func lastTimings() -> HogAudioBindings.TransitionTimings {
        record("lastTimings")
        return .init(
            openMs: 1, releaseMs: 2, reopenMs: 3, acquireMs: 4, volumeMs: 5, prefillMs: 6,
            startMs: 7)
    }
    func shutdown() throws { try recordOrThrow("shutdown") }

    // O app não usa as duas, e o protocolo do Domain não as tem.
    func nextTrack() throws -> HogAudioBindings.TrackFormat {
        try recordOrThrow("nextTrack")
        return format("próxima")
    }
    func previousTrack() throws -> HogAudioBindings.TrackFormat {
        try recordOrThrow("previousTrack")
        return format("anterior")
    }
}

@Test func cadaLeituraVaiAoCoreEDevolveARespostaDele() {
    let core = RecordingCore()
    let player = CorePlayer(core: core)

    #expect(player.snapshot() == Domain.Snapshot(core.snapshot()))
    #expect(core.takeCalls() == ["snapshot", "snapshot"])
    #expect(player.queueItems().map(\.path) == ["/fila"])
    #expect(core.takeCalls() == ["queueItems"])
    // A do poll de 10 Hz: a outra espera o engine.
    #expect(player.tryQueueItems()?.map(\.path) == ["/fila-sem-espera"])
    #expect(core.takeCalls() == ["tryQueueItems"])
    #expect(player.loadedTrack()?.codec == "carregada")
    #expect(core.takeCalls() == ["loadedTrack"])
    #expect(player.lastProblem() == "o problema")
    #expect(core.takeCalls() == ["lastProblem"])
    #expect(player.lastTimings().startMs == 7)
    #expect(core.takeCalls() == ["lastTimings"])
}

@Test func cadaComandoVaiAoCoreComOArgumentoDele() throws {
    let core = RecordingCore()
    let player = CorePlayer(core: core)

    #expect(player.appendTracks(paths: ["/a", "/b"]) == 42)
    #expect(core.takeCalls() == [#"appendTracks ["/a", "/b"]"#])
    #expect(try player.removeTrackId(id: 7)?.codec == "removida")
    #expect(core.takeCalls() == ["removeTrackId 7"])
    try player.clearQueue()
    #expect(core.takeCalls() == ["clearQueue"])
    #expect(try player.selectTrack(index: 3).codec == "posição")
    #expect(core.takeCalls() == ["selectTrack 3"])
    #expect(try player.selectTrackId(id: 9).codec == "id")
    #expect(core.takeCalls() == ["selectTrackId 9"])
    #expect(try player.navigate(steps: -2).codec == "navegada")
    #expect(core.takeCalls() == ["navigate -2"])
    #expect(try player.advance()?.codec == "avançada")
    #expect(core.takeCalls() == ["advance"])
    try player.play()
    #expect(core.takeCalls() == ["play"])
    try player.pause()
    #expect(core.takeCalls() == ["pause"])
    try player.setOutputMode(mode: .shared)
    try player.setOutputMode(mode: .exclusive)
    #expect(core.takeCalls() == ["setOutputMode shared", "setOutputMode exclusive"])
    try player.setVolume(scalar: 0.25)
    #expect(core.takeCalls() == ["setVolume 0.25"])
    #expect(try player.recover())
    #expect(core.takeCalls() == ["recover"])
    try player.shutdown()
    #expect(core.takeCalls() == ["shutdown"])
}

/// A tela só conhece o erro do Domain: o do uniffi, solto, viraria outro texto.
@Test func todoComandoQueFalhaLancaOErroDoApp() {
    let core = RecordingCore()
    core.failure = .Device(message: "o device sumiu")
    let player = CorePlayer(core: core)
    let commands: [(String, () throws -> Void)] = [
        ("removeTrackId", { _ = try player.removeTrackId(id: 1) }),
        ("clearQueue", { try player.clearQueue() }),
        ("selectTrack", { _ = try player.selectTrack(index: 0) }),
        ("selectTrackId", { _ = try player.selectTrackId(id: 1) }),
        ("navigate", { _ = try player.navigate(steps: 1) }),
        ("advance", { _ = try player.advance() }),
        ("play", { try player.play() }),
        ("pause", { try player.pause() }),
        ("setOutputMode", { try player.setOutputMode(mode: .shared) }),
        ("setVolume", { try player.setVolume(scalar: 1) }),
        ("recover", { _ = try player.recover() }),
        ("shutdown", { try player.shutdown() }),
    ]
    for (name, command) in commands {
        #expect(throws: Domain.PlayerError.device(message: "o device sumiu"), "\(name)") {
            try command()
        }
    }
}
