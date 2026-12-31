public import CoreGraphics

/// A capa decodificada e o fundo já borrado, prontos para a tela desenhar.
public struct Artwork: Sendable {
    public let cover: CGImage
    public let backdrop: CGImage?

    public init(cover: CGImage, backdrop: CGImage?) {
        self.cover = cover
        self.backdrop = backdrop
    }
}
