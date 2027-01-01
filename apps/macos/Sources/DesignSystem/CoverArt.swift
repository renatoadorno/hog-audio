public import CoreGraphics
public import SwiftUI

/// A capa, ou o desenho que fica no lugar dela.
///
/// Struct própria, e não propriedade computada da tela: com a mesma imagem, o SwiftUI pula este body
/// nos ticks do poll.
public struct CoverArt: View {
    private let image: CGImage?

    public init(image: CGImage?) {
        self.image = image
    }

    public var body: some View {
        // `Color.clear` fixa o tamanho proposto; a imagem em `fill` transborda por cima e o
        // recorte devolve o quadrado — sem isso o `fill` inflaria o layout da coluna.
        Color.clear
            .overlay {
                if let image {
                    Image(decorative: image, scale: 2)
                        .resizable()
                        .scaledToFill()
                } else {
                    LinearGradient(
                        colors: [.hogAccent, Color(red: 0.72, green: 0.18, blue: 0.02)],
                        startPoint: .topLeading,
                        endPoint: .bottomTrailing
                    )
                    .overlay {
                        Image(systemName: "waveform")
                            .font(.system(size: 64, weight: .semibold))
                            .foregroundStyle(.white.opacity(0.92))
                    }
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 12))
            .overlay {
                RoundedRectangle(cornerRadius: 12)
                    .stroke(.white.opacity(0.12), lineWidth: 1)
            }
            .shadow(color: .black.opacity(0.3), radius: 24, y: 12)
    }
}
