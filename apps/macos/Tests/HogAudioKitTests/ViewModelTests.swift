// swiftlint:disable file_length - acompanha o PlayerViewModel, do dublê aos testes
import Foundation
import HogAudioBindings
import Testing

@testable import HogAudioKit

/// Dublê que registra o que foi chamado. Permite testar a lógica de comando sem tomar o
/// device de áudio da máquina onde os testes rodam.
///
/// Desde que `toggle()`, `open()` e `applyVolume()` passaram a rodar o trabalho bloqueante
/// fora da main actor, mais de um `Task.detached` pode chamar este dublê ao mesmo tempo (é
/// exatamente o que o teste de corrida de metadados provoca de propósito) — daí o `lock`
/// em vez de confiar apenas no `@unchecked Sendable`.
final class FakePlayer: AudioPlayerProtocol, @unchecked Sendable {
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
        guard Int(index) < items.count else { throw PlayerError.State(message: "índice inválido") }
        calls.append("select")
        currentIndex = index
        if let loadFailure { throw loadFailure }
        if state != .playing { state = .loaded }
        if let startFailure { throw startFailure }
        return track()
    }
    func nextTrack() throws -> TrackFormat {
        lock.lock()
        defer { lock.unlock() }
        guard let current = currentIndex, Int(current + 1) < items.count else {
            throw PlayerError.State(message: "fim")
        }
        currentIndex = current + 1
        return track()
    }
    func previousTrack() throws -> TrackFormat {
        lock.lock()
        defer { lock.unlock() }
        guard let current = currentIndex, current > 0 else {
            throw PlayerError.State(message: "início")
        }
        currentIndex = current - 1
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
        guard let index else { throw PlayerError.State(message: "a faixa não está mais na fila") }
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
            throw PlayerError.State(message: "sem faixa")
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
            throw PlayerError.State(message: "a faixa não está mais na fila")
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

@Test @MainActor func oBotaoTocaQuandoParadoEPausaQuandoTocando() async {
    let fake = FakePlayer()
    let model = PlayerViewModel(player: fake)

    fake.state = .loaded
    model.refresh()
    model.toggle()
    // O comando roda numa task de fundo — aguarda ela terminar em vez de adivinhar por tempo.
    await model.pendingCommand?.value
    #expect(fake.calls.contains("play"))

    fake.state = .playing
    model.refresh()
    model.toggle()
    await model.pendingCommand?.value
    #expect(fake.calls.contains("pause"))
}

@Test @MainActor func semFaixaCarregadaOBotaoNaoFazNada() async {
    let fake = FakePlayer()
    let model = PlayerViewModel(player: fake)
    model.refresh()
    model.toggle()
    await model.pendingCommand?.value
    #expect(fake.calls.isEmpty)
}

@Test @MainActor func oVolumeVaiDeZeroAUmParaOEngine() async {
    let fake = FakePlayer()
    let model = PlayerViewModel(player: fake)
    model.applyVolume(0.35)
    // `setVolume` roda fora da main actor — aguarda o comando terminar em vez de adivinhar.
    await model.pendingCommand?.value
    #expect(fake.appliedVolume == 0.35)
}

@Test @MainActor func volumeQueFalhaVoltaAoValorDoDeviceENaoAoPedido() async {
    let fake = FakePlayer()
    fake.actualVolume = 0.5
    fake.volumeFailure = PlayerError.Device(message: "device recusou o volume")
    let model = PlayerViewModel(player: fake)

    model.applyVolume(0.9)
    await model.pendingCommand?.value

    #expect(model.errorMessage != nil)
    // O slider não pode continuar exibindo 0.9: o device ficou em 0.5, e é isso que o
    // snapshot — a fonte confiável — reporta.
    #expect(model.volume == 0.5)
}

@Test @MainActor func chamadasConsecutivasDeVolumeAplicamAUltimaPedida() async {
    let fake = FakePlayer()
    let model = PlayerViewModel(player: fake)

    // A primeira chamada "demora" a chegar ao hardware (como um `setVolume` real disputando o
    // mutex que um `play()` segura na aquisição do hog); a segunda é instantânea. Sem
    // encadear `pendingCommand`, a segunda venceria a corrida e o valor antigo chegaria por
    // cima logo depois, em silêncio — exatamente o defeito que o encadeamento fecha.
    fake.delayedScalar = 0.25
    fake.volumeDelay = 0.15

    model.applyVolume(0.25)
    let primeira = model.pendingCommand

    model.applyVolume(0.75)
    let segunda = model.pendingCommand

    await segunda?.value
    await primeira?.value

    #expect(fake.appliedVolume == 0.75)
}

@Test @MainActor func oArrastoDoSliderNaoViraUmaEscritaPorQuadro() async {
    let fake = FakePlayer()
    let model = PlayerViewModel(player: fake)

    // Um arrasto de slider emite um pedido por quadro. Encadear um comando por pedido faz a
    // fila drenar muito depois de o usuário soltar o controle: com 30 ms de espera por
    // escrita — o que o `write_volume_confirmed` do lado Rust cobrava —, 50 quadros viravam
    // 1,5 s de atraso. O que o hardware precisa é do último valor, não de todos eles.
    for i in 0..<50 {
        model.applyVolume(Double(i) / 50.0)
    }
    await model.pendingCommand?.value

    #expect(fake.volumeWrites < 50)
    // Coalescer não pode custar o destino: o valor que o usuário parou é o que vale.
    #expect(fake.appliedVolume == Float(49.0 / 50.0))
    #expect(model.volume == 49.0 / 50.0)
}

@Test @MainActor func erroDeVolumeSomeDepoisDeUmComandoBemSucedido() async {
    let fake = FakePlayer()
    fake.volumeFailure = PlayerError.Device(message: "device recusou o volume")
    let model = PlayerViewModel(player: fake)

    model.applyVolume(0.9)
    await model.pendingCommand?.value
    #expect(model.errorMessage != nil)

    // Sem os `errorMessage = nil` do caminho de sucesso, um erro antigo ficaria preso na
    // tela para sempre, mesmo depois de um comando que funcionou.
    fake.volumeFailure = nil
    model.applyVolume(0.4)
    await model.pendingCommand?.value

    #expect(model.errorMessage == nil)
}

@Test @MainActor func oRefreshAtualizaOQueATelaMostra() {
    let fake = FakePlayer()
    // O dublê começa em `.idle` de propósito: se `refresh()` fosse removido do teste, o
    // `display` calculado no `init` continuaria mostrando idle, e as asserções abaixo
    // reprovariam — é isso que torna a chamada a `refresh()` decisiva, não decorativa.
    let model = PlayerViewModel(player: fake)
    fake.state = .playing
    model.refresh()
    #expect(model.display.isPlaying)
    #expect(model.display.canPause)
}

@Test @MainActor func oToggleReleOVolumeRealDoDeviceAoFimDoComando() async {
    let fake = FakePlayer()
    fake.state = .loaded
    // Diferente do default de `volume` (0.5) e do default de `FakePlayer.actualVolume` (0.5):
    // se o teste usasse 0.5, um `toggle()` que não relê nada ainda passaria por acidente.
    fake.actualVolume = 0.82
    let model = PlayerViewModel(player: fake)
    model.refresh()

    model.toggle()
    await model.pendingCommand?.value

    // Comparado ao `Float` original, não ao literal `0.82`: a conversão Float → Double não
    // preserva os mesmos bits, e uma igualdade contra o literal reprovaria por
    // arredondamento, não pela ausência da sincronização que o teste quer provar.
    #expect(fake.actualVolume.map(Double.init) == model.volume)
}

@Test @MainActor func aFilaSoERelidaQuandoAVersaoMuda() {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .loaded
    let model = PlayerViewModel(player: fake)

    model.refresh()
    model.refresh()
    #expect(fake.queueReads == 1)

    fake.append("/tmp/b.flac")
    fake.queueVersion = 2
    model.refresh()
    #expect(fake.queueReads == 2)
    #expect(model.queue.count == 2)
}

@Test @MainActor func finishedDisparaUmUnicoAvancoEnquantoACargaCorre() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .finished
    fake.advanceDelay = 0.15
    let model = PlayerViewModel(player: fake)

    model.refresh()
    let advance = model.pendingCommand
    for _ in 0..<5 { model.refresh() }
    await advance?.value

    #expect(fake.advances == 1)
    #expect(model.currentIndex == 1)
}

