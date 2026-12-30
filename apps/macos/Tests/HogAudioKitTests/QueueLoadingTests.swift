import Foundation
import HogAudioBindings
import Testing

@testable import HogAudioKit

/// Registra quem começou, em que ordem e quantos rodavam juntos — é o que prova o limite de
/// cargas simultâneas sem depender de relógio.
private actor LoadRecorder {
    private(set) var inFlight = 0
    private(set) var peak = 0
    private(set) var order: [String] = []

    func started(_ path: String) {
        inFlight += 1
        peak = max(peak, inFlight)
        order.append(path)
    }

    func finished() {
        inFlight -= 1
    }
}

/// O atraso só existe para manter as cargas em voo ao mesmo tempo; o teste aguarda a task de
/// carga, nunca o relógio.
private func makeLoader(
    _ recorder: LoadRecorder
) -> @Sendable (String) async -> QueueEntryInfo {
    { path in
        await recorder.started(path)
        try? await Task.sleep(for: .milliseconds(20))
        await recorder.finished()
        return QueueEntryInfo(
            title: "tag de \(path)", artist: nil, album: nil, quality: "24/96",
            qualityDetail: nil, duration: "1:00", thumbnail: nil, problem: nil
        )
    }
}

@MainActor
private func makeModel(
    with paths: [String],
    _ recorder: LoadRecorder
) -> (PlayerViewModel, FakePlayer) {
    let fake = FakePlayer()
    let model = PlayerViewModel(player: fake, loadEntry: makeLoader(recorder))
    fake.items = makeItems(paths)
    fake.currentIndex = 0
    fake.state = .loaded
    fake.queueVersion += 1
    model.refresh()
    return (model, fake)
}

@Test @MainActor func cadaFaixaQueEntraNaFilaGanhaSuaLinha() async {
    let registro = LoadRecorder()
    let paths = ["/tmp/a.flac", "/tmp/b.flac", "/tmp/c.flac"]
    let (model, _) = makeModel(with: paths, registro)

    await model.entryLoading?.value

    for path in paths {
        #expect(model.entries[path]?.title == "tag de \(path)")
    }
}

@Test @MainActor func nuncaPassaDeQuatroCargasAoMesmoTempo() async {
    let registro = LoadRecorder()
    let paths = (0..<12).map { "/tmp/faixa-\($0).flac" }
    let (model, _) = makeModel(with: paths, registro)

    await model.entryLoading?.value

    #expect(await registro.peak == 4)
    #expect(model.entries.count == 12)
}

@Test @MainActor func oTopoDaFilaCarregaPrimeiro() async {
    let registro = LoadRecorder()
    let paths = (0..<8).map { "/tmp/faixa-\($0).flac" }
    let (model, _) = makeModel(with: paths, registro)

    await model.entryLoading?.value

    // Dentro de um lote de quatro a ordem de partida não é determinística; entre lotes é.
    let ordem = await registro.order
    #expect(Set(ordem.prefix(4)) == Set(paths.prefix(4)))
    #expect(Set(ordem.suffix(4)) == Set(paths.suffix(4)))
}

@Test @MainActor func refreshSemMudancaNaFilaNaoRecarrega() async {
    let registro = LoadRecorder()
    let (model, _) = makeModel(with: ["/tmp/a.flac", "/tmp/b.flac"], registro)
    await model.entryLoading?.value

    model.refresh()
    model.refresh()
    await model.entryLoading?.value

    #expect(await registro.order.count == 2)
}

@Test @MainActor func faixaNovaCarregaSoElaMesma() async {
    let registro = LoadRecorder()
    let (model, fake) = makeModel(with: ["/tmp/a.flac"], registro)
    await model.entryLoading?.value

    fake.append("/tmp/b.flac")
    fake.queueVersion += 1
    model.refresh()
    await model.entryLoading?.value

    #expect(await registro.order == ["/tmp/a.flac", "/tmp/b.flac"])
    #expect(model.entries.count == 2)
}

/// A cópia do arquivo acaba depois da primeira leitura.
private actor FileBeingCopied {
    private var wasRead = false

    func read(_ path: String) -> QueueEntryInfo {
        let whole = wasRead
        wasRead = true
        return QueueEntryInfo(
            title: "tag de \(path)", artist: nil, album: nil, quality: whole ? "24/96" : nil,
            qualityDetail: nil, duration: whole ? "1:00" : nil, thumbnail: nil,
            problem: whole ? nil : "não consegui abrir o arquivo"
        )
    }
}

/// O triângulo diz que a faixa não toca. Ela carregou, e por isso a linha é lida de novo.
@Test @MainActor func aFaixaQueCarregaPerdeOTrianguloDaPrimeiraLeitura() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac"])
    fake.queueVersion = 1
    let copied = FileBeingCopied()
    let recorder = LoadRecorder()
    let loadOther = makeLoader(recorder)
    let model = PlayerViewModel(
        player: fake,
        loadEntry: { path in
            path == "/tmp/a.flac" ? await copied.read(path) : await loadOther(path)
        }
    )
    await model.entryLoading?.value
    #expect(model.entries["/tmp/a.flac"]?.problem != nil)

    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    #expect(
        model.entries["/tmp/a.flac"]?.title == "tag de /tmp/a.flac",
        "a linha antiga fica até a nova chegar")
    await model.entryLoading?.value

    #expect(model.entries["/tmp/a.flac"]?.problem == nil)
    #expect(model.entries["/tmp/a.flac"]?.quality == "24/96")
    #expect(await recorder.order == ["/tmp/b.flac"], "as outras não são lidas de novo")
}

@Test @MainActor func limparAFilaDescartaAsLinhas() async {
    let registro = LoadRecorder()
    let (model, _) = makeModel(with: ["/tmp/a.flac", "/tmp/b.flac"], registro)
    await model.entryLoading?.value
    #expect(model.entries.count == 2)

    model.clearQueue()
    await model.pendingCommand?.value

    #expect(model.entries.isEmpty)
}
