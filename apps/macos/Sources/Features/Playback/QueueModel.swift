import Domain
import Foundation
import Observation
import os

/// A fila do core, copiada para a tela, e o que se lê do disco para mostrá-la: a linha de cada faixa e os
/// metadados completos da atual. Só lê: quem muda a fila é o `PlayerViewModel`.
@Observable
final class QueueModel {
    private(set) var queue: [QueueItem]
    private(set) var currentIndex: UInt32?
    /// Título, capa, qualidade e duração de cada faixa da fila, pelo caminho. Chega aos poucos
    /// depois que a faixa entra na fila; até lá a linha mostra o nome do arquivo.
    private(set) var entries: [String: QueueEntryInfo] = [:]

    /// A carga das linhas em andamento.
    @ObservationIgnored private(set) var entryLoading: Task<Void, Never>?

    private let player: any AudioPlayer
    private let loadEntry: @Sendable (String) async -> QueueEntryInfo
    @ObservationIgnored private var lastQueueVersion: UInt64?
    @ObservationIgnored private var shuttingDown = false

    /// Soltar uma pasta de mil faixas não pode disparar mil leituras de tag e decodificações
    /// de capa ao mesmo tempo: quatro mantêm a lista enchendo de cima para baixo sem disputar
    /// CPU e disco com a reprodução.
    private let maxConcurrentEntryLoads = 4
    @ObservationIgnored private var pendingEntryPaths: [String] = []
    @ObservationIgnored private var loadingEntryPaths: Set<String> = []
    @ObservationIgnored private var queuedPaths: Set<String> = []

    /// Os metadados completos (com a capa em resolução cheia) da faixa atual carregam fora da
    /// cadeia de comandos: o próximo Next não espera por eles. `metadataPath` diz de qual
    /// faixa são os que estão em `metadata`.
    private let metadataLoader: @Sendable (URL) async -> TrackMetadata
    @ObservationIgnored private var metadata: TrackMetadata?
    @ObservationIgnored private var metadataPath: String?
    @ObservationIgnored private(set) var metadataLoading: Task<Void, Never>?

    init(
        player: any AudioPlayer,
        snapshot: Snapshot,
        loadEntry: @escaping @Sendable (String) async -> QueueEntryInfo,
        metadataLoader: @escaping @Sendable (URL) async -> TrackMetadata
    ) {
        self.player = player
        self.loadEntry = loadEntry
        self.metadataLoader = metadataLoader
        self.currentIndex = snapshot.currentIndex
        self.queue = player.queueItems()
        self.lastQueueVersion = snapshot.queueVersion
        syncEntries()
    }

    /// Um tique do poll.
    func follow(_ snapshot: Snapshot) {
        currentIndex = snapshot.currentIndex
        // `tryQueueItems` nunca espera o engine: com um comando segurando o lock (troca de
        // device leva segundos), a versão não avança e o próximo tique tenta de novo.
        if lastQueueVersion != snapshot.queueVersion, let items = player.tryQueueItems() {
            queue = items
            lastQueueVersion = snapshot.queueVersion
            syncEntries()
        }
    }

    /// Nenhuma leitura nova começa, e o resultado das que correm é descartado.
    func shutdown() {
        shuttingDown = true
        entryLoading?.cancel()
        metadataLoading?.cancel()
        pendingEntryPaths.removeAll()
    }

    /// O que a tela mostra da faixa atual. Logo depois de uma troca os metadados completos
    /// ainda não chegaram: o título vem da linha da fila (ou do nome do arquivo), e a capa da
    /// faixa anterior fica na tela até a nova chegar, em vez de piscar o placeholder.
    func shownMetadata(for index: UInt32?) -> TrackMetadata? {
        guard let index, Int(index) < queue.count else { return metadata }
        let path = queue[Int(index)].path
        if metadataPath == path { return metadata }
        let entry = entries[path]
        return TrackMetadata(
            title: entry?.title
                ?? URL(fileURLWithPath: path).deletingPathExtension().lastPathComponent,
            artist: entry?.artist,
            album: entry?.album,
            artwork: metadata?.artwork
        )
    }

