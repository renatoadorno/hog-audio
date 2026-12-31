public import Domain
public import Foundation
public import Observation
import os

/// Só o que a tela lê é observado; o resto é `@ObservationIgnored`. Uma atribuição de valor
/// igual não notifica: a macro compara os tipos `Equatable` antes de avisar quem observa.
///
/// O volume e a fila guardam o próprio estado, no `VolumeModel` e no `QueueModel`. Aqui ficam a cadeia de
/// comandos, que é uma só, e o poll, que mostra o que o core diz.
@Observable
public final class PlayerViewModel {
    public private(set) var display: DisplayState
    /// Separado de `display` porque muda a cada tique enquanto toca.
    public private(set) var clock: ClockState
    public var volume: Double { volumeModel.volume }
    public var hasVolume: Bool { volumeModel.hasVolume }
    public var volumeText: String { hasVolume ? "\(Int(volume * 100))%" : "—" }
    public var volumeHelp: String { hasVolume ? "" : "O player não ajusta o volume deste device" }
    public var muted: Bool { volumeModel.muted }
    public internal(set) var errorMessage: String?
    public var queue: [QueueItem] { queueModel.queue }
    public var currentIndex: UInt32? { queueModel.currentIndex }
    /// A linha da faixa atual: é por ela que a fila marca a seleção e rola até a atual.
    public var currentItemID: UInt64? { queueModel.currentItemID }
    public var entries: [String: QueueEntryInfo] { queueModel.entries }

    /// As leituras em andamento, expostas pelo mesmo motivo de `pendingCommand`: quem
    /// precisar saber quando terminaram aguarda a task em vez de adivinhar por tempo.
    public var entryLoading: Task<Void, Never>? { queueModel.entryLoading }
    public var metadataLoading: Task<Void, Never>? { queueModel.metadataLoading }

    /// A task do último comando emitido. Existe para que quem precise saber quando o comando
    /// terminou possa aguardá-la, em vez de adivinhar por tempo — e para que dois comandos
    /// consecutivos sejam observáveis em ordem.
    ///
    /// Os comandos de transporte são encadeados por `serializedCommand`; o worker de volume
    /// pode rodar em paralelo porque coalesce pedidos e o mutex do Rust protege o hardware.
    /// `pendingCommand` continua expondo a task mais recente para testes e desligamento.
    @ObservationIgnored public internal(set) var pendingCommand: Task<Void, Never>?
    /// Daqui até `pendingNavigation`, o que não é `private` é dos comandos, que ficam em
    /// `PlayerViewModel+Transport.swift` e `PlayerViewModel+Queue.swift`. Só eles e este arquivo o usam.
    @ObservationIgnored var serializedCommand: Task<Void, Never>?

    let player: any AudioPlayer
    let volumeModel: VolumeModel
    let queueModel: QueueModel
    let outputModePreference: OutputModePreference
    let findAudioFiles: @Sendable ([URL]) -> [URL]
    @ObservationIgnored var format: TrackFormat? {
        didSet { trackChanging = false }
    }
    /// Um comando está trocando a faixa, ou reabrindo o arquivo dela, que pode ser outro: o core já pode
    /// responder pelo novo, e `format` ainda é o do antigo.
    @ObservationIgnored var trackChanging = false
    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored var advancing = false
    @ObservationIgnored var advancedFinishedIndex: UInt32?
    @ObservationIgnored var transportCommandsInFlight = 0
    @ObservationIgnored private(set) var shuttingDown = false
    /// O último problema do engine já copiado para `errorMessage`, e se uma recuperação do
    /// device está na fila de comandos.
    @ObservationIgnored private var lastProblemSeq: UInt64 = 0
    @ObservationIgnored var recovering = false
    /// O `lastProblemSeq` quando o comando de transporte atual começou. Os comandos de
    /// transporte são encadeados, então um valor só basta.
    @ObservationIgnored private var problemSeqAtCommandStart: UInt64 = 0

    /// A navegação que ainda espera o comando anterior terminar. Cliques novos somam nela em
    /// vez de enfileirar outra carga; `nil` quando nenhuma está esperando.
    @ObservationIgnored var pendingNavigation: NavigationRequest?

