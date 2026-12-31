import CoreGraphics
import DesignSystem
import Domain
import SwiftUI

/// A coluna da esquerda: a capa, a faixa atual e os controles dela.
struct NowPlayingColumn: View {
    let model: PlayerViewModel
    let cover: CGImage?
    let coverSide: CGFloat

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            // `fit` é a rede de segurança do `controlsHeight` estimado: se os controles
            // ocuparem mais do que o previsto, a capa encolhe em vez de empurrá-los para fora.
            CoverArt(image: cover)
                .aspectRatio(1, contentMode: .fit)
                .frame(maxWidth: coverSide, maxHeight: coverSide)
            trackInfo
            ClockView(model: model)
            TransportControls(model: model)
            VolumeControl(model: model)
            HStack(spacing: PlayerLayout.technicalLineSpacing) {
                if !model.display.technicalLine.isEmpty {
                    Text(model.display.technicalLine)
                        .font(.caption2.monospaced())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .minimumScaleFactor(PlayerLayout.technicalLineMinScale)
                }
                outputModeButton
            }
        }
    }

    private var trackInfo: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(model.display.title)
                .font(.system(.title2, design: .rounded, weight: .bold))
                .lineLimit(1)
                .help(model.display.title)
            if !model.display.artist.isEmpty {
                Text(model.display.artist)
                    .font(.headline)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            if !model.display.album.isEmpty {
                Text(model.display.album)
                    .font(.subheadline)
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
            }
        }
    }

    /// Ao lado do selo: mostra o modo escolhido e alterna entre os dois.
    private var outputModeButton: some View {
        Button(action: model.toggleOutputMode) {
            Image(systemName: model.display.outputMode == .shared ? "lock.open" : "lock.fill")
                .font(.caption2)
        }
        .buttonStyle(.borderless)
        .foregroundStyle(.secondary)
        .help(model.display.outputModeHelp)
        .accessibilityLabel(model.display.outputModeLabel)
    }
}

/// Lê só `model.clock`: é o único trecho da tela que muda a cada tique enquanto toca.
private struct ClockView: View {
    let model: PlayerViewModel

    var body: some View {
        let clock = model.clock
        VStack(spacing: 4) {
            ProgressView(value: clock.progress)
                .progressViewStyle(.linear)
            HStack {
                Text(clock.elapsed)
                Spacer()
                Text(clock.total)
            }
            .font(.caption.monospacedDigit())
            .foregroundStyle(.secondary)
        }
    }
}