@Test @MainActor func nextManualPendenteImpedeAutoAvancoDoMesmoFinished() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac", "/tmp/c.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .finished
    let model = PlayerViewModel(player: fake)

    model.next()
    let next = model.pendingCommand
    model.refresh()
    await next?.value

    #expect(fake.advances == 0)
    #expect(model.currentIndex == 1)
}

@Test @MainActor func selecaoEPlayPreservamAOrdemDeChegada() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .loaded
    fake.selectionDelay = 0.1
    let model = PlayerViewModel(player: fake)

    model.selectTrack(id: 2)
    model.toggle()
    await model.pendingCommand?.value

    #expect(fake.calls.suffix(2) == ["select", "play"])
    #expect(fake.currentIndex == 1)
    #expect(fake.state == .playing)
}

@Test @MainActor func shutdownCancelaTransporteQueAindaNaoChegouAoRust() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .loaded
    let model = PlayerViewModel(player: fake)

    model.selectTrack(id: 2)
    let selection = model.pendingCommand
    model.shutdown()
    await selection?.value

    #expect(!fake.calls.contains("select"))
    #expect(fake.calls.contains("shutdown"))
    #expect(fake.currentIndex == 0)
}

@Test @MainActor func remocaoClassificaFaixaAtualDepoisDaSelecaoPendente() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .loaded
    fake.selectionDelay = 0.1
    let model = PlayerViewModel(player: fake)

    model.selectTrack(id: 2)
    model.removeTrack(id: 2)
    await model.pendingCommand?.value

    #expect(model.currentIndex == nil)
    #expect(model.display.title == "nenhuma faixa carregada")
    #expect(model.queue.map(\.path) == ["/tmp/a.flac"])
}

