import Domain
import Foundation
import Testing

@testable import Features

@Test @MainActor func oVolumeVaiDeZeroAUmParaOEngine() async {
    let fake = FakePlayer()
    let model = PlayerViewModel(player: fake)
    model.applyVolume(0.35)
    // `setVolume` roda fora da main actor — aguarda o comando terminar em vez de adivinhar.
    await model.pendingCommand?.value
    #expect(fake.appliedVolume == 0.35)
}

@Test @MainActor func volumeQueFalhaVoltaAoValorDoDeviceENaoAoPedido() async {
    let fake = FakePlayer()
    fake.actualVolume = 0.5
    fake.volumeFailure = PlayerError.device(message: "device recusou o volume")
    let model = PlayerViewModel(player: fake)

    model.applyVolume(0.9)
    await model.pendingCommand?.value

    #expect(model.errorMessage != nil)
    // O slider não pode continuar exibindo 0.9: o device ficou em 0.5, e é isso que o
    // snapshot — a fonte confiável — reporta.
    #expect(model.volume == 0.5)
}

@Test @MainActor func chamadasConsecutivasDeVolumeAplicamAUltimaPedida() async {
    let fake = FakePlayer()
    let model = PlayerViewModel(player: fake)

    // A primeira chamada "demora" a chegar ao hardware (como um `setVolume` real disputando o
    // mutex que um `play()` segura na aquisição do hog); a segunda é instantânea. Sem
    // encadear `pendingCommand`, a segunda venceria a corrida e o valor antigo chegaria por
    // cima logo depois, em silêncio — exatamente o defeito que o encadeamento fecha.
    fake.delayedScalar = 0.25
    fake.volumeDelay = 0.15

    model.applyVolume(0.25)
    let primeira = model.pendingCommand

    model.applyVolume(0.75)
    let segunda = model.pendingCommand

    await segunda?.value
    await primeira?.value

    #expect(fake.appliedVolume == 0.75)
}

/// O pedido que chega com a escrita anterior ainda no device fica com o mesmo escritor: com dois, a antiga
/// poderia terminar por último e valer.
@Test @MainActor func pedidoDuranteUmaEscritaEsperaAVezDele() async {
    let fake = FakePlayer()
    let gate = DispatchSemaphore(value: 0)
    fake.delayedScalar = 0.25
    fake.volumeGate = gate
    let model = PlayerViewModel(player: fake)

    model.applyVolume(0.25)
    let escrita = model.pendingCommand
    #expect(await fake.holdsTheCommand())
    model.applyVolume(0.75)
    #expect(model.pendingCommand == escrita)
    #expect(model.volume == 0.75)

    gate.signal()
    await escrita?.value
    #expect(fake.volumeWrites == 2)
    #expect(fake.appliedVolume == 0.75)
}

/// A troca de modo solta e toma o device, que pode voltar com outro volume.
@Test @MainActor func aTrocaDeModoTerminaComOVolumeDoDevice() async {
    let (model, fake) = playingWithVolume(0.5)

    model.toggleOutputMode()
    fake.actualVolume = 0.25
    await model.pendingCommand?.value

    #expect(model.volume == 0.25)
}

@Test @MainActor func oArrastoDoSliderNaoViraUmaEscritaPorQuadro() async {
    let fake = FakePlayer()
    let model = PlayerViewModel(player: fake)

    // Um arrasto de slider emite um pedido por quadro. Encadear um comando por pedido faz a
    // fila drenar muito depois de o usuário soltar o controle: com 30 ms de espera por
    // escrita — o que o `write_volume_confirmed` do lado Rust cobrava —, 50 quadros viravam
    // 1,5 s de atraso. O que o hardware precisa é do último valor, não de todos eles.
    for i in 0..<50 {
        model.applyVolume(Double(i) / 50.0)
    }
    await model.pendingCommand?.value

    #expect(fake.volumeWrites < 50)
    // Coalescer não pode custar o destino: o valor que o usuário parou é o que vale.
    #expect(fake.appliedVolume == Float(49.0 / 50.0))
    #expect(model.volume == 49.0 / 50.0)
}

@Test @MainActor func erroDeVolumeSomeDepoisDeUmComandoBemSucedido() async {
    let fake = FakePlayer()
    fake.volumeFailure = PlayerError.device(message: "device recusou o volume")
    let model = PlayerViewModel(player: fake)

    model.applyVolume(0.9)
    await model.pendingCommand?.value
    #expect(model.errorMessage != nil)

    // Sem os `errorMessage = nil` do caminho de sucesso, um erro antigo ficaria preso na
    // tela para sempre, mesmo depois de um comando que funcionou.
    fake.volumeFailure = nil
    model.applyVolume(0.4)
    await model.pendingCommand?.value

    #expect(model.errorMessage == nil)
}

@Test @MainActor func oToggleReleOVolumeRealDoDeviceAoFimDoComando() async {
    let fake = FakePlayer()
    fake.state = .loaded
    // Diferente do default de `volume` (0.5) e do default de `FakePlayer.actualVolume` (0.5):
    // se o teste usasse 0.5, um `toggle()` que não relê nada ainda passaria por acidente.
    fake.actualVolume = 0.82
    let model = PlayerViewModel(player: fake)
    model.refresh()

    model.toggle()
    await model.pendingCommand?.value

    // Comparado ao `Float` original, não ao literal `0.82`: a conversão Float → Double não
    // preserva os mesmos bits, e uma igualdade contra o literal reprovaria por
    // arredondamento, não pela ausência da sincronização que o teste quer provar.
    #expect(fake.actualVolume.map(Double.init) == model.volume)
}

