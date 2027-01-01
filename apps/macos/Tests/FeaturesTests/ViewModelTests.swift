import Domain
import Foundation
import Testing

@testable import Features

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
