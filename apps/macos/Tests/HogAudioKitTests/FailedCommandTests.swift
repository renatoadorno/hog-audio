import Foundation
import HogAudioBindings
import Testing

@testable import HogAudioKit

private let refused = PlayerError.Device(message: "o device é de outro app")

/// A primeira faixa tocando, com o título e a capa dela na tela. A capa de cada faixa é o próprio caminho.
@MainActor
private func playingFirst(of paths: [String]) async -> (PlayerViewModel, FakePlayer) {
    let fake = FakePlayer()
    fake.items = makeItems(paths)
    fake.currentIndex = 0
    fake.queueVersion = 1
    let model = PlayerViewModel(
        player: fake,
        metadataLoader: { url in
            TrackMetadata(
                title: "meta \(url.path)", artist: nil, album: nil, artwork: Data(url.path.utf8))
        }
    )
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    await model.metadataLoading?.value
    fake.state = .playing
    model.refresh()
    expectShown("/tmp/a.flac", on: model, after: "carga")
    return (model, fake)
}

/// A tela é a da faixa em `path`: título e capa.
@MainActor
private func expectShown(_ path: String, on model: PlayerViewModel, after command: String) {
    #expect(model.display.title == "meta \(path)", "\(command)")
    #expect(model.display.artwork == Data(path.utf8), "\(command)")
}

/// A tela não mostra faixa nenhuma.
@MainActor
private func expectNothingShown(on model: PlayerViewModel, after command: String) {
    #expect(model.display.title == "nenhuma faixa carregada", "\(command)")
    #expect(model.display.artwork == nil, "\(command)")
    #expect(model.display.technicalLine.isEmpty, "\(command)")
}

/// A fila já está na faixa nova, e a capa na tela seria a da anterior, até outra carregar.
@Test @MainActor func aFaixaQueNaoCarregouMostraACapaDela() async {
    let commands: [(String, @MainActor (PlayerViewModel, FakePlayer) -> Void)] = [
        ("seleção", { model, _ in model.selectTrack(id: 2) }),
        ("navegação", { model, _ in model.next() }),
        ("remoção", { model, _ in model.removeTrack(id: 1) }),
        (
            "auto-avanço",
            { model, fake in
                fake.state = .finished
                model.refresh()
            }
        ),
    ]
    for (name, command) in commands {
        let (model, fake) = await playingFirst(of: ["/tmp/a.flac", "/tmp/b.flac"])

        fake.loadFailure = refused
        command(model, fake)
        await model.pendingCommand?.value
        await model.metadataLoading?.value

        expectShown("/tmp/b.flac", on: model, after: name)
        #expect(model.errorMessage?.contains("o device é de outro app") == true, "\(name)")
    }
}

/// O core esvazia a fila mesmo quando o device não volta ao que era.
@Test @MainActor func limparAFilaComErroTiraAFaixaDaTela() async {
    let (model, fake) = await playingFirst(of: ["/tmp/a.flac"])

    fake.releaseFailure = refused
    model.clearQueue()
    await model.pendingCommand?.value

    expectNothingShown(on: model, after: "limpar")
    #expect(model.errorMessage?.contains("o device é de outro app") == true)
}

@Test @MainActor func removerAUltimaComErroTiraAFaixaDaTela() async {
    let (model, fake) = await playingFirst(of: ["/tmp/a.flac"])

    fake.releaseFailure = refused
    model.removeTrack(id: 1)
    await model.pendingCommand?.value

    expectNothingShown(on: model, after: "remover")
    #expect(model.errorMessage?.contains("o device é de outro app") == true)
}

/// A última faixa carregou, a partida a recusou, e não há outra. A fila já aponta para ela.
@Test @MainActor func oAvancoQueNaoAchaOQueTocarMostraAFaixaDaFila() async {
    let (model, fake) = await playingFirst(of: ["/tmp/a.flac", "/tmp/b.flac"])

    fake.lastTrackRefused = true
    fake.fileFormat.sampleRate = 96000
    fake.state = .finished
    model.refresh()
    await model.pendingCommand?.value
    await model.metadataLoading?.value

    #expect(model.currentIndex == 1)
    expectShown("/tmp/b.flac", on: model, after: "auto-avanço")
    #expect(model.display.technicalLine.contains("96 kHz"))
}
