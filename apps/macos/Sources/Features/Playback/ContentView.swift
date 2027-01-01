import AppKit
import DesignSystem
public import Domain
public import Foundation
public import SwiftUI
import UniformTypeIdentifiers

/// Monta as regiões da tela e recebe os arquivos, pelo painel ou arrastados.
///
/// A tela lê o `PlayerViewModel` por `@Observable`: cada body é recalculado só quando muda
/// algo que ele leu. Por isso o relógio, o volume e a fila são structs próprias — o que muda a
/// cada tique ou a cada quadro de arrasto não recalcula a coluna inteira.
public struct ContentView: View {
    private let model: PlayerViewModel
    private let decodeArtwork: @Sendable (Data) -> Artwork?
    @State private var dropError: String?
    @State private var isDropTarget = false
    @State private var artwork: Artwork?

    private let accent = Color.hogAccent

    /// `decodeArtwork` roda fora da main actor, uma vez por faixa.
    public init(model: PlayerViewModel, decodeArtwork: @escaping @Sendable (Data) -> Artwork?) {
        self.model = model
        self.decodeArtwork = decodeArtwork
    }

    public var body: some View {
        ZStack {
            ArtworkBackdrop(image: artwork?.backdrop)

            GeometryReader { proxy in
                let coverSide = PlayerLayout.coverSide(in: proxy.size)
                HStack(alignment: .top, spacing: PlayerLayout.columnSpacing) {
                    NowPlayingColumn(model: model, cover: artwork?.cover, coverSide: coverSide)
                        .frame(width: coverSide)
                        .frame(maxHeight: .infinity, alignment: .top)
                    VStack(spacing: 12) {
                        if let message = model.errorMessage ?? dropError {
                            StatusBanner(message: message)
                        }
                        QueuePanel(model: model, isPlaying: model.display.isPlaying)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                }
                .padding(PlayerLayout.padding)
            }
        }
        .frame(minWidth: PlayerLayout.minWindow.width, minHeight: PlayerLayout.minWindow.height)
        .tint(accent)
        .toolbarBackground(.hidden, for: .windowToolbar)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button(action: chooseFile) {
                    Label("Abrir", systemImage: "plus")
                        .labelStyle(.titleAndIcon)
                        .padding(.horizontal, 8)
                }
                .keyboardShortcut("o")
                .help("Abrir arquivos ou pastas")
            }
        }
        .overlay {
            RoundedRectangle(cornerRadius: 12)
                .stroke(accent.opacity(isDropTarget ? 0.9 : 0), lineWidth: 3)
                .padding(8)
        }
        .onDrop(of: [.fileURL], isTargeted: $isDropTarget, perform: handleDrop)
        .task(id: model.display.artwork) {
            let data = model.display.artwork
            let decoded = await Task.detached { [decodeArtwork] in data.flatMap(decodeArtwork) }
                .value
            // Uma troca rápida de faixa cancela esta task; a capa que chegou atrasada não vale.
            guard !Task.isCancelled else { return }
            artwork = decoded
        }
        .animation(.easeOut(duration: 0.18), value: isDropTarget)
    }

    private func chooseFile() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = true
        panel.allowedContentTypes = [.audio]
        if panel.runModal() == .OK {
            // Sem isto, um erro de drop anterior fica preso na tela mesmo depois de um
            // arquivo válido carregar com sucesso pelo painel.
            dropError = nil
            model.add(urls: panel.urls)
        }
    }

    private func handleDrop(_ providers: [NSItemProvider]) -> Bool {
        guard !providers.isEmpty else { return false }
        let collector = DropCollector(count: providers.count)
        for provider in providers {
            _ = provider.loadObject(ofClass: URL.self) { url, error in
                let failureReason = error.map(String.init(describing:))
                guard let result = collector.finish(url: url, failure: failureReason) else {
                    return
                }
                Task { @MainActor in
                    guard !result.urls.isEmpty else {
                        dropError = result.failure ?? "não foi possível ler os itens arrastados"
                        return
                    }
                    dropError = nil
                    model.add(urls: result.urls)
                }
            }
        }
        return true
    }
}
