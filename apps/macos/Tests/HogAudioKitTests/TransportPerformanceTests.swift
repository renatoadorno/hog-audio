import Foundation
import HogAudioBindings
import Testing

@testable import HogAudioKit

/// Segura uma carga de metadados até o teste mandar soltar — é o que prova que o transporte
/// não espera por ela, sem depender de relógio.
private actor Gate {
    private var isOpen = false
    private var waiting: [CheckedContinuation<Void, Never>] = []

    func wait() async {
        if isOpen { return }
        await withCheckedContinuation { waiting.append($0) }
    }

    func open() {
        isOpen = true
        for continuation in waiting {
            continuation.resume()
        }
        waiting.removeAll()
    }
}

@MainActor
private final class Completion {
    var done = false
}

/// Espera a task com prazo. `Task.value` não obedece cancelamento, e nem o `.timeLimit` do
/// Swift Testing solta um teste preso nele: se o comando voltar a esperar os metadados, sem
/// isto a suíte trava em vez de reprovar.
@MainActor
private func finishesIn(_ timeout: Duration, _ task: Task<Void, Never>?) async -> Bool {
    guard let task else { return true }
    let completion = Completion()
    Task { @MainActor in
        await task.value
        completion.done = true
    }
    let deadline = ContinuousClock.now + timeout
    while !completion.done, ContinuousClock.now < deadline {
        try? await Task.sleep(for: .milliseconds(10))
    }
    return completion.done
}

private func makeMetadata(_ url: URL) -> TrackMetadata {
    TrackMetadata(title: "meta \(url.path)", artist: nil, album: nil, artwork: nil)
}

@MainActor
private func makeQueue(
    _ count: Int,
    metadataLoader: @escaping @Sendable (URL) async -> TrackMetadata
) -> (PlayerViewModel, FakePlayer) {
    let fake = FakePlayer()
    fake.items = makeItems((0..<count).map { "/tmp/\($0).flac" })
    fake.currentIndex = 0
    fake.state = .loaded
    fake.queueVersion = 1
    let model = PlayerViewModel(
        player: fake,
        loadEntry: { path in
            QueueEntryInfo(
                title: "fila \(path)", artist: "Artista", album: "Álbum", quality: nil,
                qualityDetail: nil, duration: nil, thumbnail: nil, problem: nil
            )
        },
        metadataLoader: metadataLoader
    )
    return (model, fake)
}

@Test @MainActor func nextNaoEsperaOsMetadados() async {
    let portao = Gate()
    let (model, fake) = makeQueue(3) { url in
        await portao.wait()
        return makeMetadata(url)
    }

    model.next()
    let terminou = await finishesIn(.seconds(2), model.pendingCommand)
    #expect(terminou, "o comando ficou esperando a leitura de metadados")
    #expect(fake.navigations == [1])
    #expect(model.currentIndex == 1)

    await portao.open()
    await model.pendingCommand?.value
    await model.metadataLoading?.value
    #expect(model.display.title == "meta /tmp/1.flac")
}

@Test @MainActor func oTituloVemDaFilaAntesDosMetadados() async {
    let portao = Gate()
    let (model, _) = makeQueue(3) { url in
        await portao.wait()
        return makeMetadata(url)
    }
    await model.entryLoading?.value

    model.next()
    let terminou = await finishesIn(.seconds(2), model.pendingCommand)
    #expect(terminou, "o comando ficou esperando a leitura de metadados")

    #expect(model.display.title == "fila /tmp/1.flac")
    #expect(model.display.artist == "Artista")
    await portao.open()
    await model.pendingCommand?.value
}

@Test @MainActor func metadadoAtrasadoDeFaixaAntigaEDescartado() async {
    let portaoDaFaixa1 = Gate()
    let (model, _) = makeQueue(3) { url in
        if url.path == "/tmp/1.flac" {
            await portaoDaFaixa1.wait()
        }
        return makeMetadata(url)
    }

    model.next()
    let primeiroTerminou = await finishesIn(.seconds(2), model.pendingCommand)
    #expect(primeiroTerminou, "o comando ficou esperando a leitura de metadados")
    let cargaDaFaixa1 = model.metadataLoading
    model.next()
    let segundoTerminou = await finishesIn(.seconds(2), model.pendingCommand)
    #expect(segundoTerminou, "o comando ficou esperando a leitura de metadados")
    guard primeiroTerminou, segundoTerminou else {
        await portaoDaFaixa1.open()
        await model.pendingCommand?.value
        return
    }
    await model.metadataLoading?.value
    #expect(model.display.title == "meta /tmp/2.flac")

    // A faixa 1 termina de ler depois que a 2 já assumiu.
    await portaoDaFaixa1.open()
    await cargaDaFaixa1?.value
    model.refresh()
    #expect(model.display.title == "meta /tmp/2.flac")
}

@Test @MainActor func tresNextsRapidosViramUmaCargaSo() async {
    let (model, fake) = makeQueue(5) { makeMetadata($0) }

    model.next()
    model.next()
    model.next()
    await model.pendingCommand?.value

    #expect(fake.navigations == [3])
    #expect(model.currentIndex == 3)
}

@Test @MainActor func nextEPreviousSeguidosNaoCarregamNada() async {
    let (model, fake) = makeQueue(5) { makeMetadata($0) }

    model.next()
    model.previous()
    await model.pendingCommand?.value

    #expect(fake.navigations.isEmpty)
    #expect(model.currentIndex == 0)
}

@Test @MainActor func filaOcupadaNaoBloqueiaEEReliDepois() {
    let (model, fake) = makeQueue(3) { makeMetadata($0) }
    fake.append("/tmp/nova.flac")
    fake.queueVersion += 1

    fake.queueBusy = true
    model.refresh()
    #expect(model.queue.count == 3)

    fake.queueBusy = false
    model.refresh()
    #expect(model.queue.count == 4)
}
