import Domain
import Foundation
import Testing

@testable import Features

@Test @MainActor func problemaDoDeviceApareceUmaVezSo() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac"])
    fake.currentIndex = 0
    fake.state = .playing
    let model = PlayerViewModel(player: fake)

    fake.problem = "o device sumiu"
    fake.problemSeq = 1
    model.refresh()
    #expect(model.errorMessage == "o device sumiu")

    // Um comando bem-sucedido limpa a mensagem; o mesmo problema não pode voltar no tique
    // seguinte.
    model.applyVolume(0.3)
    await model.pendingCommand?.value
    #expect(model.errorMessage == nil)
    model.refresh()
    #expect(model.errorMessage == nil)
}

@Test @MainActor func avisoPublicadoNoPlayNaoSomeQuandoOPlayTermina() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac"])
    fake.currentIndex = 0
    fake.state = .loaded
    fake.warningOnPlay = "o volume voltou ao teto"
    let portao = DispatchSemaphore(value: 0)
    fake.playGate = portao
    let model = PlayerViewModel(player: fake)
    model.refresh()

    model.toggle()
    let limite = ContinuousClock.now + .seconds(2)
    while fake.snapshot().problemSeq == 0, ContinuousClock.now < limite {
        try? await Task.sleep(for: .milliseconds(1))
    }
    // O tique do poll mostra o aviso enquanto o Play ainda não voltou.
    model.refresh()
    #expect(model.errorMessage == "o volume voltou ao teto")

    portao.signal()
    await model.pendingCommand?.value
    #expect(model.errorMessage == "o volume voltou ao teto")
}

@Test @MainActor func avisoDaFaixaCurtaContinuaNaTelaDepoisDoAutoAvanco() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac"])
    fake.currentIndex = 0
    fake.state = .playing
    let model = PlayerViewModel(player: fake)

    fake.state = .finished
    fake.problem = "a.flac veio curta"
    fake.problemSeq = 1
    fake.problemAgainOnAdvance = true
    model.refresh()
    #expect(model.errorMessage == "a.flac veio curta")
    await model.pendingCommand?.value

    #expect(fake.advances == 1)
    #expect(model.currentIndex == 1)
    #expect(model.errorMessage == "a.flac veio curta")
}

@Test @MainActor func problemaDeAntesDeAbrirNaoAparece() {
    let fake = FakePlayer()
    fake.problem = "de uma sessão anterior"
    fake.problemSeq = 3
    let model = PlayerViewModel(player: fake)

    model.refresh()

    #expect(model.errorMessage == nil)
}

@Test @MainActor func deviceSuspeitoNoFimDaFaixaRecuperaENaoAvanca() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac", "/tmp/b.flac"])
    fake.currentIndex = 0
    fake.queueVersion = 1
    fake.state = .finished
    fake.deviceSuspect = true
    let model = PlayerViewModel(player: fake)

    model.refresh()
    await model.pendingCommand?.value
    model.refresh()

    // O auto-avanço tocaria sozinho no device que o macOS escolhesse no lugar do perdido.
    #expect(fake.recoveries == 1)
    #expect(fake.advances == 0)
    #expect(fake.state == .loaded)
    #expect(model.errorMessage?.contains("desconectado") == true)
}

@Test @MainActor func suspeitaRepetidaNoPollNaoEnfileiraOutraRecuperacao() async {
    let fake = FakePlayer()
    fake.items = makeItems(["/tmp/a.flac"])
    fake.currentIndex = 0
    fake.state = .playing
    fake.deviceSuspect = true
    let model = PlayerViewModel(player: fake)

    model.refresh()
    model.refresh()
    model.refresh()
    await model.pendingCommand?.value

    #expect(fake.recoveries == 1)
}
