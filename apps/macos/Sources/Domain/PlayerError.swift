/// O que o player recusou, com o texto que o core escreveu.
public enum PlayerError: Error, Equatable {
    /// O problema é do arquivo.
    case load(message: String)
    /// O device recusou ou não respondeu.
    case device(message: String)
    /// O pedido não faz sentido no estado atual.
    case state(message: String)

    public var message: String {
        switch self {
        case .load(let message), .device(let message), .state(let message): message
        }
    }
}

extension PlayerError: CustomStringConvertible {
    /// A tela mostra o erro de um comando por aqui, com o nome do caso como o core o escreve.
    public var description: String {
        let name =
            switch self {
            case .load: "Load"
            case .device: "Device"
            case .state: "State"
            }
        return "\(name)(message: \(String(reflecting: message)))"
    }
}
