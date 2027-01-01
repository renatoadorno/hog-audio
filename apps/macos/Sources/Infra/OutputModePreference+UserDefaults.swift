public import Domain
public import Foundation

extension OutputModePreference {
    public static func userDefaults(
        _ defaults: UserDefaults = .standard,
        key: String = "outputMode"
    ) -> OutputModePreference {
        OutputModePreference(
            load: { defaults.string(forKey: key) == "shared" ? .shared : .exclusive },
            save: { defaults.set($0 == .shared ? "shared" : "exclusive", forKey: key) }
        )
    }
}
