import Foundation
import HogAudioBindings
import Observation
import Testing

@testable import HogAudioKit

/// `withObservationTracking` chama o `onChange` na thread de quem muda o valor e exige um
/// closure `@Sendable`. Aqui o model só muda na main actor, a mesma dos testes.
private final class Trigger: @unchecked Sendable {
    var fired = false
}

/// Diz se `act` notificou quem leu, antes, o que `read` lê. É o que a tela sente: um body só
/// é recalculado quando algo que ele leu notifica.
@MainActor
private func notifies(reading read: () -> Void, when act: () -> Void) -> Bool {
    let trigger = Trigger()
    withObservationTracking(read, onChange: { trigger.fired = true })
    act()
    return trigger.fired
}

@MainActor
private func playingModel() async -> (PlayerViewModel, FakePlayer) {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .playing
    fake.elapsed = 1.0
    let model = PlayerViewModel(
        player: fake,
        loadEntry: { path in
            QueueEntryInfo(
                title: "fila \(path)", artist: nil, album: nil, quality: nil,
                qualityDetail: nil, duration: nil, thumbnail: nil, problem: nil
            )
        },
        metadataLoader: { url in
            TrackMetadata(title: url.path, artist: nil, album: nil, artwork: nil)
        }
    )
    await model.entryLoading?.value
    model.refresh()
    return (model, fake)
}

// swiftlint:disable multiple_closures_with_trailing_closure - o que se lê e, depois, o que muda

@Test @MainActor func mudancaDeEstadoNotificaQuemLeATela() async {
    let (model, fake) = await playingModel()

    let notificou = notifies(reading: { _ = model.display }) {
        fake.state = .paused
        model.refresh()
    }

    #expect(notificou)
}

/// Tocando, o relógio muda a cada tique do poll, dez vezes por segundo. Só o relógio pode
/// ser recalculado: a capa, o título e a fila ficam como estão. O tique cruza o segundo, para
/// mudar tanto o texto do tempo quanto a fração tocada.
@Test @MainActor func tiqueDoRelogioNaoNotificaQuemLeATelaOuAFila() async {
    let (model, fake) = await playingModel()

    let notificou = notifies(reading: {
        _ = model.display
        _ = model.queue
        _ = model.currentIndex
        _ = model.entries
    }) {
        fake.elapsed = 2.0
        model.refresh()
    }

    #expect(!notificou)
}

@Test @MainActor func tiqueDoRelogioNotificaQuemLeORelogio() async {
    let (model, fake) = await playingModel()

    let notificou = notifies(reading: { _ = model.clock }) {
        fake.elapsed = 2.0
        model.refresh()
    }

    #expect(notificou)
}

@Test @MainActor func refreshSemMudancaNaoNotificaNinguem() async {
    let (model, _) = await playingModel()

    let notificou = notifies(reading: {
        _ = model.display
        _ = model.clock
        _ = model.queue
        _ = model.currentIndex
        _ = model.entries
        _ = model.errorMessage
        _ = model.volume
    }) {
        model.refresh()
        model.refresh()
    }

    #expect(!notificou)
}

// swiftlint:enable multiple_closures_with_trailing_closure
