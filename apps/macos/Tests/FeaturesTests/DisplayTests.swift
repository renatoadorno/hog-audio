import Domain
import Foundation
import Testing

@testable import Features

@Test func formataSegundosComoRelogio() {
    #expect(formatTime(0) == "0:00")
    #expect(formatTime(7) == "0:07")
    #expect(formatTime(83) == "1:23")
    #expect(formatTime(3599) == "59:59")
    #expect(formatTime(3600) == "1:00:00")
    #expect(formatTime(3723) == "1:02:03")
}

/// O `Int` tem 64 bits, e o `%d` lê 32: só um número que não cabe em 32 mostra a diferença.
@Test func asHorasSaemInteirasMesmoAcimaDe32Bits() {
    #expect(formatTime(3600 * 3_000_000_000) == "3000000000:00:00")
}

@Test func tempoInvalidoNaoQuebraORelogio() {
    // total_seconds vem zerado antes de qualquer carga, e NaN é o que sai de uma divisão
    // por taxa zero. Nenhum dos dois pode virar "-1:-1" na tela.
    #expect(formatTime(-5) == "0:00")
    #expect(formatTime(.nan) == "0:00")
    #expect(formatTime(.infinity) == "0:00")
}

private let track = TrackFormat(
    sampleRate: 96000, bitDepth: 24, bitrateKbps: nil, channels: 2,
    codec: "flac", deviceName: "Fones de Ouvido Externos", totalSeconds: 208.7
)

private let tags = TrackMetadata(
    title: "House of Memories", artist: "Panic! At The Disco",
    album: "Death of a Bachelor", artwork: nil
)

/// Por padrão, o exclusivo com o hog seguro nos estados em que o device fica retido.
private func snap(
    _ state: PlayerState,
    elapsed: Double = 0,
    underruns: UInt64 = 0,
    current: UInt32? = 0,
    queueLen: UInt32 = 1,
    mode: OutputMode = .exclusive,
    hogHeld: Bool? = nil
) -> Snapshot {
    let held = [.playing, .paused, .finished].contains(state)
    return Snapshot(
        state: state, elapsedSeconds: elapsed, totalSeconds: 208.7,
        underruns: underruns, volumeScalar: 0.5, muted: false,
        currentIndex: current, queueLen: queueLen, queueVersion: 0,
        deviceSuspect: false, problemSeq: 0, outputMode: mode,
        hogHeld: hogHeld ?? (mode == .exclusive && held))
}

@Test func noCompartilhadoOSeloDizCompartilhadoENuncaHogNemBitPerfect() {
    for estado in [PlayerState.playing, .paused, .finished] {
        let d = displayState(snapshot: snap(estado, mode: .shared), metadata: tags, format: track)
        #expect(d.technicalLine.contains("compartilhado"), "\(estado)")
        #expect(!d.technicalLine.contains("hog ativo"), "\(estado)")
        #expect(!d.technicalLine.contains("bit-perfect"), "\(estado)")
    }
}

@Test func oSeloDoCompartilhadoSoApareceComAFaixaEmUso() {
    let d = displayState(snapshot: snap(.loaded, mode: .shared), metadata: tags, format: track)
    #expect(!d.technicalLine.contains("compartilhado"))
}

/// Pausado no compartilhado e trocado para o exclusivo: nada é tomado até o Play.
@Test func semOHogSeguroOExclusivoNaoTemSelo() {
    let d = displayState(snapshot: snap(.paused, hogHeld: false), metadata: tags, format: track)
    #expect(!d.technicalLine.contains("hog ativo"))
    #expect(!d.technicalLine.contains("compartilhado"))
}

@Test func oBotaoMostraOModoEscolhido() {
    let exclusivo = displayState(snapshot: snap(.playing), metadata: tags, format: track)
    #expect(exclusivo.outputMode == .exclusive)
    #expect(exclusivo.outputModeLabel == "Modo exclusivo")
    #expect(exclusivo.outputModeHelp.contains("compartilhado"))

    let compartilhado = displayState(
        snapshot: snap(.loaded, mode: .shared), metadata: nil, format: nil
    )
    #expect(compartilhado.outputMode == .shared)
    #expect(compartilhado.outputModeLabel == "Modo compartilhado")
    #expect(compartilhado.outputModeHelp.contains("o macOS mistura o som"))
}

@Test func tocandoMostraPausar() {
    let d = displayState(snapshot: snap(.playing, elapsed: 83), metadata: tags, format: track)
    #expect(d.isPlaying)
    #expect(d.canPause)
    #expect(d.title == "House of Memories")
}

