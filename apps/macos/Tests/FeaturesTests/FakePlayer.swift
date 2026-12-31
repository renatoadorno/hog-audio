import Domain
import Foundation

@testable import Features

/// device de áudio da máquina onde os testes rodam.
///
/// Desde que `toggle()`, `open()` e `applyVolume()` passaram a rodar o trabalho bloqueante
/// fora da main actor, mais de um `Task.detached` pode chamar este dublê ao mesmo tempo (é
/// exatamente o que o teste de corrida de metadados provoca de propósito) — daí o `lock`
/// em vez de confiar apenas no `@unchecked Sendable`.
nonisolated final class FakePlayer: AudioPlayer, @unchecked Sendable {
    private let lock = NSLock()
    var calls: [String] = []
    var state: PlayerState = .idle
    var appliedVolume: Float?
    // Volume que o device "de verdade" tem — o que `snapshot()` devolve. Só diverge de
    // `appliedVolume` quando `volumeFailure` está setado, simulando uma recusa do
    // hardware.
    var actualVolume: Float? = 0.5
    var muted = false
    var volumeFailure: Error?
    // Simulam o `load` bloqueante do lado Rust (`stop_and_release` pode levar até 2 s) para
    // testes de corrida. O atraso é amarrado ao `path` pedido, não a quando o teste o seta —
    // a ordem real de chegada das duas `Task.detached` não é determinística.
    var loadDelay: TimeInterval = 0
    var delayedPath: String?
    // Mesma ideia para `setVolume`: o atraso é amarrado ao escalar pedido (capturado por
    // closure no instante do `applyVolume()`), não a um contador de chamadas — identifica a
    // requisição certa independente de qual `Task.detached` chega primeiro no dublê. 0.25 e
    // 0.75 são frações binárias exatas: `Float` e `Double` concordam bit a bit, então a
    // comparação abaixo não sofre de arredondamento.
    var volumeDelay: TimeInterval = 0
    var delayedScalar: Float?
    // Segura no device a escrita do `delayedScalar`.
    var volumeGate: DispatchSemaphore?
    // Quantas vezes o volume chegou de fato ao "hardware". O slider emite um pedido por
    // quadro do arrasto; o que não pode acontecer é cada um deles virar uma escrita.
    var volumeWrites = 0
    var items: [QueueItem] = []
    var currentIndex: UInt32?
    var queueVersion: UInt64 = 0
    var queueReads = 0
    var advances = 0
    var advanceDelay: TimeInterval = 0
    var selectionDelay: TimeInterval = 0
    // Segura o comando depois de a faixa nova já estar no snapshot, como no engine.
    var trackChangeGate: DispatchSemaphore?
    // O mesmo no Play, na pausa e na troca de modo.
    var reopenGate: DispatchSemaphore?
    private var holdingCommand = false
    // O relógio da faixa: é o que avança a cada tique do poll enquanto toca.
    var elapsed: Double = 0
    // A perda do device: o snapshot levanta a suspeita e o `recover` confirma, como no engine.
    var deviceSuspect = false
    var problemSeq: UInt64 = 0
    var problem: String?
    var recoveries = 0
    // O aviso que o engine publica no fim de um Play, e um portão que segura o `play()` depois
    // de publicá-lo — é o que reproduz um tique do poll exibindo o aviso antes de o comando
    // voltar.
    var warningOnPlay: String?
    var playGate: DispatchSemaphore?
    // O engine republica o aviso da faixa que acabou antes da hora depois de começar a seguinte.
    var problemAgainOnAdvance = false
    // O modo escolhido, como o engine guarda: muda mesmo quando a troca falha.
    var currentMode: OutputMode = .exclusive
    var modeFailure: Error?
    // O core tira o veredito do volume que o device tem, e não do pedido.
    var verdict: (_ deviceVolume: Float?) -> Verdict? = { _ in nil }

    // O formato do arquivo no disco. O teste o muda para trocar o arquivo depois da carga.
    var fileFormat = TrackFormat(
        sampleRate: 44100, bitDepth: 16, bitrateKbps: nil, channels: 2,
        codec: "flac", deviceName: "Fake", totalSeconds: 10)

    // A carga que falha já com a fila na faixa nova, que fica sem formato: é o que o engine faz quando
    // o arquivo não abre ou o device se perde.
    var loadFailure: Error?
    // A carga dá certo e a partida falha: a faixa fica no core, com o formato dela.
    var startFailure: Error?
    var playFailure: Error?
    // O device não aceita voltar ao que era. A fila se esvazia do mesmo jeito.
    var releaseFailure: Error?
    // O avanço chega à última faixa, a partida a recusa, e não há outra para tentar.
    var lastTrackRefused = false

    private func track() -> TrackFormat { fileFormat }
    private func holdTrackChange() { hold(at: trackChangeGate) }
    private func hold(at gate: DispatchSemaphore?) {
        guard let gate else { return }
        lock.withLock { holdingCommand = true }
        gate.wait()
    }
    /// Espera o comando chegar ao portão. `false` se ele não chegou: sem prazo, um comando que nunca corre
    /// travaria o gate em vez de reprovar.
    func holdsTheCommand() async -> Bool {
        let deadline = ContinuousClock.now + .seconds(10)
        while !lock.withLock({ holdingCommand }) {
            guard ContinuousClock.now < deadline else { return false }
            try? await Task.sleep(for: .milliseconds(1))
        }
        return true
    }
    func loadedTrack() -> TrackFormat? {
        lock.lock()
        defer { lock.unlock() }
        return items.isEmpty || loadFailure != nil ? nil : fileFormat
    }
    /// Como no engine, cada entrada nova ganha um id acima de todos os que já existem.
    private func newItem(_ path: String) -> QueueItem {
        QueueItem(id: (items.map(\.id).max() ?? 0) + 1, path: path, failure: nil)
    }
    /// Acrescenta sem mexer na versão da fila: o teste decide quando o model deve reler.
    func append(_ path: String) {
        lock.lock()
        defer { lock.unlock() }
        items.append(newItem(path))
    }
    func appendTracks(paths: [String]) -> UInt32 {
        lock.lock()
        defer { lock.unlock() }
        for path in paths { items.append(newItem(path)) }
        if currentIndex == nil, !items.isEmpty {
            currentIndex = 0
            state = .loaded
        }
        if !paths.isEmpty { queueVersion += 1 }
        return UInt32(paths.count)
    }
    func queueItems() -> [QueueItem] {
        lock.lock()
        defer { lock.unlock() }
        queueReads += 1
        return items
    }
    func selectTrack(index: UInt32) throws -> TrackFormat {
        if selectionDelay > 0 { Thread.sleep(forTimeInterval: selectionDelay) }
        defer { holdTrackChange() }
        lock.lock()
        defer { lock.unlock() }
        guard Int(index) < items.count else { throw PlayerError.state(message: "índice inválido") }
        calls.append("select")
        currentIndex = index
        if let loadFailure { throw loadFailure }
        if state != .playing { state = .loaded }
        if let startFailure { throw startFailure }
        return track()
    }
    func advance() throws -> TrackFormat? {
        if advanceDelay > 0 { Thread.sleep(forTimeInterval: advanceDelay) }
        defer { holdTrackChange() }
        lock.lock()
        defer { lock.unlock() }
        advances += 1
        guard let current = currentIndex, Int(current + 1) < items.count else { return nil }
        currentIndex = current + 1
        if let loadFailure { throw loadFailure }
        if lastTrackRefused {
            state = .loaded
            return nil
        }
        state = .playing
        if problemAgainOnAdvance { problemSeq += 1 }
        return track()
    }
    func selectTrackId(id: UInt64) throws -> TrackFormat {
        let index: Int? = {
            lock.lock()
            defer { lock.unlock() }
            return items.firstIndex { $0.id == id }
        }()
        guard let index else { throw PlayerError.state(message: "a faixa não está mais na fila") }
        return try selectTrack(index: UInt32(index))
    }
    func play() throws {
        defer { hold(at: reopenGate) }
        lock.lock()
        calls.append("play")
        if let playFailure {
            lock.unlock()
            throw playFailure
        }
        state = .playing
        if let warning = warningOnPlay {
            problem = warning
            problemSeq += 1
        }
        let gate = playGate
        lock.unlock()
        gate?.wait()
    }
    func pause() throws {
        defer { hold(at: reopenGate) }
        lock.lock()
        defer { lock.unlock() }
        calls.append("pause")
        state = .paused
    }
    func setVolume(scalar: Float) throws {
        if scalar == delayedScalar, volumeDelay > 0 {
            Thread.sleep(forTimeInterval: volumeDelay)
        }
        if scalar == delayedScalar { hold(at: volumeGate) }
        lock.lock()
        defer { lock.unlock() }
        volumeWrites += 1
        if let failure = volumeFailure { throw failure }
        appliedVolume = scalar
        actualVolume = scalar
    }
    func snapshot() -> Snapshot {
        lock.lock()
        defer { lock.unlock() }
        return Snapshot(
            state: state, elapsedSeconds: elapsed, totalSeconds: 10,
            underruns: 0, volumeScalar: actualVolume, muted: muted,
            currentIndex: currentIndex, queueLen: UInt32(items.count),
            queueVersion: queueVersion, deviceSuspect: deviceSuspect,
            problemSeq: problemSeq, outputMode: currentMode,
            hogHeld: currentMode == .exclusive
                && [.playing, .paused, .finished].contains(state),
            verdict: verdict(actualVolume))
    }
    func setOutputMode(mode: OutputMode) throws {
        defer { hold(at: reopenGate) }
        lock.lock()
        defer { lock.unlock() }
        calls.append("modo \(mode == .shared ? "compartilhado" : "exclusivo")")
        currentMode = mode
        if let failure = modeFailure { throw failure }
    }
    func recover() throws -> Bool {
        lock.lock()
        defer { lock.unlock() }
        calls.append("recover")
        recoveries += 1
        guard deviceSuspect else { return false }
        deviceSuspect = false
        state = .loaded
        problem = "o device de saída foi desconectado; a reprodução parou"
        problemSeq += 1
        return true
    }
    func lastProblem() -> String? {
        lock.lock()
        defer { lock.unlock() }
        return problem
    }
    func shutdown() {
        lock.lock()
        defer { lock.unlock() }
        calls.append("shutdown")
    }
    // Simula o engine ocupado numa troca de device: `tryQueueItems` desiste em vez de esperar.
    var queueBusy = false
    var navigations: [Int32] = []

    func tryQueueItems() -> [QueueItem]? {
        lock.lock()
        defer { lock.unlock() }
        guard !queueBusy else { return nil }
        queueReads += 1
        return items
    }
    func navigate(steps: Int32) throws -> TrackFormat {
        defer { holdTrackChange() }
        lock.lock()
        defer { lock.unlock() }
        navigations.append(steps)
        guard let current = currentIndex, !items.isEmpty else {
            throw PlayerError.state(message: "sem faixa")
        }
        let target = min(max(Int(current) + Int(steps), 0), items.count - 1)
        currentIndex = UInt32(target)
        if let loadFailure { throw loadFailure }
        if state != .playing { state = .loaded }
        return track()
    }
    func lastTimings() -> TransitionTimings {
        TransitionTimings(
            openMs: 0, releaseMs: 0, reopenMs: 0, acquireMs: 0,
            volumeMs: 0, prefillMs: 0, startMs: 0)
    }
}

