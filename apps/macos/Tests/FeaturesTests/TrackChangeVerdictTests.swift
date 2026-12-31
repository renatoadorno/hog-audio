import Domain
import Foundation
import Testing

@testable import Features

/// O core já responde pela faixa nova, e o formato na tela ainda é o da antiga: juntos, diriam "AAC" e
/// "bit-perfect" na mesma linha.
@Test(arguments: ["seleção", "próxima", "remoção", "auto-avanço"])
@MainActor func naTrocaDeFaixaOVereditoEsperaOFormatoDaFaixaNova(comando: String) async {
    let (model, fake) = playingWithVolume(1)
    fake.fileFormat = TrackFormat(
        sampleRate: 44100, bitDepth: nil, bitrateKbps: 339, channels: 2,
        codec: "aac", deviceName: "Fake", totalSeconds: 10)
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    fake.fileFormat = TrackFormat(
        sampleRate: 96000, bitDepth: 24, bitrateKbps: nil, channels: 2,
        codec: "flac", deviceName: "Fake", totalSeconds: 10)

    let gate = DispatchSemaphore(value: 0)
    fake.trackChangeGate = gate
    switch comando {
    case "seleção": model.selectTrack(id: 2)
    case "próxima": model.next()
    case "remoção": model.removeTrack(id: 1)
    default:
        fake.state = .finished
        model.refresh()
    }
    let troca = model.pendingCommand
    #expect(await fake.holdsTheCommand())
    fake.state = .playing
    fake.verdict = { _ in .bitPerfect }
    model.refresh()
    #expect(model.display.technicalLine == "44.1 kHz · AAC 339 kbps · hog ativo")
    #expect(!model.display.outputModeHelp.contains("bit-perfect"))

    gate.signal()
    await troca?.value
    #expect(model.display.technicalLine == "96 kHz · 24 bit · flac · hog ativo · bit-perfect")
}

/// O Play e a troca de modo reabrem o arquivo, que pode ter sido trocado no disco desde a carga.
@Test(arguments: ["play", "modo"])
@MainActor func oArquivoReabertoTambemEsperaOFormatoNovo(comando: String) async {
    let (model, fake) = playingWithVolume(1)
    fake.fileFormat = TrackFormat(
        sampleRate: 44100, bitDepth: nil, bitrateKbps: 339, channels: 2,
        codec: "aac", deviceName: "Fake", totalSeconds: 10)
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    fake.fileFormat = TrackFormat(
        sampleRate: 96000, bitDepth: 24, bitrateKbps: nil, channels: 2,
        codec: "flac", deviceName: "Fake", totalSeconds: 10)
    if comando == "play" { fake.state = .paused }
    model.refresh()

    let gate = DispatchSemaphore(value: 0)
    fake.reopenGate = gate
    if comando == "play" { model.toggle() } else { model.toggleOutputMode() }
    let troca = model.pendingCommand
    #expect(await fake.holdsTheCommand())
    fake.state = .playing
    fake.verdict = { _ in .bitPerfect }
    model.refresh()
    #expect(model.display.technicalLine.contains("AAC 339 kbps"))
    #expect(!model.display.technicalLine.contains("bit-perfect"))
    #expect(!model.display.outputModeHelp.contains("bit-perfect"))

    gate.signal()
    await troca?.value
    #expect(model.display.technicalLine.contains("flac"))
    #expect(model.display.technicalLine.hasSuffix("bit-perfect"))
}

/// A pausa não reabre nada: o veredito da faixa que tocava continua valendo.
@Test @MainActor func aPausaNaoEscondeOVeredito() async {
    let (model, fake) = playingWithVolume(1)
    fake.verdict = { _ in .bitPerfect }
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    fake.state = .playing
    model.refresh()

    let gate = DispatchSemaphore(value: 0)
    fake.reopenGate = gate
    model.toggle()
    let pausa = model.pendingCommand
    #expect(await fake.holdsTheCommand())
    model.refresh()
    #expect(model.display.technicalLine.hasSuffix("bit-perfect"))

    gate.signal()
    await pausa?.value
}

/// Remover outra faixa não troca a que toca: o veredito dela não pode sumir.
@Test @MainActor func removerOutraFaixaNaoEscondeOVeredito() async {
    let (model, fake) = playingWithVolume(1)
    model.selectTrack(id: 1)
    await model.pendingCommand?.value
    fake.verdict = { _ in .bitPerfect }

    model.removeTrack(id: 2)
    await model.pendingCommand?.value

    #expect(model.display.technicalLine.hasSuffix("bit-perfect"))
}
