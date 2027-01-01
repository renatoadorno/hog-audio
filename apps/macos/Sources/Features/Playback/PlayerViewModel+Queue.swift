import Domain
public import Foundation

/// Os comandos que mudam a fila. Entram na mesma cadeia do transporte: escolher, remover ou acrescentar uma
/// faixa pode carregar outra.
extension PlayerViewModel {
    public func open(url: URL) {
        add(urls: [url])
    }

    public func add(urls: [URL]) {
        guard !shuttingDown else { return }
        let queuedAt = ContinuousClock.now
        let previous = serializedCommand
        transportCommandsInFlight += 1
        let task = Task {
            defer { transportCommandsInFlight -= 1 }
            await previous?.value
            guard !shuttingDown else { return }
            let wasEmpty = queue.isEmpty
            let files = await Task.detached { [findAudioFiles] in findAudioFiles(urls) }.value
            guard !files.isEmpty else {
                errorMessage = "nenhum arquivo de áudio encontrado"
                return
            }
            let paths = files.map(\.path)
            _ = await Task.detached { [player] in player.appendTracks(paths: paths) }.value
            refresh()
            if wasEmpty {
                // `appendTracks` mantém a assinatura simples da fronteira e não propaga a
                // falha da carga inicial. A seleção explícita torna esse erro visível. A fila
                // estava vazia e os comandos são encadeados: a posição 0 é a faixa que entrou.
                await loadSelection(command: "carga inicial", queuedAt: queuedAt) { [player] in
                    try player.selectTrack(index: 0)
                }
            }
        }
        serializedCommand = task
        pendingCommand = task
    }

    /// Por id, não por índice: a fila da tela pode estar defasada em relação à do engine, e
    /// o índice de uma linha muda a cada remoção.
    public func selectTrack(id: UInt64) {
        guard !shuttingDown else { return }
        let queuedAt = ContinuousClock.now
        let previous = serializedCommand
        transportCommandsInFlight += 1
        let task = Task {
            defer { transportCommandsInFlight -= 1 }
            await previous?.value
            guard !shuttingDown else { return }
            await loadSelection(command: "seleção", queuedAt: queuedAt) { [player] in
                try player.selectTrackId(id: id)
            }
        }
        serializedCommand = task
        pendingCommand = task
    }

    public func removeTrack(id: UInt64) {
        guard !shuttingDown else { return }
        let queuedAt = ContinuousClock.now
        let previous = serializedCommand
        transportCommandsInFlight += 1
        let task = Task {
            defer { transportCommandsInFlight -= 1 }
            await previous?.value
            guard !shuttingDown else { return }
            let removedCurrent = currentItemID == id
            trackChanging = removedCurrent
            do {
                // Removida a atual, o engine já carregou quem assumiu a posição e devolve o
                // formato dela.
                let loaded = try await timed("remoção", queuedAt: queuedAt) { [player] in
                    try player.removeTrackId(id: id)
                }
                if let loaded {
                    apply(loaded: loaded)
                } else {
                    clearErrorFromBeforeCommand()
                    if removedCurrent {
                        queueModel.forgetMetadata()
                        format = nil
                    }
                    refresh()
                }
            } catch {
                await show(failure: error)
            }
        }
        serializedCommand = task
        pendingCommand = task
    }

    public func clearQueue() {
        guard !shuttingDown else { return }
        let previous = serializedCommand
        transportCommandsInFlight += 1
        let task = Task {
            defer { transportCommandsInFlight -= 1 }
            await previous?.value
            guard !shuttingDown else { return }
            do {
                try await Task.detached { [player] in try player.clearQueue() }.value
                queueModel.forgetMetadata()
                format = nil
                errorMessage = nil
                refresh()
            } catch {
                await show(failure: error)
            }
        }
        serializedCommand = task
        pendingCommand = task
    }

    private func loadSelection(
        command: String,
        queuedAt: ContinuousClock.Instant,
        _ select: @escaping @Sendable () throws -> TrackFormat
    ) async {
        trackChanging = true
        do {
            let loaded = try await timed(command, queuedAt: queuedAt, select)
            apply(loaded: loaded)
        } catch {
            await show(failure: error)
        }
    }
}
