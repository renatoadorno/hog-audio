import Foundation
import HogAudioBindings

/// O que a tela mostra — distinto de `Snapshot`, que é o estado do engine. `Snapshot` fala a
/// língua do motor de áudio; `DisplayState` já vem traduzido para o que a interface renderiza.
///
/// O relógio fica de fora, em `ClockState`: ele muda a cada tique enquanto toca, e quem lê o
/// resto da tela (capa, título, botões) não pode ser recalculado junto.
public struct DisplayState: Equatable, Sendable {
    public let title: String
    public let artist: String
    public let album: String
    public let artwork: Data?
    public let canPlay: Bool
    public let canPause: Bool
    public let canGoNext: Bool
    public let canGoPrevious: Bool
    public let isPlaying: Bool
    public let technicalLine: String
    /// O modo escolhido, que o botão ao lado do selo mostra e alterna.
    public let outputMode: OutputMode
    public let outputModeLabel: String
    public let outputModeHelp: String
}

/// "hog ativo" com o device seguro no exclusivo; "compartilhado" com a faixa em uso no
/// compartilhado, que nunca se declara bit-perfect (ADR 0003 do core).
private func seal(snapshot: Snapshot) -> String? {
    if snapshot.hogHeld { return "hog ativo" }
    // Em Finished o device continua retido, e é quando "por que o Mac segue mudo" mais
    // surpreende; pausado sem device, a faixa ainda está em uso.
    let emUso = [.playing, .paused, .finished].contains(snapshot.state)
    if snapshot.outputMode == .shared, emUso { return "compartilhado" }
    return nil
}

/// Traduz o estado do engine para o que a tela mostra. É função pura de propósito: a interface
/// consulta dez vezes por segundo, e nenhuma dessas consultas pode depender de hardware para
/// ser testada.
public func displayState(
    snapshot: Snapshot,
    metadata: TrackMetadata?,
    format: TrackFormat?
) -> DisplayState {
    let tocando = snapshot.state == .playing
    let compartilhado = snapshot.outputMode == .shared

    var tecnica = ""
    if let format {
        var partes = [
            qualityDetail(
                sampleRate: format.sampleRate,
                bitDepth: format.bitDepth,
                bitrateKbps: format.bitrateKbps,
                codec: format.codec
            ),
        ]
        if let selo = seal(snapshot: snapshot) { partes.append(selo) }
        if snapshot.underruns > 0 { partes.append("\(snapshot.underruns) underruns") }
        tecnica = partes.joined(separator: " · ")
    }

    return DisplayState(
        title: metadata?.title ?? "nenhuma faixa carregada",
        artist: metadata?.artist ?? "",
        album: metadata?.album ?? "",
        artwork: metadata?.artwork,
        canPlay: [.loaded, .paused, .finished].contains(snapshot.state),
        canPause: tocando,
        canGoNext: snapshot.currentIndex.map { $0 + 1 < snapshot.queueLen } ?? false,
        canGoPrevious: snapshot.currentIndex.map {
            $0 > 0 || snapshot.elapsedSeconds >= 3.0
        } ?? false,
        isPlaying: tocando,
        technicalLine: tecnica,
        outputMode: snapshot.outputMode,
        outputModeLabel: compartilhado ? "Modo compartilhado" : "Modo exclusivo",
        outputModeHelp: compartilhado
            ? "Modo compartilhado: os outros apps tocam junto, e a reprodução nunca é "
                + "bit-perfect. Clique para voltar ao exclusivo."
            : "Modo exclusivo: o player toma o device só para si, bit-perfect. Clique para "
                + "o compartilhado, em que os outros apps tocam junto."
    )
}

/// O relógio da faixa atual: tempo decorrido, duração e a fração tocada.
public struct ClockState: Equatable, Sendable {
    public let elapsed: String
    public let total: String
    public let progress: Double
}

public func clockState(snapshot: Snapshot) -> ClockState {
    let progresso: Double
    if snapshot.totalSeconds > 0 {
        progresso = min(1.0, max(0.0, snapshot.elapsedSeconds / snapshot.totalSeconds))
    } else {
        progresso = 0
    }
    return ClockState(
        elapsed: formatTime(snapshot.elapsedSeconds),
        total: formatTime(snapshot.totalSeconds),
        progress: progresso
    )
}
