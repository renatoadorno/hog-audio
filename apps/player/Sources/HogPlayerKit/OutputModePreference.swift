import Foundation
import HogAudioBindings

/// Onde a escolha do modo fica entre sessões: o core não guarda o modo (ADR 0003 do core). Sem
/// escolha guardada, vale o exclusivo.
public struct OutputModePreference {
    public let load: () -> OutputMode
    public let save: (OutputMode) -> Void

    public init(load: @escaping () -> OutputMode, save: @escaping (OutputMode) -> Void) {
        self.load = load
        self.save = save
    }

    public static func userDefaults(
        _ defaults: UserDefaults = .standard,
        key: String = "outputMode"
    ) -> OutputModePreference {
        OutputModePreference(
            load: { defaults.string(forKey: key) == "shared" ? .shared : .exclusive },
            save: { defaults.set($0 == .shared ? "shared" : "exclusive", forKey: key) }
        )
    }

    /// Só enquanto o processo vive: é a dos testes, que não podem ler a escolha de quem usa o Mac.
    public static func inMemory(_ initial: OutputMode = .exclusive) -> OutputModePreference {
        let stored = StoredMode(initial)
        return OutputModePreference(load: { stored.mode }, save: { stored.mode = $0 })
    }
}

private final class StoredMode {
    var mode: OutputMode

    init(_ mode: OutputMode) {
        self.mode = mode
    }
}
