import Foundation
import Testing
@testable import GoatMobileiOSCore

/// One JSON document under goat.preferences with RN field names (mobile-preferences.ts:35,126-189).
@MainActor
@Suite("Settings preferences document")
struct SettingsPreferencesTests {
    private func storedObject(_ storage: MemoryPreferenceStorage) throws -> [String: Any] {
        let data = try #require(storage.data)
        return try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    @Test func emptyStorageResolvesToRNDefaults() {
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        let document = preferences.document
        #expect(document.resolvedLanguage == "system")
        #expect(document.resolvedComposerEnterBehavior == .send)
        #expect(document.resolvedFollowUpBehavior == .steer)
        #expect(document.resolvedProjectGroupingMode == .repository)
        #expect(document.resolvedUseLastProjectForNewThreads)
        #expect(!document.resolvedShowGoatBotThreads)
        #expect(document.resolvedWorkingShelfEnabled)
        #expect(document.resolvedGoatBotLocalAlerts)
        #expect(!document.resolvedOnboardingChecklistDismissed)
    }

    @Test func updatesPersistForTheNextLaunch() {
        let storage = MemoryPreferenceStorage()
        SettingsPreferences(storage: storage).update { $0.followUpBehavior = .queue; $0.language = "ko" }
        let reopened = SettingsPreferences(storage: storage).document
        #expect(reopened.followUpBehavior == .queue)
        #expect(reopened.language == "ko")
    }

    @Test func storedJSONUsesRNKeysAndValues() throws {
        let storage = MemoryPreferenceStorage()
        SettingsPreferences(storage: storage).update { $0.projectGroupingMode = .repositoryPath; $0.composerEnterBehavior = .newline }
        let object = try storedObject(storage)
        #expect(object["projectGroupingMode"] as? String == "repository_path")
        #expect(object["composerEnterBehavior"] as? String == "newline")
    }

    @Test func unknownKeysWrittenByOtherFeaturesSurviveAnUpdate() throws {
        let storage = MemoryPreferenceStorage()
        storage.data = Data(#"{"threadListSort":"recent","language":"ja"}"#.utf8)
        let preferences = SettingsPreferences(storage: storage)
        #expect(preferences.document.language == "ja")
        preferences.update { $0.showGoatBotThreads = true }
        let object = try storedObject(storage)
        #expect(object["threadListSort"] as? String == "recent")
        #expect(object["showGoatBotThreads"] as? Bool == true)
        #expect(object["language"] as? String == "ja")
    }

    @Test func clearingAFieldRemovesItsKey() throws {
        let storage = MemoryPreferenceStorage()
        let preferences = SettingsPreferences(storage: storage)
        preferences.update { $0.language = "fr" }
        preferences.update { $0.language = nil }
        let object = try storedObject(storage)
        #expect(object["language"] == nil)
    }

    @Test func corruptStorageLoadsDefaultsAndTheNextWriteIsValidJSON() throws {
        let storage = MemoryPreferenceStorage()
        storage.data = Data("{not json".utf8)
        let preferences = SettingsPreferences(storage: storage)
        #expect(preferences.document == SettingsPreferenceDocument())
        preferences.update { $0.goatBotLocalAlerts = false }
        let object = try storedObject(storage)
        #expect(object["goatBotLocalAlerts"] as? Bool == false)
    }

    @Test func userDefaultsStorageReadsAndWritesTheGoatPreferencesKey() throws {
        let suite = "goat.settings.tests.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let storage = UserDefaultsPreferenceStorage(defaults: defaults)
        SettingsPreferences(storage: storage).update { $0.workingShelfEnabled = false }
        #expect(defaults.data(forKey: "goat.preferences") != nil)
        #expect(SettingsPreferences(storage: UserDefaultsPreferenceStorage(defaults: defaults)).document.workingShelfEnabled == false)
    }
}
