import Foundation
import HogAudioBindings
import Testing

@testable import HogAudioKit

/// Uma faixa de 44,1 kHz na tela, com o arquivo dela já trocado no disco por um de 96 kHz.
@MainActor
private func modelWithReplacedFile(state: PlayerState) async -> (PlayerViewModel, FakePlayer) {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    let model = PlayerViewModel(player: fake)
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    #expect(model.display.technicalLine.contains("44.1 kHz · 16 bit"))

    fake.state = state
    fake.fileFormat = TrackFormat(
        sampleRate: 96000, bitDepth: 24, bitrateKbps: nil, channels: 2,
        codec: "flac", deviceName: "Fake", totalSeconds: 10)
    model.refresh()
    return (model, fake)
}

@Test @MainActor func oPlayMostraOFormatoDoArquivoQueReabriu() async {
    for state in [PlayerState.loaded, .paused, .finished] {
        let (model, _) = await modelWithReplacedFile(state: state)

        model.toggle()
        await model.pendingCommand?.value

        #expect(model.display.technicalLine.contains("96 kHz · 24 bit"))
    }
}

@Test @MainActor func aTrocaDeModoMostraOFormatoDoArquivoQueReabriu() async {
    let (model, _) = await modelWithReplacedFile(state: .playing)

    model.toggleOutputMode()
    await model.pendingCommand?.value

    #expect(model.display.technicalLine.contains("96 kHz · 24 bit"))
}

/// No compartilhado, a recuperação pode seguir a saída padrão, e aí também reabre o arquivo.
@Test @MainActor func aRecuperacaoMostraOFormatoDoArquivoQueReabriu() async {
    let (model, fake) = await modelWithReplacedFile(state: .playing)

    fake.deviceSuspect = true
    model.refresh()
    await model.pendingCommand?.value

    #expect(model.display.technicalLine.contains("96 kHz · 24 bit"))
}
