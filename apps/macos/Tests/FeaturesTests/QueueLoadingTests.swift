import Domain
import Foundation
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

/// Quem abre a pasta e escolhe as músicas é a busca que o model recebe.
@Test @MainActor func soEntraNaFilaOQueABuscaDeAudioDevolve() async {
    let fake = FakePlayer()
    let model = PlayerViewModel(
        player: fake,
        audioFiles: { folders in
            folders.flatMap { [$0.appending(path: "1.flac"), $0.appending(path: "2.flac")] }
        }
    )

    model.add(urls: [URL(fileURLWithPath: "/tmp/album")])
    await model.pendingCommand?.value

    #expect(model.queue.map(\.path) == ["/tmp/album/1.flac", "/tmp/album/2.flac"])
    #expect(fake.calls == ["select"], "com a fila vazia, a primeira faixa carrega")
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

/// A cópia do arquivo acaba depois do começo da primeira leitura, que só volta com `firstRead` aberto.
private actor FileBeingCopied {
    private let firstRead: Gate?
    private var wasRead = false

    init(firstRead: Gate? = nil) {
        self.firstRead = firstRead
    }

    func read(_ path: String) async -> QueueEntryInfo {
        let whole = wasRead
        wasRead = true
        if !whole { await firstRead?.wait() }
        return QueueEntryInfo(
            title: "tag de \(path)", artist: nil, album: nil, quality: whole ? "24/96" : nil,
            qualityDetail: nil, duration: whole ? "1:00" : nil, thumbnail: nil,
            problem: whole ? nil : "não consegui abrir o arquivo"
        )
    }
}

/// Uma fila de duas faixas, com `/tmp/a.flac` ainda sendo copiada. `recorder` anota as leituras da outra.
@MainActor
private func modelWithFileBeingCopied(
    _ copied: FileBeingCopied,
    _ recorder: LoadRecorder = LoadRecorder(),
    paths: [String] = ["/tmp/a.flac", "/tmp/b.flac"]
) -> (PlayerViewModel, FakePlayer) {
    let fake = FakePlayer()
    fake.items = makeItems(paths)
    fake.queueVersion = 1
    let loadOther = makeLoader(recorder)
    let model = PlayerViewModel(
        player: fake,
        loadEntry: { path in
            path == "/tmp/a.flac" ? await copied.read(path) : await loadOther(path)
        }
    )
    return (model, fake)
}

/// O triângulo diz que a faixa não toca. Ela carregou, e por isso a linha é lida de novo.
@Test @MainActor func aFaixaQueCarregaPerdeOTrianguloDaPrimeiraLeitura() async {
    let recorder = LoadRecorder()
    let (model, _) = modelWithFileBeingCopied(FileBeingCopied(), recorder)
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

/// A linha relida é a da faixa que carregou, e não a do topo da fila.
@Test @MainActor func aFaixaDoMeioDaFilaTambemPerdeOTriangulo() async {
    let (model, _) = modelWithFileBeingCopied(
        FileBeingCopied(), paths: ["/tmp/b.flac", "/tmp/a.flac"])
    await model.entryLoading?.value
    #expect(model.entries["/tmp/a.flac"]?.problem != nil)

    model.selectTrack(id: 2)
    await model.pendingCommand?.value
    await model.entryLoading?.value

    #expect(model.entries["/tmp/a.flac"]?.problem == nil)
}

/// Com uma pasta grande ainda sendo lida, a linha da faixa que o ouvinte escolheu não espera as outras.
@Test @MainActor func aFaixaEscolhidaPassaNaFrenteDasQueAindaNaoForamLidas() async throws {
    let recorder = LoadRecorder()
    let firstReads = Gate()
    let load = makeLoader(recorder)
    let paths = (0..<12).map { "/tmp/faixa-\($0).flac" }
    let fake = FakePlayer()
    fake.items = makeItems(paths)
    fake.queueVersion = 1
    let model = PlayerViewModel(
        player: fake,
        loadEntry: { path in
            await firstReads.wait()
            return await load(path)
        }
    )

    model.selectTrack(id: 8)
    await model.pendingCommand?.value
    await firstReads.open()
    await model.entryLoading?.value

    // Quatro leituras já tinham vaga antes da escolha, e a ordem dentro de cada lote de quatro varia.
    let position = try #require(await recorder.order.firstIndex(of: paths[7]))
    #expect(position < 8, "foi a \(position + 1)ª a ser lida")
}

/// A primeira leitura ainda corre quando a faixa carrega, e o que ela traz já é velho.
@Test @MainActor func aLeituraEmCursoNaoVenceADaFaixaQueCarregou() async {
    let firstRead = Gate()
    let (model, _) = modelWithFileBeingCopied(FileBeingCopied(firstRead: firstRead))

    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    // A leitura da outra faixa acaba e abre uma vaga. A espera só dá tempo de a segunda desta sair antes da
    // hora: as duas juntas, a velha poderia chegar por último.
    try? await Task.sleep(for: .milliseconds(80))
    #expect(model.entries["/tmp/a.flac"] == nil, "a primeira leitura ainda corre")
    await firstRead.open()
    await model.entryLoading?.value

    #expect(model.entries["/tmp/a.flac"]?.quality == "24/96")
    #expect(model.entries["/tmp/a.flac"]?.problem == nil)
}

/// Outro app tomou o device na hora de tocar. O arquivo abriu do mesmo jeito.
@Test @MainActor func aFaixaQueCarregouENaoPartiuTambemPerdeOTriangulo() async {
    let (model, fake) = modelWithFileBeingCopied(FileBeingCopied())
    await model.entryLoading?.value

    fake.startFailure = PlayerError.device(message: "o device é de outro app")
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    await model.entryLoading?.value

    #expect(model.errorMessage != nil)
    #expect(model.entries["/tmp/a.flac"]?.problem == nil)
}

/// O device se perdeu na carga, e a faixa ficou sem formato. Quem prova que o arquivo abre é o Play.
@Test @MainActor func oPlayTambemTiraOTriangulo() async {
    let (model, fake) = modelWithFileBeingCopied(FileBeingCopied())
    await model.entryLoading?.value
    fake.loadFailure = PlayerError.device(message: "o device é de outro app")
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    await model.entryLoading?.value
    #expect(model.entries["/tmp/a.flac"]?.problem != nil, "nada mostrou que o arquivo abre")

    fake.loadFailure = nil
    fake.state = .loaded
    model.refresh()
    model.toggle()
    await model.pendingCommand?.value
    await model.entryLoading?.value

    #expect(model.entries["/tmp/a.flac"]?.problem == nil)
}

/// O Play abriu o arquivo antes de o device recusar a partida.
@Test @MainActor func oPlayQueODeviceRecusaTambemTiraOTriangulo() async {
    let (model, fake) = modelWithFileBeingCopied(FileBeingCopied())
    await model.entryLoading?.value
    fake.loadFailure = PlayerError.device(message: "o device é de outro app")
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    await model.entryLoading?.value

    fake.loadFailure = nil
    fake.playFailure = PlayerError.device(message: "o device é de outro app")
    fake.state = .loaded
    model.refresh()
    model.toggle()
    await model.pendingCommand?.value
    await model.entryLoading?.value

    #expect(model.errorMessage != nil)
    #expect(model.entries["/tmp/a.flac"]?.problem == nil)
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