@Test func oRelogioMostraOTempoEOProgresso() {
    let c = clockState(snapshot: snap(.playing, elapsed: 83))
    #expect(c.elapsed == "1:23")
    #expect(c.total == "3:28")
    #expect(abs(c.progress - 83 / 208.7) < 0.001)
}

@Test func semFaixaCarregadaNaoDaParaTocar() {
    let vazio = Snapshot(
        state: .idle, elapsedSeconds: 0, totalSeconds: 0,
        underruns: 0, volumeScalar: 0.5, muted: false,
        currentIndex: nil, queueLen: 0, queueVersion: 0,
        deviceSuspect: false, problemSeq: 0, outputMode: .exclusive,
        hogHeld: false)
    let d = displayState(snapshot: vazio, metadata: nil, format: nil)
    #expect(!d.canPlay)
    #expect(!d.canPause)
    #expect(clockState(snapshot: vazio).progress == 0)
    #expect(d.technicalLine.isEmpty)
}

@Test func aLinhaTecnicaMostraOQueOProjetoFazDeDiferente() {
    let d = displayState(snapshot: snap(.playing), metadata: tags, format: track)
    #expect(d.technicalLine.contains("96 kHz"))
    #expect(d.technicalLine.contains("24 bit"))
    #expect(d.technicalLine.contains("flac"))
    #expect(d.technicalLine.contains("hog ativo"))
}

@Test func pausadoAindaSegurraODevice() {
    let d = displayState(snapshot: snap(.paused, elapsed: 40), metadata: tags, format: track)
    #expect(!d.isPlaying)
    #expect(d.canPlay)
    #expect(d.technicalLine.contains("hog ativo"))
}

@Test func carregadoAindaNaoSegurraODevice() {
    let d = displayState(snapshot: snap(.loaded), metadata: tags, format: track)
    #expect(d.canPlay)
    #expect(!d.technicalLine.contains("hog ativo"))
}

@Test func underrunsAparecemNaLinhaTecnica() {
    let d = displayState(snapshot: snap(.playing, underruns: 3), metadata: tags, format: track)
    #expect(d.technicalLine.contains("3 underruns"))
}

@Test func taxaDeAmostragemDerivadaDeCdMostraACasaDecimal() {
    // 44,1/88,2/176,4 kHz são a família derivada de CD e cobrem a maior parte dos FLAC reais.
    // 96000 (a fixture `track`) é múltiplo redondo de 1000 e mascara truncamento — por isso
    // este caso precisa de uma taxa própria.
    let cd = TrackFormat(
        sampleRate: 44100, bitDepth: 16, bitrateKbps: nil, channels: 2,
        codec: "flac", deviceName: "Fones de Ouvido Externos", totalSeconds: 208.7
    )
    let d = displayState(snapshot: snap(.playing), metadata: tags, format: cd)
    #expect(d.technicalLine.contains("44.1 kHz"))
}

@Test func aFaixaTerminadaPodeSerTocadaDeNovo() {
    let d = displayState(snapshot: snap(.finished, elapsed: 208.7), metadata: tags, format: track)
    #expect(d.canPlay)
    #expect(!d.canPause)
    // `poll_finished` do lado Rust só chama `AudioDeviceStop`: o device continua retido, e a
    // linha técnica não pode apagar o "hog ativo" justo no instante em que a surpresa de o
    // Mac continuar mudo é maior.
    #expect(d.technicalLine.contains("hog ativo"))
}

@Test func navegacaoRespeitaPontasERegraDosTresSegundos() {
    let first = displayState(
        snapshot: snap(.playing, elapsed: 2.9, current: 0, queueLen: 3),
        metadata: tags,
        format: track
    )
    #expect(!first.canGoPrevious)
    #expect(first.canGoNext)

    let rewind = displayState(
        snapshot: snap(.playing, elapsed: 3.0, current: 0, queueLen: 3),
        metadata: tags,
        format: track
    )
    #expect(rewind.canGoPrevious)

    let last = displayState(
        snapshot: snap(.paused, current: 2, queueLen: 3),
        metadata: tags,
        format: track
    )
    #expect(last.canGoPrevious)
    #expect(!last.canGoNext)
}

@Test func aLinhaTecnicaDaFaixaComPerdaMostraCodecEBitrate() {
    let aac = TrackFormat(
        sampleRate: 48000, bitDepth: nil, bitrateKbps: 339, channels: 2,
        codec: "aac", deviceName: "Fones de Ouvido Externos", totalSeconds: 208.7
    )
    let d = displayState(snapshot: snap(.playing), metadata: tags, format: aac)
    #expect(d.technicalLine == "48 kHz · AAC 339 kbps · hog ativo")
}
