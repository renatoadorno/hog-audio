import CoreGraphics
import CoreImage
public import Domain
public import Foundation

/// Chame uma vez por faixa e fora da main thread: decodificar uma capa grande e borrar leva dezenas de
/// milissegundos.
public func decodeArtwork(from data: Data) -> Artwork? {
    // A coluna tem no máximo 560 pt (1120 px em Retina); uma capa embutida de 3000 px
    // decodificada inteira ocuparia 36 MB para ser desenhada a um terço do tamanho.
    guard let cover = makeThumbnail(from: data, maxPixelSize: 1200) else { return nil }
    return Artwork(cover: cover, backdrop: blurredBackdrop(from: data))
}

/// O fundo não precisa de detalhe: reduzir antes de borrar deixa o blur barato, e a
/// ampliação na tela só suaviza mais.
private func blurredBackdrop(from data: Data) -> CGImage? {
    guard let small = makeThumbnail(from: data, maxPixelSize: 160) else { return nil }
    let input = CIImage(cgImage: small)
    let blurred = input.clampedToExtent()
        .applyingGaussianBlur(sigma: 10)
        .cropped(to: input.extent)
    return CIContext().createCGImage(blurred, from: input.extent)
}
