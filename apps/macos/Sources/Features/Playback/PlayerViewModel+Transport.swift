import Domain
import Foundation

/// Tocar, pausar, navegar, trocar de modo e o que o poll dispara sozinho. Todos soltam ou tomam o device, e
/// por isso cada um espera o anterior.
extension PlayerViewModel {
    public func toggle() {
        guard !shuttingDown else { return }
        // O trabalho bloqueante (adquirir o hog, trocar o rate, esperar o hardware) roda
        // isolado num `Task.detached`, que só captura `player`, `Sendable` pelo protocolo.
        // A task externa não é detached: herda a main actor, então é o lugar seguro
        // para tocar `self` de volta ao fim, sem violar o checking estrito de Swift 6.
        // Guardada em `pendingCommand` para que o comando seja observável sem depender de
        // relógio: quem precisar saber quando terminou aguarda a task, não um `sleep`.
        //
        // Encadeia com navegação e auto-avanço: todos podem soltar e readquirir o mesmo device,
        // então ordem de chegada precisa ser preservada fora da main actor.
        let queuedAt = ContinuousClock.now
        let previous = serializedCommand
        transportCommandsInFlight += 1
        let task = Task {
            defer { transportCommandsInFlight -= 1 }
            await previous?.value
            guard !shuttingDown else { return }
            let shouldPlay = display.canPlay
            let shouldPause = display.canPause
            guard shouldPlay || shouldPause else { return }
            // A pausa não reabre o arquivo.
            if shouldPlay { trackChanging = true }
            do {
                try await timed(shouldPause ? "pause" : "play", queuedAt: queuedAt) { [player] in
                    if shouldPause {
                        try player.pause()
                    } else {
                        try player.play()
                    }
                }
                // Limpa uma falha anterior: sem isto, um play() que falhou deixaria a
                // mensagem de erro presa na tela mesmo depois de um pause() bem-sucedido.
                clearErrorFromBeforeCommand()
            } catch {
                errorMessage = "\(error)"
            }
            if shouldPlay { await reloadFormat() }
            // Só o `play()` publica volume no `SharedStatus` do lado Rust — quando o teto de
            // segurança agiu, é aqui, ao fim do comando, que o slider precisa reler o valor
            // real do hardware.
            volumeModel.showDeviceVolume(player.snapshot())
            refresh()
            if shouldPlay, format != nil { queueModel.reloadEntryForCurrentTrack() }
        }
        serializedCommand = task
        pendingCommand = task
    }

    public func next() {
        navigate(by: 1)
    }

    public func previous() {
        navigate(by: -1)
    }

    /// Cinco cliques rápidos em Next eram cinco cargas completas, cada uma soltando e tomando
    /// o device. Enquanto a navegação ainda espera o comando anterior, cliques novos só somam
    /// passos nela; quando ela chega ao Rust, uma carga só leva à faixa final.
    private func navigate(by delta: Int32) {
        guard !shuttingDown else { return }
        if let pending = pendingNavigation {
            pending.steps += delta
            return
        }
        let request = NavigationRequest(steps: delta)
        pendingNavigation = request
        let queuedAt = ContinuousClock.now
        let previous = serializedCommand
        transportCommandsInFlight += 1
        let task = Task {
            defer { transportCommandsInFlight -= 1 }
            await previous?.value
            // Daqui em diante esta navegação vai ao Rust: um clique novo abre outra.
            if pendingNavigation === request {
                pendingNavigation = nil
            }
            guard !shuttingDown else { return }
            let steps = request.steps
            guard steps != 0 else { return }
            trackChanging = true
            do {
                let loaded = try await timed("navegação \(steps)", queuedAt: queuedAt) {
                    [player] in try player.navigate(steps: steps)
                }
                apply(loaded: loaded)
            } catch {
                await show(failure: error)
            }
        }
        serializedCommand = task
        pendingCommand = task
    }

    /// Alterna entre o exclusivo e o compartilhado, na hora (ADR 0005). Encadeado com o
    /// transporte, porque a troca solta e toma o device. O modo alternado é o que o core tem
    /// quando chega a vez deste comando, para cliques seguidos não se anularem pela tela velha.
    public func toggleOutputMode() {
        guard !shuttingDown else { return }
        let queuedAt = ContinuousClock.now
        let previous = serializedCommand
        transportCommandsInFlight += 1
        let task = Task {
            defer { transportCommandsInFlight -= 1 }
            await previous?.value
            guard !shuttingDown else { return }
            let target: OutputMode = player.snapshot().outputMode == .shared ? .exclusive : .shared
            trackChanging = true
            do {
                try await timed("troca de modo", queuedAt: queuedAt) { [player] in
                    try player.setOutputMode(mode: target)
                }
                clearErrorFromBeforeCommand()
            } catch {
                errorMessage = "\(error)"
            }
            await reloadFormat()
            // Mesmo recusada, a escolha fica no core: guarda-se a dele.
            let snapshot = player.snapshot()
            outputModePreference.save(snapshot.outputMode)
            volumeModel.showDeviceVolume(snapshot)
            refresh()
        }
        serializedCommand = task
        pendingCommand = task
    }

    func advanceFromFinished(index: UInt32) {
        advancing = true
        advancedFinishedIndex = index
        let queuedAt = ContinuousClock.now
        let previous = serializedCommand
        transportCommandsInFlight += 1
        let task = Task {
            defer {
                advancing = false
                transportCommandsInFlight -= 1
            }
            await previous?.value
            guard !shuttingDown else { return }
            trackChanging = true
            do {
                let advanced: TrackFormat? = try await timed("auto-avanço", queuedAt: queuedAt) {
                    [player] in try player.advance()
                }
                if let loaded = advanced {
                    apply(loaded: loaded)
                } else {
                    await showLoadedTrack()
                }
            } catch {
                await show(failure: error)
            }
        }
        serializedCommand = task
        pendingCommand = task
    }

    /// O engine só detecta a perda no poll; confirmar e parar é um comando, na mesma fila
    /// dos outros, fora da main actor.
    func recoverDevice() {
        recovering = true
        let previous = serializedCommand
        transportCommandsInFlight += 1
        let task = Task {
            defer {
                recovering = false
                transportCommandsInFlight -= 1
            }
            await previous?.value
            guard !shuttingDown else { return }
            // A única falha possível é o player já estar encerrando.
            _ = try? await Task.detached { [player] in try player.recover() }.value
            await reloadFormat()
            refresh()
        }
        serializedCommand = task
        pendingCommand = task
    }
}

/// Os passos somados de uma navegação que ainda não chegou ao Rust. Classe porque os cliques
/// seguintes alteram a mesma instância que a task já capturou; isolada na main actor, como
/// tudo o que a toca.
final class NavigationRequest {
    var steps: Int32

    init(steps: Int32) {
        self.steps = steps
    }
}
