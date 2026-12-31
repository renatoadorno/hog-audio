public import Foundation

/// O que as tags de um arquivo dizem da faixa, com a capa como veio dele.
public struct TrackMetadata: Equatable, Sendable {
    public let title: String
    public let artist: String?
    public let album: String?
    public let artwork: Data?

    public init(title: String, artist: String?, album: String?, artwork: Data?) {
        self.title = title
        self.artist = artist
        self.album = album
        self.artwork = artwork
    }
}