@Test @MainActor func duasRemocoesSeguidasApagamAsFaixasCertas() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac", "/tmp/c.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .loaded
    let model = PlayerViewModel(player: fake)

    // Dois Delete antes de o poll reler a fila: com índices, o segundo pedido chegaria com a
    // posição que a linha tinha antes da primeira remoção.
    model.removeTrack(id: 2)
    model.removeTrack(id: 3)
    await model.pendingCommand?.value

    #expect(fake.items.map(\.path) == ["/tmp/a.flac"])
    #expect(model.errorMessage == nil)
}

@Test @MainActor func removerAFaixaAtualNaoCarregaDeNovoQuemAssumiu() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac", "/tmp/c.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .playing
    let model = PlayerViewModel(player: fake)

    model.removeTrack(id: 1)
    await model.pendingCommand?.value

    // O engine já carregou quem assumiu; carregar de novo soltaria e tomaria o device outra
    // vez, com um corte no som.
    #expect(!fake.calls.contains("select"))
    #expect(model.currentIndex == 0)
    #expect(model.currentItemID == 2)
    #expect(model.display.technicalLine.contains("44.1 kHz"))
}

@MainActor
private func playingWithVolume(_ volume: Float?) -> (PlayerViewModel, FakePlayer) {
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

@Test @MainActor func oSliderSegueOVolumeMudadoPorFora() {
    let (model, fake) = playingWithVolume(0.5)

    fake.actualVolume = 0.25
    model.refresh()

    #expect(model.volume == 0.25)
}

@Test @MainActor func oSliderNaoSegueOVolumeForaDeTocarOuPausar() {
    let (model, fake) = playingWithVolume(0.5)
    fake.state = .loaded

    fake.actualVolume = 0.25
    model.refresh()

    #expect(model.volume == 0.5)
}

@Test @MainActor func oSliderNaoPiscaNaTrocaDeFaixa() async {
    let (model, fake) = playingWithVolume(0.5)
    fake.selectionDelay = 0.1

    // Enquanto a troca corre, o device pode relatar o volume de antes da aquisição.
    model.selectTrack(id: 2)
    fake.actualVolume = 0.9
    model.refresh()
    #expect(model.volume == 0.5)

    fake.actualVolume = 0.5
    await model.pendingCommand?.value
}

@Test @MainActor func oSliderNaoSobrescreveUmArrasto() {
    let (model, fake) = playingWithVolume(0.5)

    model.setVolumeEditing(true)
    fake.actualVolume = 0.25
    model.refresh()
    #expect(model.volume == 0.5)

    model.setVolumeEditing(false)
    model.refresh()
    #expect(model.volume == 0.25)
}

@Test @MainActor func oSliderNaoVoltaEnquantoAEscritaNaoChegouAoDevice() async {
    let (model, fake) = playingWithVolume(0.5)
    fake.delayedScalar = 0.25
    fake.volumeDelay = 0.15

    model.applyVolume(0.25)
    let escrita = model.pendingCommand
    model.refresh()
    #expect(model.volume == 0.25)

    await escrita?.value
}

@Test @MainActor func deviceSemControleDeVolumeNaoMexeNoSlider() {
    let (model, fake) = playingWithVolume(0.5)

    fake.actualVolume = nil
    model.refresh()

    #expect(model.volume == 0.5)
}

/// O DAC sem volume toca bit-perfect, e um slider em 50% ao lado disso não diria nada de verdadeiro.
@Test @MainActor func comODeviceSemVolumeOSliderFicaDesligadoESemPorcentagem() async {
    let (model, fake) = playingWithVolume(0.5)
    fake.verdict = { _ in .bitPerfect }
    model.refresh()
    #expect(model.hasVolume)
    #expect(model.volumeText == "50%")

    fake.actualVolume = nil
    model.refresh()
    #expect(!model.hasVolume)
    #expect(model.volumeText == "—")
    #expect(model.volumeHelp == "O player não ajusta o volume deste device")

    // Na troca de faixa o core solta o device por um instante, e o slider não pode piscar.
    let gate = DispatchSemaphore(value: 0)
    fake.trackChangeGate = gate
    fake.verdict = { _ in nil }
    model.selectTrack(id: 2)
    model.refresh()
    #expect(!model.hasVolume)
    gate.signal()
    await model.pendingCommand?.value

    // Sem device em uso, o próximo pode ter volume.
    fake.state = .loaded
    model.refresh()
    #expect(model.hasVolume)
}

@Test @MainActor func volumeIgualAoDoDeviceNaoArredondaOSlider() async {
    let (model, _) = playingWithVolume(0.5)

    // 0.35 em `Float` e de volta em `Double` vira 0.3499999…: o slider mostraria 34%.
    model.applyVolume(0.35)
    await model.pendingCommand?.value
    model.refresh()

    #expect(model.volume == 0.35)
}

private func headphonesVerdict(deviceVolume: Float?) -> Verdict {
    deviceVolume == 1 ? .bitPerfect : .altered(cause: .headphonesVolume)
}

@Test @MainActor func oMotivoSegueOVolumeMexidoNaTelaEPorFora() async {
    let (model, fake) = playingWithVolume(0.5)
    fake.verdict = headphonesVerdict(deviceVolume:)
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    fake.state = .playing
    model.refresh()
    #expect(model.display.technicalLine == "44.1 kHz · 16 bit · flac · hog ativo · volume < 100%")

    model.applyVolume(1)
    await model.pendingCommand?.value
    model.refresh()
    #expect(model.display.technicalLine == "44.1 kHz · 16 bit · flac · hog ativo · bit-perfect")

    fake.actualVolume = 0.94
    model.refresh()
    #expect(model.display.technicalLine.hasSuffix("volume < 100%"))
    #expect(!model.display.outputModeHelp.contains("bit-perfect"))
}

/// Entre 99,5% e 100% a diferença cabe na tolerância do slider, mas não na do veredito.
@Test @MainActor func oSliderNaoDizCemPorCentoComODeviceAbaixo() {
    let (model, fake) = playingWithVolume(1)
    #expect(model.volume == 1)

    fake.actualVolume = 0.997
    model.refresh()
    #expect(model.volume < 1)

    fake.actualVolume = 1
    model.refresh()
    #expect(model.volume == 1)
}

/// A última faixa acabou, o device continua seguro, e o motivo na linha técnica segue o volume dele.
@Test @MainActor func oSliderSegueOVolumeDepoisDoFimDaUltimaFaixa() {
    let (model, fake) = playingWithVolume(0.5)
    fake.currentIndex = 1
    fake.state = .finished

    fake.actualVolume = 1
    model.refresh()

    #expect(model.volume == 1)
}

/// O core já responde pela faixa nova, e o formato na tela ainda é o da antiga: juntos, diriam "AAC" e
/// "bit-perfect" na mesma linha.
@Test(arguments: ["seleção", "próxima", "remoção", "auto-avanço"])
@MainActor func naTrocaDeFaixaOVereditoEsperaOFormatoDaFaixaNova(comando: String) async {
    let (model, fake) = playingWithVolume(1)
    fake.fileFormat = TrackFormat(
        sampleRate: 44100, bitDepth: nil, bitrateKbps: 339, channels: 2,
        codec: "aac", deviceName: "Fake", totalSeconds: 10)
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    fake.fileFormat = TrackFormat(
        sampleRate: 96000, bitDepth: 24, bitrateKbps: nil, channels: 2,
        codec: "flac", deviceName: "Fake", totalSeconds: 10)

    let gate = DispatchSemaphore(value: 0)
    fake.trackChangeGate = gate
    switch comando {
    case "seleção": model.selectTrack(id: 2)
    case "próxima": model.next()
    case "remoção": model.removeTrack(id: 1)
    default:
        fake.state = .finished
        model.refresh()
    }
    let troca = model.pendingCommand
    #expect(await fake.holdsTheCommand())
    fake.state = .playing
    fake.verdict = { _ in .bitPerfect }
    model.refresh()
    #expect(model.display.technicalLine == "44.1 kHz · AAC 339 kbps · hog ativo")
    #expect(!model.display.outputModeHelp.contains("bit-perfect"))

    gate.signal()
    await troca?.value
    #expect(model.display.technicalLine == "96 kHz · 24 bit · flac · hog ativo · bit-perfect")
}

/// O Play e a troca de modo reabrem o arquivo, que pode ter sido trocado no disco desde a carga.
@Test(arguments: ["play", "modo"])
@MainActor func oArquivoReabertoTambemEsperaOFormatoNovo(comando: String) async {
    let (model, fake) = playingWithVolume(1)
    fake.fileFormat = TrackFormat(
        sampleRate: 44100, bitDepth: nil, bitrateKbps: 339, channels: 2,
        codec: "aac", deviceName: "Fake", totalSeconds: 10)
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    fake.fileFormat = TrackFormat(
        sampleRate: 96000, bitDepth: 24, bitrateKbps: nil, channels: 2,
        codec: "flac", deviceName: "Fake", totalSeconds: 10)
    if comando == "play" { fake.state = .paused }
    model.refresh()

    let gate = DispatchSemaphore(value: 0)
    fake.reopenGate = gate
    if comando == "play" { model.toggle() } else { model.toggleOutputMode() }
    let troca = model.pendingCommand
    #expect(await fake.holdsTheCommand())
    fake.state = .playing
    fake.verdict = { _ in .bitPerfect }
    model.refresh()
    #expect(model.display.technicalLine.contains("AAC 339 kbps"))
    #expect(!model.display.technicalLine.contains("bit-perfect"))
    #expect(!model.display.outputModeHelp.contains("bit-perfect"))

    gate.signal()
    await troca?.value
    #expect(model.display.technicalLine.contains("flac"))
    #expect(model.display.technicalLine.hasSuffix("bit-perfect"))
}

/// A pausa não reabre nada: o veredito da faixa que tocava continua valendo.
@Test @MainActor func aPausaNaoEscondeOVeredito() async {
    let (model, fake) = playingWithVolume(1)
    fake.verdict = { _ in .bitPerfect }
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    fake.state = .playing
    model.refresh()

    let gate = DispatchSemaphore(value: 0)
    fake.reopenGate = gate
    model.toggle()
    let pausa = model.pendingCommand
    #expect(await fake.holdsTheCommand())
    model.refresh()
    #expect(model.display.technicalLine.hasSuffix("bit-perfect"))

    gate.signal()
    await pausa?.value
}

/// Remover outra faixa não troca a que toca: o veredito dela não pode sumir.
@Test @MainActor func removerOutraFaixaNaoEscondeOVeredito() async {
    let (model, fake) = playingWithVolume(1)
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    fake.verdict = { _ in .bitPerfect }

    model.removeTrack(id: 2)
    await model.pendingCommand?.value

    #expect(model.display.technicalLine.hasSuffix("bit-perfect"))
}

@Test @MainActor func oMudoDoDeviceApareceNaTela() {
    let (model, fake) = playingWithVolume(0.5)

    fake.muted = true
    model.refresh()

    #expect(model.muted)
}

@Test @MainActor func problemaDoDeviceApareceUmaVezSo() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac"])
    fake.currentIndex = 0
    fake.state = .playing
    let model = PlayerViewModel(player: fake)

    fake.problem = "o device sumiu"
    fake.problemSeq = 1
    model.refresh()
    #expect(model.errorMessage == "o device sumiu")

    // Um comando bem-sucedido limpa a mensagem; o mesmo problema não pode voltar no tique
    // seguinte.
    model.applyVolume(0.3)
    await model.pendingCommand?.value
    #expect(model.errorMessage == nil)
    model.refresh()
    #expect(model.errorMessage == nil)
}

