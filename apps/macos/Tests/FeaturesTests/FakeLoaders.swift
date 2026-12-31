import Domain
import Foundation

@testable import HogAudioKit

/// As leituras do disco, sem disco. O título é o nome do arquivo, como na faixa sem tags.
private func fakeTitle(_ path: String) -> String {
    URL(fileURLWithPath: path).deletingPathExtension().lastPathComponent
}

private func fakeEntry(path: String) async -> QueueEntryInfo {
    QueueEntryInfo(
        title: fakeTitle(path), artist: nil, album: nil, quality: nil, qualityDetail: nil,
        duration: nil, thumbnail: nil, problem: nil
    )
}

private func fakeMetadata(from url: URL) async -> TrackMetadata {
    TrackMetadata(title: fakeTitle(url.path), artist: nil, album: nil, artwork: nil)
}

extension PlayerViewModel {
    /// O teste só entrega o dublê do que ele observa.
    convenience init(
        player: FakePlayer,
        outputModePreference: OutputModePreference = .inMemory(),
        loadEntry: (@Sendable (String) async -> QueueEntryInfo)? = nil,
        metadataLoader: (@Sendable (URL) async -> TrackMetadata)? = nil,
        audioFiles: @escaping @Sendable ([URL]) -> [URL] = { $0 }
    ) {
        self.init(
            player: player,
            outputModePreference: outputModePreference,
            loadEntry: loadEntry ?? fakeEntry(path:),
            metadataLoader: metadataLoader ?? fakeMetadata(from:),
            findAudioFiles: audioFiles
        )
    }
}
