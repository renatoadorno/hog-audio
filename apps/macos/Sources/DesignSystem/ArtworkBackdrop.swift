public import CoreGraphics
public import SwiftUI

/// Fundo da janela: a capa da faixa atual, já borrada, sob um véu da cor da janela que mantém
/// o texto legível no modo claro e no escuro. Sem capa, o gradiente discreto de antes.
public struct ArtworkBackdrop: View {
    private let image: CGImage?

    public init(image: CGImage?) {
        self.image = image
    }

    public var body: some View {
        LinearGradient(
            colors: [Color(nsColor: .windowBackgroundColor), Color.hogAccent.opacity(0.055)],
            startPoint: .top,
            endPoint: .bottomTrailing
        )
        .overlay {
            if let image {
                Image(decorative: image, scale: 1)
                    .resizable()
                    .interpolation(.high)
                    .scaledToFill()
                    .overlay(Color(nsColor: .windowBackgroundColor).opacity(0.6))
                    .id(ObjectIdentifier(image))
                    .transition(.opacity)
            }
        }
        .clipped()
        .animation(.easeInOut(duration: 0.4), value: image.map(ObjectIdentifier.init))
        .ignoresSafeArea()
    }
}