@Test @MainActor func avisoPublicadoNoPlayNaoSomeQuandoOPlayTermina() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac"])
    fake.currentIndex = 0
    fake.state = .loaded
    fake.warningOnPlay = "o volume voltou ao teto"
    let portao = DispatchSemaphore(value: 0)
    fake.playGate = portao
    let model = PlayerViewModel(player: fake)
    model.refresh()

    model.toggle()
    let limite = ContinuousClock.now + .seconds(2)
    while fake.snapshot().problemSeq == 0, ContinuousClock.now < limite {
        try? await Task.sleep(for: .milliseconds(1))
    }
    // O tique do poll mostra o aviso enquanto o Play ainda não voltou.
    model.refresh()
    #expect(model.errorMessage == "o volume voltou ao teto")

    portao.signal()
    await model.pendingCommand?.value
    #expect(model.errorMessage == "o volume voltou ao teto")
}

@Test @MainActor func avisoDaFaixaCurtaContinuaNaTelaDepoisDoAutoAvanco() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac"])
    fake.currentIndex = 0
    fake.state = .playing
    let model = PlayerViewModel(player: fake)

    fake.state = .finished
    fake.problem = "a.flac veio curta"
    fake.problemSeq = 1
    fake.problemAgainOnAdvance = true
    model.refresh()
    #expect(model.errorMessage == "a.flac veio curta")
    await model.pendingCommand?.value

    #expect(fake.advances == 1)
    #expect(model.currentIndex == 1)
    #expect(model.errorMessage == "a.flac veio curta")
}

