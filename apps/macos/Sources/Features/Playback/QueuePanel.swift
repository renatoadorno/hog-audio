import DesignSystem
import Domain
import Foundation
import SwiftUI

struct QueuePanel: View {
    let model: PlayerViewModel
    /// Por valor: ler `model.display.isPlaying` aqui assinaria o `display` inteiro, e a fila
    /// seria recalculada a cada troca de título ou de capa.
    let isPlaying: Bool
    @State private var selectedID: UInt64?

    private let accent = Color.hogAccent

    var body: some View {
        VStack(spacing: 8) {
            HStack {
                Text("FILA")
                    .font(.caption.weight(.bold))
                    .foregroundStyle(.secondary)
                Text("\(model.queue.count)")
                    .font(.caption2.monospacedDigit().weight(.bold))
                    .foregroundStyle(accent)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(accent.opacity(0.12), in: Capsule())
                Spacer()
                Button("Limpar", action: model.clearQueue)
                    .buttonStyle(.plain)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(model.queue.isEmpty ? Color.secondary : accent)
                    .disabled(model.queue.isEmpty)
            }
            .padding(.horizontal, 4)
            if model.queue.isEmpty {
                VStack(spacing: 8) {
                    Image(systemName: "music.note.list")
                        .font(.title2)
                        .foregroundStyle(accent.opacity(0.8))
                    Text("Arraste músicas ou uma pasta para começar")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                queue
            }
        }
        .padding(12)
        .frame(maxHeight: .infinity)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
        .onChange(of: model.currentItemID) { _, id in selectedID = id }
    }

    private var queue: some View {
        ScrollViewReader { proxy in
            List(selection: $selectedID) {
                // A identidade é o id da entrada: com o índice, remover uma linha do meio fazia
                // o SwiftUI tratar todas as seguintes como linhas novas.
                ForEach(Array(model.queue.enumerated()), id: \.element.id) { index, item in
                    queueRow(index: index, path: item.path, failure: item.failure)
                        .tag(item.id)
                        .contentShape(Rectangle())
                        .onTapGesture {
                            selectedID = item.id
                            model.selectTrack(id: item.id)
                        }
                }
            }
            .listStyle(.inset)
            .scrollContentBackground(.hidden)
            .frame(maxHeight: .infinity)
            .onDeleteCommand {
                guard let selectedID else { return }
                self.selectedID = nil
                model.removeTrack(id: selectedID)
            }
            // A lista chega inteira de uma vez e abre rolada até o fim, escondendo o início;
            // no auto-avanço, a faixa atual sairia de vista. Levar a rolagem até ela resolve
            // os dois.
            // `scrollTo` casa o valor com o id do `ForEach` pelo tipo: um `Int` aqui não acha
            // a linha `UInt64` e falha calado.
            .onChange(of: model.currentItemID, initial: true) { _, id in
                guard let id else { return }
                proxy.scrollTo(id)
            }
        }
    }

    private func queueRow(index: Int, path: String, failure: String?) -> QueueRow {
        let isCurrent = UInt32(index) == model.currentIndex
        return QueueRow(
            entry: model.entries[path],
            fallbackName: URL(fileURLWithPath: path).deletingPathExtension().lastPathComponent,
            isCurrent: isCurrent,
            // Só a linha atual depende do play/pause: passar o estado a todas faria a fila
            // inteira redesenhar a cada toque no botão.
            isPlaying: isCurrent && isPlaying,
            failure: failure
        )
    }
}
