import DesignSystem
import SwiftUI

/// O slider publica um valor por quadro de arrasto: só esta struct lê o volume e o mudo do model.
struct VolumeControl: View {
    let model: PlayerViewModel

    var body: some View {
        HStack(spacing: 8) {
            Image(
                systemName: model.muted || model.volume < 0.01
                    ? "speaker.slash.fill" : "speaker.wave.2.fill"
            )
            .foregroundStyle(Color.hogAccent)
            .frame(width: 20)
            .help(model.muted ? "O device está no mudo" : "")
            Slider(
                value: Binding(
                    get: { model.volume },
                    set: { model.applyVolume($0) }
                ), in: 0...1, onEditingChanged: model.setVolumeEditing
            )
            .disabled(!model.hasVolume)
            .help(model.volumeHelp)
            Text(model.volumeText)
                .font(.caption.monospacedDigit().weight(.semibold))
                .foregroundStyle(.secondary)
                .frame(width: 40, alignment: .trailing)
        }
    }
}
