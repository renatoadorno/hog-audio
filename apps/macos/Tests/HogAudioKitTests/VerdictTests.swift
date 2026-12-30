import AppKit
import HogAudioBindings
import Testing

@testable import HogAudioKit

private let track = TrackFormat(
    sampleRate: 96000, bitDepth: 24, bitrateKbps: nil, channels: 2,
    codec: "flac", deviceName: "Fones de Ouvido Externos", totalSeconds: 208.7
)

private let lossyTrack = TrackFormat(
    sampleRate: 44100, bitDepth: nil, bitrateKbps: 339, channels: 2,
    codec: "aac", deviceName: "Fones de Ouvido Externos", totalSeconds: 208.7
)

private func snap(
    _ verdict: Verdict?,
    state: PlayerState = .playing,
    mode: OutputMode = .exclusive,
    underruns: UInt64 = 0
) -> Snapshot {
    Snapshot(
        state: state, elapsedSeconds: 1, totalSeconds: 208.7,
        underruns: underruns, volumeScalar: 0.3, muted: false,
        currentIndex: 0, queueLen: 1, queueVersion: 0,
        deviceSuspect: false, problemSeq: 0, outputMode: mode,
        hogHeld: mode == .exclusive && state != .loaded, verdict: verdict)
}

private func display(_ snapshot: Snapshot, format: TrackFormat = track) -> DisplayState {
    displayState(snapshot: snapshot, metadata: nil, format: format)
}

private struct Reason {
    let verdict: Verdict
    /// Na linha técnica.
    let label: String
    /// Na dica do botão do modo.
    let sentence: String

    init(_ verdict: Verdict, _ label: String, _ sentence: String) {
        self.verdict = verdict
        self.label = label
        self.sentence = sentence
    }
}

/// Os motivos que acrescentam um texto à linha.
private let reasons = [
    Reason(
        .altered(cause: .lossyTrack), "com perda",
        "Faixa com perda: a compressão do arquivo já perdeu parte da música."
    ),
    Reason(.altered(cause: .tuned), "afinado", "A afinação altera as amostras."),
    Reason(
        .altered(cause: .speakers), "caixas do Mac", "O macOS processa o som das caixas do Mac."),
    Reason(.altered(cause: .bluetooth), "Bluetooth", "O Bluetooth comprime o som."),
    Reason(.altered(cause: .airPlay), "AirPlay", "O AirPlay converte o som."),
    Reason(
        .altered(cause: .endedEarly), "faixa incompleta",
        "A faixa acabou antes da hora, e faltou música."
    ),
    Reason(.altered(cause: .headphonesMuted), "mudo", "O fone está no mudo."),
    Reason(
        .altered(cause: .headphonesVolume), "volume < 100%",
        "Abaixo de 100%, o macOS aplica o volume do fone nas amostras."
    ),
    Reason(
        .unknown(doubt: .deviceUnconfirmed), "device mudou",
        "Algo mudou no device, e o player ainda não o conferiu."
    ),
    Reason(
        .unknown(doubt: .unrecognizedOutput), "saída desconhecida",
        "O player não conhece este tipo de saída, e não sabe se ela altera o som."
    ),
    Reason(
        .unknown(doubt: .moreThanTwoChannels), "mais de 2 canais",
        "O device está num formato de mais de 2 canais, e o player não sabe se ele altera o som."
    ),
    Reason(
        .unknown(doubt: .unreadableVolume), "volume ilegível",
        "O player não consegue acompanhar o volume deste device."
    ),
    Reason(
        .unknown(doubt: .externalMuted), "mudo",
        "O device está no mudo, e o player não sabe onde ele o aplica."
    ),
    Reason(
        .unknown(doubt: .externalVolume), "volume do DAC < 100%",
        "O volume está abaixo de 100%, e o player não sabe onde o device o aplica."
    ),
    Reason(
        .unknown(doubt: .gainAtFullVolume), "100% não é 0 dB",
        "Em 100%, o volume deste device não é 0 dB, e o player não sabe onde ele o aplica."
    ),
    Reason(
        .unknown(doubt: .balance), "balanço fora do centro",
        "O balanço está fora do centro, e o player não sabe onde o macOS o aplica."
    ),
]

@Test func bitPerfectApareceNaLinhaENaDicaQuandoOCoreOAfirma() {
    let d = display(snap(.bitPerfect))
    #expect(d.technicalLine == "96 kHz · 24 bit · flac · hog ativo · bit-perfect")
    #expect(
        d.outputModeHelp
            == "Modo exclusivo: o player toma o device só para si. O som é bit-perfect. "
            + "Clique para o compartilhado, em que os outros apps tocam junto.")
}

@Test func cadaMotivoTemOTextoDeleNaLinhaENaDica() {
    for reason in reasons {
        let d = display(snap(reason.verdict))
        #expect(
            d.technicalLine == "96 kHz · 24 bit · flac · hog ativo · \(reason.label)",
            "\(reason.verdict)")
        #expect(
            d.outputModeHelp
                == "Modo exclusivo: o player toma o device só para si. \(reason.sentence) "
                + "Clique para o compartilhado, em que os outros apps tocam junto.",
            "\(reason.verdict)")
    }
}

/// O selo já diz "compartilhado", e a dica já diz que o macOS mistura o som.
@Test func noCompartilhadoOMotivoNaoSeRepete() {
    let d = display(snap(.altered(cause: .sharedMode), mode: .shared))
    #expect(d.technicalLine == "96 kHz · 24 bit · flac · compartilhado")
    #expect(
        d.outputModeHelp
            == "Modo compartilhado: os outros apps tocam junto, e o macOS mistura o som. "
            + "Clique para voltar ao exclusivo.")
}

