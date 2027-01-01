import DesignSystem
import SwiftUI

struct TransportControls: View {
    let model: PlayerViewModel

    private let accent = Color.hogAccent

    var body: some View {
        HStack(spacing: 24) {
            transportButton(
                systemName: "backward.fill",
                label: "Faixa anterior",
                enabled: model.display.canGoPrevious,
                action: model.previous
            )
            Button(action: model.toggle) {
                Image(systemName: model.display.isPlaying ? "pause.fill" : "play.fill")
                    .font(.system(size: 24, weight: .bold))
                    .foregroundStyle(.white)
                    .frame(width: 56, height: 56)
                    .background(accent, in: Circle())
                    .shadow(color: accent.opacity(0.35), radius: 12, y: 4)
            }
            .buttonStyle(.plain)
            .disabled(!model.display.canPlay && !model.display.canPause)
            .opacity((model.display.canPlay || model.display.canPause) ? 1 : 0.4)
            .keyboardShortcut(.space, modifiers: [])
            .accessibilityLabel(model.display.isPlaying ? "Pausar" : "Tocar")
            transportButton(
                systemName: "forward.fill",
                label: "Próxima faixa",
                enabled: model.display.canGoNext,
                action: model.next
            )
        }
        .frame(maxWidth: .infinity)
    }

    private func transportButton(
        systemName: String,
        label: String,
        enabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.system(size: 16, weight: .semibold))
                .frame(width: 40, height: 40)
                .background(Color.primary.opacity(0.08), in: Circle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.32)
        .accessibilityLabel(label)
    }
}