    /// Tudo o que toca o core, o disco ou as preferências vem de fora: a casca entrega o de verdade, e os
    /// testes, os dublês.
    public init(
        player: any AudioPlayer,
        outputModePreference: OutputModePreference,
        loadEntry: @escaping @Sendable (String) async -> QueueEntryInfo,
        metadataLoader: @escaping @Sendable (URL) async -> TrackMetadata,
        findAudioFiles: @escaping @Sendable ([URL]) -> [URL]
    ) {
        self.player = player
        self.volumeModel = VolumeModel(player: player)
        self.outputModePreference = outputModePreference
        self.findAudioFiles = findAudioFiles
        // Nada está carregado ainda: o core só registra o modo, sem tocar no device.
        let saved = outputModePreference.load()
        if saved != player.snapshot().outputMode {
            try? player.setOutputMode(mode: saved)
        }
        let snapshot = player.snapshot()
        self.display = displayState(snapshot: snapshot, metadata: nil, format: nil)
        self.clock = clockState(snapshot: snapshot)
        self.queueModel = QueueModel(
            player: player, snapshot: snapshot, loadEntry: loadEntry, metadataLoader: metadataLoader
        )
        // Um problema de antes de a janela abrir não é notícia.
        self.lastProblemSeq = snapshot.problemSeq
    }

    public func startPolling() {
        // Sem isto, um segundo `onAppear` vazaria o timer anterior — o run loop o retém, e
        // a taxa de poll dobraria para sempre.
        stopPolling()
        // Dez vezes por segundo: suficiente para o relógio parecer contínuo, e barato porque
        // o snapshot nunca espera o engine.
        let timer = Timer(timeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.refresh() }
        }
        // Folga para o sistema agrupar este disparo com outros e acordar a CPU menos vezes;
        // 20 ms num relógio de 100 ms não se vê.
        timer.tolerance = 0.02
        // No modo padrão o timer para enquanto o usuário arrasta o volume ou rola a fila: o
        // relógio congelava e o fim da faixa só era percebido quando ele soltava.
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    public func stopPolling() {
        timer?.invalidate()
        timer = nil
    }

    // `isolated`: `timer` é estado da main actor, e `Timer` não é `Sendable` — sem isolar o
    // deinit, o compilador reprova o acesso.
    isolated deinit {
        // A garantia não pode depender de a camada de interface lembrar de chamar
        // `stopPolling`/`shutdown` antes do descarte — sem isto o timer, retido pelo run
        // loop, dispara para sempre chamando um closure que não faz mais nada.
        timer?.invalidate()
    }

    public func refresh() {
        let snapshot = player.snapshot()
        queueModel.follow(snapshot)
        var shown = snapshot
        // Sem isto, a linha técnica diria "AAC" e "bit-perfect" até o comando voltar.
        if trackChanging { shown.verdict = nil }
        display = displayState(
            snapshot: shown,
            metadata: queueModel.shownMetadata(for: snapshot.currentIndex),
            format: format
        )
        clock = clockState(snapshot: snapshot)
        volumeModel.follow(snapshot, commandInFlight: transportCommandsInFlight != 0)

        if snapshot.problemSeq != lastProblemSeq {
            lastProblemSeq = snapshot.problemSeq
            if let problem = player.lastProblem() {
                errorMessage = problem
            }
        }
        // Antes do auto-avanço: a recuperação entra em `transportCommandsInFlight`, e é isso
        // que o impede de tocar a faixa seguinte no device que o macOS pôs no lugar do perdido.
        if snapshot.deviceSuspect, !recovering, !shuttingDown {
            recoverDevice()
        }

        if snapshot.state != .finished {
            advancedFinishedIndex = nil
        }
        if !shuttingDown,
            snapshot.state == .finished,
            let current = snapshot.currentIndex,
            current + 1 < snapshot.queueLen,
            !advancing,
            transportCommandsInFlight == 0,
            advancedFinishedIndex != current
        {
            advanceFromFinished(index: current)
        }
    }

    /// Um comando bem-sucedido limpa o erro de antes dele, mas não um problema que o engine
    /// publicou durante o próprio comando e um tique do poll já mostrou — o aviso de volume
    /// que voltou ao teto sai no fim do Play.
    func clearErrorFromBeforeCommand() {
        if lastProblemSeq == problemSeqAtCommandStart {
            errorMessage = nil
        }
    }

