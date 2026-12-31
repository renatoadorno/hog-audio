public import CoreGraphics

/// O que uma linha da fila mostra. Chega depois que a faixa entra na fila; até lá a linha usa
/// o nome do arquivo.
public struct QueueEntryInfo: Equatable, Sendable {
    public let title: String
    public let artist: String?
    public let album: String?
    public let quality: String?
    public let qualityDetail: String?
    public let duration: String?
    public let thumbnail: CGImage?
    public let problem: String?

    public init(
        title: String,
        artist: String?,
        album: String?,
        quality: String?,
        qualityDetail: String?,
        duration: String?,
        thumbnail: CGImage?,
        problem: String?
    ) {
        self.title = title
        self.artist = artist
        self.album = album
        self.quality = quality
        self.qualityDetail = qualityDetail
        self.duration = duration
        self.thumbnail = thumbnail
        self.problem = problem
    }

    public var subtitle: String {
        [artist, album].compactMap { $0 }.joined(separator: " — ")
    }
}

/// O resultado da sondagem do formato, já em tipo `Sendable` para atravessar de volta da
/// thread onde a chamada bloqueante ao Rust rodou.
public enum ProbeOutcome: Sendable {
    case probed(TrackProbe)
    case failed(String)
}

public func queueEntryInfo(
    metadata: TrackMetadata,
    probe: ProbeOutcome,
    thumbnail: CGImage?
) -> QueueEntryInfo {
    switch probe {
    case .probed(let format):
        return QueueEntryInfo(
            title: metadata.title,
            artist: metadata.artist,
            album: metadata.album,
            quality: compactQuality(
                sampleRate: format.sampleRate,
                bitDepth: format.bitDepth,
                bitrateKbps: format.bitrateKbps,
                codec: format.codec
            ),
            qualityDetail: qualityDetail(
                sampleRate: format.sampleRate,
                bitDepth: format.bitDepth,
                bitrateKbps: format.bitrateKbps,
                codec: format.codec
            ),
            duration: formatTime(format.totalSeconds),
            thumbnail: thumbnail,
            problem: nil
        )
    case .failed(let reason):
        return QueueEntryInfo(
            title: metadata.title,
            artist: metadata.artist,
            album: metadata.album,
            quality: nil,
            qualityDetail: nil,
            duration: nil,
            thumbnail: thumbnail,
            problem: reason
        )
    }
}
