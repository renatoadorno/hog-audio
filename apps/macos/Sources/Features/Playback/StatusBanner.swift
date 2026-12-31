import SwiftUI

/// A faixa de erro, acima da fila.
struct StatusBanner: View {
    let message: String

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.circle.fill")
            Text(message).lineLimit(2)
            Spacer()
        }
        .font(.caption)
        .foregroundStyle(.red)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(.red.opacity(0.09), in: RoundedRectangle(cornerRadius: 8))
    }
}