    private var currentPath: String? {
        guard let currentIndex, Int(currentIndex) < queue.count else { return nil }
        return queue[Int(currentIndex)].path
    }

    /// A linha da faixa atual: é por ela que a fila marca a seleção e rola até a atual.
    var currentItemID: UInt64? {
        guard let currentIndex, Int(currentIndex) < queue.count else { return nil }
        return queue[Int(currentIndex)].id
    }

    /// Alinha as linhas carregadas com a fila atual: descarta as de caminhos que saíram e
    /// enfileira, na ordem da fila, as que ainda não existem — o topo visível preenche primeiro.
    private func syncEntries() {
        queuedPaths = Set(queue.map(\.path))
        if entries.keys.contains(where: { !queuedPaths.contains($0) }) {
            entries = entries.filter { queuedPaths.contains($0.key) }
        }
        pendingEntryPaths.removeAll { !queuedPaths.contains($0) }

        var known = Set(entries.keys).union(loadingEntryPaths).union(pendingEntryPaths)
        for item in queue where !known.contains(item.path) {
            pendingEntryPaths.append(item.path)
            known.insert(item.path)
        }
        startEntryLoads()
    }

    /// A faixa carregou, e o arquivo pode não ser mais o que a fila leu: a cópia dele não tinha acabado,
    /// ou ele foi trocado depois. A linha antiga fica até a nova chegar, para a tela não piscar.
    func reloadEntryForCurrentTrack() {
        guard let path = currentPath else { return }
        pendingEntryPaths.removeAll { $0 == path }
        pendingEntryPaths.insert(path, at: 0)
        startEntryLoads()
    }

    private func startEntryLoads() {
        guard entryLoading == nil, !pendingEntryPaths.isEmpty, !shuttingDown else { return }
        entryLoading = Task {
            await drainEntryLoads()
            entryLoading = nil
        }
    }

    private func drainEntryLoads() async {
        await withTaskGroup(of: (String, QueueEntryInfo).self) { group in
            var running = 0
            while true {
                // A faixa que carregou com a leitura dela em curso espera essa acabar, e é lida de novo.
                while running < maxConcurrentEntryLoads, !shuttingDown,
                    let next = pendingEntryPaths.firstIndex(where: {
                        !loadingEntryPaths.contains($0)
                    })
                {
                    let path = pendingEntryPaths.remove(at: next)
                    loadingEntryPaths.insert(path)
                    group.addTask { [loadEntry] in (path, await loadEntry(path)) }
                    running += 1
                }
                guard let (path, info) = await group.next() else { return }
                running -= 1
                loadingEntryPaths.remove(path)
                // A faixa pode ter saído da fila enquanto carregava.
                if !shuttingDown, queuedPaths.contains(path) {
                    entries[path] = info
                }
            }
        }
    }

    /// A fila ficou sem faixa atual: a capa e o título da que saiu não valem mais.
    func forgetMetadata() {
        metadataLoading?.cancel()
        metadata = nil
        metadataPath = nil
    }

    /// `refresh` põe na tela o que mudou aqui, e pode ser chamado bem depois, quando a leitura terminar.
    func reloadMetadataForCurrentTrack(refresh: @escaping () -> Void) {
        metadataLoading?.cancel()
        guard let path = currentPath else {
            metadata = nil
            metadataPath = nil
            refresh()
            return
        }
        // Previous que rebobina recarrega a mesma faixa: os metadados já são dela.
        guard path != metadataPath else { return }
        let metadataLoader = self.metadataLoader
        metadataLoading = Task {
            let startedAt = ContinuousClock.now
            let loaded = await metadataLoader(URL(fileURLWithPath: path))
            // Outra faixa pode ter assumido enquanto esta lia: o resultado dela não vale mais.
            guard !Task.isCancelled, currentPath == path else { return }
            let elapsed = milliseconds(ContinuousClock.now - startedAt)
            playbackLogger.notice(
                "metadados: \(unsafe String(format: "%.0f", elapsed), privacy: .public) ms")
            metadata = loaded
            metadataPath = path
            refresh()
        }
    }
}