@Test @MainActor func oSliderSegueOVolumeMudadoPorFora() {
    let (model, fake) = playingWithVolume(0.5)

    fake.actualVolume = 0.25
    model.refresh()

    #expect(model.volume == 0.25)
}

@Test @MainActor func oSliderNaoSegueOVolumeForaDeTocarOuPausar() {
    let (model, fake) = playingWithVolume(0.5)
    fake.state = .loaded

    fake.actualVolume = 0.25
    model.refresh()

    #expect(model.volume == 0.5)
}

@Test @MainActor func oSliderNaoPiscaNaTrocaDeFaixa() async {
    let (model, fake) = playingWithVolume(0.5)
    fake.selectionDelay = 0.1

    // Enquanto a troca corre, o device pode relatar o volume de antes da aquisição.
    model.selectTrack(id: 2)
    fake.actualVolume = 0.9
    model.refresh()
    #expect(model.volume == 0.5)

    fake.actualVolume = 0.5
    await model.pendingCommand?.value
}

@Test @MainActor func oSliderNaoSobrescreveUmArrasto() {
    let (model, fake) = playingWithVolume(0.5)

    model.setVolumeEditing(true)
    fake.actualVolume = 0.25
    model.refresh()
    #expect(model.volume == 0.5)

    model.setVolumeEditing(false)
    model.refresh()
    #expect(model.volume == 0.25)
}

@Test @MainActor func oSliderNaoVoltaEnquantoAEscritaNaoChegouAoDevice() async {
    let (model, fake) = playingWithVolume(0.5)
    fake.delayedScalar = 0.25
    fake.volumeDelay = 0.15

    model.applyVolume(0.25)
    let escrita = model.pendingCommand
    model.refresh()
    #expect(model.volume == 0.25)

    await escrita?.value
}

@Test @MainActor func deviceSemControleDeVolumeNaoMexeNoSlider() {
    let (model, fake) = playingWithVolume(0.5)

    fake.actualVolume = nil
    model.refresh()

    #expect(model.volume == 0.5)
}

/// O DAC sem volume toca bit-perfect, e um slider em 50% ao lado disso não diria nada de verdadeiro.
@Test @MainActor func comODeviceSemVolumeOSliderFicaDesligadoESemPorcentagem() async {
    let (model, fake) = playingWithVolume(0.5)
    fake.verdict = { _ in .bitPerfect }
    model.refresh()
    #expect(model.hasVolume)
    #expect(model.volumeText == "50%")

    fake.actualVolume = nil
    model.refresh()
    #expect(!model.hasVolume)
    #expect(model.volumeText == "—")
    #expect(model.volumeHelp == "O player não ajusta o volume deste device")

    // Na troca de faixa o core solta o device por um instante, e o slider não pode piscar.
    let gate = DispatchSemaphore(value: 0)
    fake.trackChangeGate = gate
    fake.verdict = { _ in nil }
    model.selectTrack(id: 2)
    model.refresh()
    #expect(!model.hasVolume)
    gate.signal()
    await model.pendingCommand?.value

    // Sem device em uso, o próximo pode ter volume.
    fake.state = .loaded
    model.refresh()
    #expect(model.hasVolume)
}

@Test @MainActor func volumeIgualAoDoDeviceNaoArredondaOSlider() async {
    let (model, _) = playingWithVolume(0.5)

    // 0.35 em `Float` e de volta em `Double` vira 0.3499999…: o slider mostraria 34%.
    model.applyVolume(0.35)
    await model.pendingCommand?.value
    model.refresh()

    #expect(model.volume == 0.35)
}

private func headphonesVerdict(deviceVolume: Float?) -> Verdict {
    deviceVolume == 1 ? .bitPerfect : .altered(cause: .headphonesVolume)
}

@Test @MainActor func oMotivoSegueOVolumeMexidoNaTelaEPorFora() async {
    let (model, fake) = playingWithVolume(0.5)
    fake.verdict = headphonesVerdict(deviceVolume:)
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    fake.state = .playing
    model.refresh()
    #expect(model.display.technicalLine == "44.1 kHz · 16 bit · flac · hog ativo · volume < 100%")

    model.applyVolume(1)
    await model.pendingCommand?.value
    model.refresh()
    #expect(model.display.technicalLine == "44.1 kHz · 16 bit · flac · hog ativo · bit-perfect")

    fake.actualVolume = 0.94
    model.refresh()
    #expect(model.display.technicalLine.hasSuffix("volume < 100%"))
    #expect(!model.display.outputModeHelp.contains("bit-perfect"))
}

/// Entre 99,5% e 100% a diferença cabe na tolerância do slider, mas não na do veredito.
@Test @MainActor func oSliderNaoDizCemPorCentoComODeviceAbaixo() {
    let (model, fake) = playingWithVolume(1)
    #expect(model.volume == 1)

    fake.actualVolume = 0.997
    model.refresh()
    #expect(model.volume < 1)

    fake.actualVolume = 1
    model.refresh()
    #expect(model.volume == 1)
}

/// A última faixa acabou, o device continua seguro, e o motivo na linha técnica segue o volume dele.
@Test @MainActor func oSliderSegueOVolumeDepoisDoFimDaUltimaFaixa() {
    let (model, fake) = playingWithVolume(0.5)
    fake.currentIndex = 1
    fake.state = .finished

    fake.actualVolume = 1
    model.refresh()

    #expect(model.volume == 1)
}

@Test @MainActor func oMudoDoDeviceApareceNaTela() {
    let (model, fake) = playingWithVolume(0.5)

    fake.muted = true
    model.refresh()

    #expect(model.muted)
}