@Test func aFaixaComPerdaDizIssoNosDoisModos() {
    let exclusivo = display(snap(.altered(cause: .lossyTrack)), format: lossyTrack)
    #expect(exclusivo.technicalLine == "44.1 kHz · AAC 339 kbps · hog ativo · com perda")

    let compartilhado = display(
        snap(.altered(cause: .lossyTrack), mode: .shared), format: lossyTrack)
    #expect(compartilhado.technicalLine == "44.1 kHz · AAC 339 kbps · compartilhado · com perda")
    #expect(compartilhado.outputModeHelp.contains("Faixa com perda"))
}

/// O contador já está na linha, e ele aparece mesmo quando o motivo é outro.
@Test func oUnderrunNaoSeRepeteNaLinha() {
    let d = display(snap(.altered(cause: .underrun), underruns: 3))
    #expect(d.technicalLine == "96 kHz · 24 bit · flac · hog ativo · 3 underruns")
    #expect(d.outputModeHelp.contains("A música atrasou, e saiu silêncio no lugar."))

    let caixas = display(snap(.altered(cause: .speakers), underruns: 3))
    #expect(
        caixas.technicalLine == "96 kHz · 24 bit · flac · hog ativo · caixas do Mac · 3 underruns")
}

/// Com o device no mudo, o slider pode estar em 100%: falar do volume confundiria o ouvinte.
@Test func noMudoOMotivoEOMudoENaoOVolume() {
    for verdict in [
        Verdict.altered(cause: .headphonesMuted), .unknown(doubt: .externalMuted),
    ] {
        let d = display(snap(verdict))
        #expect(d.technicalLine.hasSuffix("hog ativo · mudo"), "\(verdict)")
        #expect(!d.outputModeHelp.contains("100%"), "\(verdict)")
    }
}

@Test func semVereditoATelaNaoAfirmaNemExplica() {
    let d = display(snap(nil, state: .loaded))
    #expect(d.technicalLine == "96 kHz · 24 bit · flac")
    #expect(
        d.outputModeHelp
            == "Modo exclusivo: o player toma o device só para si. "
            + "Clique para o compartilhado, em que os outros apps tocam junto.")
}

@Test func aPalavraSoApareceQuandoOCoreRespondeBitPerfect() {
    let others: [Verdict?] =
        reasons.map(\.verdict) + [.altered(cause: .sharedMode), .altered(cause: .underrun), nil]
    for verdict in others {
        for mode in [OutputMode.exclusive, .shared] {
            let d = display(snap(verdict, mode: mode))
            for text in [d.technicalLine, d.outputModeHelp, d.outputModeLabel] {
                #expect(!text.contains("bit-perfect"), "\(text)")
            }
        }
    }
}

/// O que não coubesse sumiria pelo fim, e com ele o motivo. A fonte e o cadeado são os do `ContentView`.
@Test func naJanelaMinimaALinhaInteiraCabe() throws {
    let font = NSFont.monospacedSystemFont(
        ofSize: NSFont.preferredFont(forTextStyle: .caption2).pointSize, weight: .regular)
    let openLock = try #require(
        NSImage(systemSymbolName: "lock.open", accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(textStyle: .caption2)))
    let available =
        PlayerLayout.coverSide(in: PlayerLayout.minWindow) - PlayerLayout.technicalLineSpacing
        - openLock.size.width
    let widest = [
        TrackFormat(
            sampleRate: 176400, bitDepth: 24, bitrateKbps: nil, channels: 2,
            codec: "flac", deviceName: "DAC", totalSeconds: 208.7),
        lossyTrack,
    ]
    // No compartilhado o core só responde com um destes, e com underrun a resposta é sempre "não é".
    let inShared: [Verdict] = [
        .altered(cause: .lossyTrack), .altered(cause: .tuned), .altered(cause: .sharedMode),
    ]
    for verdict in reasons.map(\.verdict) + [.bitPerfect, .altered(cause: .sharedMode)] {
        let underruns: UInt64 = if case .altered = verdict { 12 } else { 0 }
        let modes: [OutputMode] = inShared.contains(verdict) ? [.exclusive, .shared] : [.exclusive]
        for format in widest {
            for mode in modes {
                let line = display(
                    snap(verdict, mode: mode, underruns: underruns), format: format
                ).technicalLine
                let width = (line as NSString).size(withAttributes: [.font: font]).width
                #expect(width * PlayerLayout.technicalLineMinScale <= available, "\(line)")
            }
        }
    }
}

/// Uma frase solta na tela não passa pelo core: a dica do botão já prometeu bit-perfect para faixa com
/// perda. Comentário pode usar a palavra.
@Test func nenhumOutroArquivoDoAppEscreveAPalavra() throws {
    let sources = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appending(path: "Sources")
    var checked = 0
    for folder in ["HogAudioKit", "HogAudio"] {
        // Com as subpastas: uma frase numa delas passaria sem ninguém ver.
        let files = try #require(
            FileManager.default.enumerator(
                at: sources.appending(path: folder), includingPropertiesForKeys: nil))
        for case let file as URL in files
        where file.pathExtension == "swift" && file.lastPathComponent != "VerdictText.swift" {
            checked += 1
            for line in try String(contentsOf: file, encoding: .utf8).split(separator: "\n") {
                let code = line.trimmingCharacters(in: .whitespaces)
                #expect(
                    code.hasPrefix("//") || !code.lowercased().contains("bit-perfect"),
                    "\(file.lastPathComponent): \(code)")
            }
        }
    }
    #expect(checked > 5)
}
