import Domain
import Foundation
import Infra
import Testing

@Test func aEscolhaSobreviveEntreSessoesNoUserDefaults() throws {
    let suite = "hog-audio-testes-\(UUID().uuidString)"
    let defaults = try #require(UserDefaults(suiteName: suite))
    defer { defaults.removePersistentDomain(forName: suite) }

    #expect(OutputModePreference.userDefaults(defaults).load() == .exclusive)
    OutputModePreference.userDefaults(defaults).save(.shared)

    #expect(OutputModePreference.userDefaults(defaults).load() == .shared)
}