    /// O comando que põe a faixa para tocar pode reabrir o arquivo dela, trocado no disco desde a carga, e
    /// o que falha pode deixar outra faixa carregada: a linha técnica mostra a que está no core. Fora da
    /// main actor, porque espera o engine.
    func reloadFormat() async {
        format = await Task.detached { [player] in player.loadedTrack() }.value
    }

    func show(failure: any Error) async {
        errorMessage = "\(failure)"
        await showLoadedTrack()
    }

    /// Um comando que não fez tocar a faixa que pediu pode ter mudado a fila mesmo assim, ou tê-la
    /// esvaziado: formato, título e capa passam a ser os da faixa em que ela parou.
    func showLoadedTrack() async {
        await reloadFormat()
        refresh()
        queueModel.reloadMetadataForCurrentTrack(refresh: refresh)
        // Com formato, a carga deu certo, e quem falhou foi a partida.
        if format != nil { queueModel.reloadEntryForCurrentTrack() }
    }

    /// Não espera os metadados: antes, o comando seguinte ficava atrás da leitura inteira da
    /// capa pelo AVFoundation. O título aparece na hora pela linha da fila
    /// (`shownMetadata`) e a capa chega quando a leitura terminar.
    func apply(loaded: TrackFormat) {
        format = loaded
        clearErrorFromBeforeCommand()
        refresh()
        queueModel.reloadMetadataForCurrentTrack(refresh: refresh)
        queueModel.reloadEntryForCurrentTrack()
    }

    /// Roda uma chamada bloqueante ao Rust fora da main actor e registra quanto ela levou —
    /// a espera na fila de comandos, a chamada em si e as etapas que o engine mediu dentro
    /// dela. É o que permite comparar antes e depois com números do device real.
    func timed<T: Sendable>(
        _ command: String,
        queuedAt: ContinuousClock.Instant,
        _ work: @escaping @Sendable () throws -> T
    ) async throws -> T {
        let startedAt = ContinuousClock.now
        problemSeqAtCommandStart = lastProblemSeq
        defer { logTransition(command, queuedAt: queuedAt, startedAt: startedAt) }
        return try await Task.detached { try work() }.value
    }

    private func logTransition(
        _ command: String,
        queuedAt: ContinuousClock.Instant,
        startedAt: ContinuousClock.Instant
    ) {
        let finishedAt = ContinuousClock.now
        let phases = player.lastTimings()
        let message = unsafe String(
            format: "%@: espera %.0f ms, comando %.0f ms "
                + "(open %.1f, release %.1f, reopen %.1f, acquire %.1f, volume %.1f, "
                + "prefill %.1f, start %.1f)",
            command,
            milliseconds(startedAt - queuedAt),
            milliseconds(finishedAt - startedAt),
            phases.openMs, phases.releaseMs, phases.reopenMs, phases.acquireMs,
            phases.volumeMs, phases.prefillMs, phases.startMs
        )
        playbackLogger.notice("\(message, privacy: .public)")
    }

    /// Não entra na cadeia dos comandos: a escrita do volume tem o worker dela.
    public func applyVolume(_ scalar: Double) {
        guard !shuttingDown else { return }
        if let writing = volumeModel.request(scalar, showError: { self.errorMessage = $0 }) {
            pendingCommand = writing
        }
    }

    public func setVolumeEditing(_ editing: Bool) {
        volumeModel.setEditing(editing)
    }

    public func shutdown() {
        guard !shuttingDown else { return }
        shuttingDown = true
        stopPolling()
        queueModel.shutdown()
        // `shutdown()` lança justamente para sinalizar quando o device não volta ao estado
        // original — engolir em silêncio deixaria o Mac com outro sample rate sem aviso. A
        // janela que exibiria `errorMessage` já está sendo destruída neste instante: o log é
        // o único canal que sobrevive ao processo para registrar o que aconteceu.
        do {
            try player.shutdown()
        } catch {
            errorMessage = "\(error)"
            playbackLogger.error(
                "falha ao encerrar o player: \(String(describing: error), privacy: .public)")
        }
    }
}
