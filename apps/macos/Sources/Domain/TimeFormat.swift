import Foundation

/// Relógio da faixa. Valores inválidos — negativos, NaN, infinito — viram `0:00` em vez de
/// texto quebrado na tela: `totalSeconds` chega zerado antes de qualquer carga, e uma taxa de
/// amostragem zerada produz NaN.
public func formatTime(_ seconds: Double) -> String {
    guard seconds.isFinite, seconds > 0 else { return "0:00" }
    let total = Int(seconds.rounded(.down))
    let hours = total / 3600
    let minutes = (total % 3600) / 60
    let remainingSeconds = total % 60
    if hours > 0 {
        return unsafe String(format: "%ld:%02ld:%02ld", hours, minutes, remainingSeconds)
    }
    return unsafe String(format: "%ld:%02ld", minutes, remainingSeconds)
}