@Test @MainActor func problemaDeAntesDeAbrirNaoAparece() {
    let fake = FakePlayer()
    fake.problem = "de uma sessão anterior"
    fake.problemSeq = 3
    let model = PlayerViewModel(player: fake)

    model.refresh()

    #expect(model.errorMessage == nil)
}

@Test @MainActor func deviceSuspeitoNoFimDaFaixaRecuperaENaoAvanca() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .finished
    fake.deviceSuspect = true
    let model = PlayerViewModel(player: fake)

    model.refresh()
    await model.pendingCommand?.value
    model.refresh()

    // O auto-avanço tocaria sozinho no device que o macOS escolhesse no lugar do perdido.
    #expect(fake.recoveries == 1)
    #expect(fake.advances == 0)
    #expect(fake.state == .loaded)
    #expect(model.errorMessage?.contains("desconectado") == true)
}

@Test @MainActor func suspeitaRepetidaNoPollNaoEnfileiraOutraRecuperacao() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac"])
    fake.currentIndex = 0
    fake.state = .playing
    fake.deviceSuspect = true
    let model = PlayerViewModel(player: fake)

    model.refresh()
    model.refresh()
    model.refresh()
    await model.pendingCommand?.value

    #expect(fake.recoveries == 1)
}

@Test @MainActor func doisTogglesRapidosTocamEDepoisPausam() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .loaded
    let model = PlayerViewModel(player: fake)

    model.toggle()
    model.toggle()
    await model.pendingCommand?.value

    #expect(fake.calls.suffix(2) == ["play", "pause"])
    #expect(fake.state == .paused)
}
