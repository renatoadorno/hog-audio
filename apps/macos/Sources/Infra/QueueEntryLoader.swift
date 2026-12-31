public import Domain
import Foundation

/// 44 pt na tela, em Retina: 88 px, com folga. A lista guarda só isto — a capa embutida
/// inteira tem de 1 a 5 MB, e uma fila de mil faixas não pode segurar mil delas.
private let queueThumbnailPixels = 96

/// Tags e capa pelo AVFoundation, formato pelo mesmo `AudioSource` que o engine usa — o selo
/// mostra o que vai chegar ao DAC, não o que a extensão do arquivo sugere.
public func loadQueueEntry(path: String) async -> QueueEntryInfo {
    let metadata = await loadMetadata(from: URL(fileURLWithPath: path))
    let probe = await Task.detached { () -> ProbeOutcome in
        do {
            return .probed(try probeFormat(path: path))
        } catch let error as PlayerError {
            // Só o texto do core. Interpolar o erro daria `Load(message: "...")`.
            return .failed(error.message)
        } catch {
            return .failed("\(error)")
        }
    }.value
    let thumbnail = metadata.artwork.flatMap {
        makeThumbnail(from: $0, maxPixelSize: queueThumbnailPixels)
    }
    return queueEntryInfo(metadata: metadata, probe: probe, thumbnail: thumbnail)
}
