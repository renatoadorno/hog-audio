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
/// compartilhado (ADR 0005). Diz só como o player usa o device: se o som sai intacto, quem diz é o veredito.
private func seal(snapshot: Snapshot) -> String? {
    if snapshot.hogHeld { return "hog ativo" }
    // Em Finished o device continua retido, e é quando "por que o Mac segue mudo" mais
    // surpreende; pausado sem device, a faixa ainda está em uso.
    let inUse = [.playing, .paused, .finished].contains(snapshot.state)
    if snapshot.outputMode == .shared, inUse { return "compartilhado" }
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
    let isPlaying = snapshot.state == .playing
    let isShared = snapshot.outputMode == .shared

    var technicalLine = ""
    if let format {
        var parts = [
            qualityDetail(
                sampleRate: format.sampleRate,
                bitDepth: format.bitDepth,
                bitrateKbps: format.bitrateKbps,
                codec: format.codec
            )
        ]
        if let modeSeal = seal(snapshot: snapshot) { parts.append(modeSeal) }
        if let verdict = verdictLabel(snapshot: snapshot) { parts.append(verdict) }
        if snapshot.underruns > 0 { parts.append("\(snapshot.underruns) underruns") }
        technicalLine = parts.joined(separator: " · ")
    }

    return DisplayState(
        title: metadata?.title ?? "nenhuma faixa carregada",
        artist: metadata?.artist ?? "",
        album: metadata?.album ?? "",
        artwork: metadata?.artwork,
        canPlay: [.loaded, .paused, .finished].contains(snapshot.state),
        canPause: isPlaying,
        canGoNext: snapshot.currentIndex.map { $0 + 1 < snapshot.queueLen } ?? false,
        canGoPrevious: snapshot.currentIndex.map {
            $0 > 0 || snapshot.elapsedSeconds >= 3.0
        } ?? false,
        isPlaying: isPlaying,
        technicalLine: technicalLine,
        outputMode: snapshot.outputMode,
        outputModeLabel: isShared ? "Modo compartilhado" : "Modo exclusivo",
        outputModeHelp: outputModeHelp(snapshot: snapshot)
    )
}

/// O que o modo faz, o veredito do que sai agora e o que o clique faz.
private func outputModeHelp(snapshot: Snapshot) -> String {
    let isShared = snapshot.outputMode == .shared
    let mode =
        isShared
        ? "Modo compartilhado: os outros apps tocam junto, e o macOS mistura o som."
        : "Modo exclusivo: o player toma o device só para si."
    let click =
        isShared
        ? "Clique para voltar ao exclusivo."
        : "Clique para o compartilhado, em que os outros apps tocam junto."
    return [mode, verdictSentence(snapshot: snapshot), click]
        .compactMap(\.self).joined(separator: " ")
}

/// O relógio da faixa atual: tempo decorrido, duração e a fração tocada.
public struct ClockState: Equatable, Sendable {
    public let elapsed: String
    public let total: String
    public let progress: Double
}

public func clockState(snapshot: Snapshot) -> ClockState {
    let progress: Double
    if snapshot.totalSeconds > 0 {
        progress = min(1.0, max(0.0, snapshot.elapsedSeconds / snapshot.totalSeconds))
    } else {
        progress = 0
    }
    return ClockState(
        elapsed: formatTime(snapshot.elapsedSeconds),
        total: formatTime(snapshot.totalSeconds),
        progress: progress
    )
}