/// O que tira faixas da fila.
extension FakePlayer {
    /// Como o engine: removida a faixa atual, quem assume a posição é carregado aqui mesmo e
    /// o formato dela volta na resposta.
    func removeTrackId(id: UInt64) throws -> TrackFormat? {
        defer { holdTrackChange() }
        lock.lock()
        defer { lock.unlock() }
        guard let index = items.firstIndex(where: { $0.id == id }) else {
            throw PlayerError.state(message: "a faixa não está mais na fila")
        }
        calls.append("remove")
        let currentBefore = currentIndex.map(Int.init)
        items.remove(at: index)
        queueVersion += 1
        if currentBefore == index {
            guard index < items.count else {
                currentIndex = nil
                state = .idle
                if let releaseFailure { throw releaseFailure }
                return nil
            }
            currentIndex = UInt32(index)
            if let loadFailure { throw loadFailure }
            return track()
        }
        if let currentBefore, index < currentBefore {
            currentIndex = UInt32(currentBefore - 1)
        }
        return nil
    }
    func clearQueue() throws {
        lock.lock()
        defer { lock.unlock() }
        items.removeAll()
        currentIndex = nil
        state = .idle
        queueVersion += 1
        if let releaseFailure { throw releaseFailure }
    }
}

/// Entradas com ids sequenciais a partir de 1, como o engine dá a uma fila nova.
func makeItems(_ paths: [String]) -> [QueueItem] {
    paths.enumerated().map { QueueItem(id: UInt64($0.offset + 1), path: $0.element, failure: nil) }
}

@MainActor
func playingWithVolume(_ volume: Float?) -> (PlayerViewModel, FakePlayer) {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .playing
    fake.actualVolume = volume
    let model = PlayerViewModel(player: fake)
    model.refresh()
    return (model, fake)
}
