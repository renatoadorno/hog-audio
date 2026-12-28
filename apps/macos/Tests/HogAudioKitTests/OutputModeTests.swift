import Foundation
import HogAudioBindings
import Testing

@testable import HogAudioKit

@Test @MainActor func aEscolhaGuardadaVaiAoCoreAoAbrir() {
    let fake = FakePlayer()

    let model = PlayerViewModel(player: fake, outputModePreference: .inMemory(.shared))

    #expect(fake.currentMode == .shared)
    #expect(model.display.outputMode == .shared)
}

@Test @MainActor func semEscolhaGuardadaOModoEOExclusivo() {
    let fake = FakePlayer()

    let model = PlayerViewModel(player: fake)

    #expect(fake.currentMode == .exclusive)
    #expect(model.display.outputMode == .exclusive)
}

@Test @MainActor func trocarDeModoChamaOCoreEGuardaAEscolha() async {
    let fake = FakePlayer()
    let preferencia = OutputModePreference.inMemory()
    let model = PlayerViewModel(player: fake, outputModePreference: preferencia)

    model.toggleOutputMode()
    await model.pendingCommand?.value

    #expect(fake.calls.contains("modo compartilhado"))
    #expect(preferencia.load() == .shared)
    #expect(model.display.outputMode == .shared)
}

/// O segundo clique chega antes de a tela mostrar o primeiro: cada um alterna o que o core
/// tem quando chega a vez dele.
@Test @MainActor func doisCliquesSeguidosVoltamAoModoDeAntes() async {
    let fake = FakePlayer()
    let preferencia = OutputModePreference.inMemory()
    let model = PlayerViewModel(player: fake, outputModePreference: preferencia)

    model.toggleOutputMode()
    model.toggleOutputMode()
    await model.pendingCommand?.value

    #expect(
        fake.calls.filter { $0.hasPrefix("modo") } == [
            "modo compartilhado", "modo exclusivo",
        ])
    #expect(preferencia.load() == .exclusive)
}

/// A troca que falha deixa o modo escolhido no core, pausado na posição: a escolha guardada é
/// a do core, e a recusa aparece.
@Test @MainActor func aRecusaDoModoNovoApareceEAEscolhaFicaADoCore() async {
    let fake = FakePlayer()
    fake.modeFailure = PlayerError.Device(
        message: "não consegui trocar para o modo compartilhado: recusado; a reprodução pausou"
    )
    let preferencia = OutputModePreference.inMemory()
    let model = PlayerViewModel(player: fake, outputModePreference: preferencia)

    model.toggleOutputMode()
    await model.pendingCommand?.value

    #expect(model.errorMessage?.contains("pausou") == true)
    #expect(preferencia.load() == .shared)
}

@Test @MainActor func aEscolhaSobreviveEntreSessoesNoUserDefaults() throws {
    let suite = "hog-audio-testes-\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: suite))
    defer { defaults.removePersistentDomain(forName: suite) }

    #expect(OutputModePreference.userDefaults(defaults).load() == .exclusive)
    OutputModePreference.userDefaults(defaults).save(.shared)

    #expect(OutputModePreference.userDefaults(defaults).load() == .shared)
}
