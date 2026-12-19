import Foundation
import Testing
@testable import GoatMobileiOSCore

// RN packages/client-runtime/src/goat2/memoryMethods.ts:82-110.
@Suite("Settings Memory settings models")
struct SettingsMemorySettingsModelsTests {
    @Test func decodesPermissionAndHostSettings() throws {
        let json = """
        {"state":"no_permission","settings":{"memoryEnabled":true,"episodicRetention":"90d",
        "dreamEnabled":false,"dreamRequireL1Approval":true,"dreamAuthorizedProviders":["codex"]}}
        """
        let state = try JSONDecoder().decode(GoatCoreMemorySettingsState.self, from: Data(json.utf8))
        #expect(state.state == "no_permission")
        #expect(state.settings.dreamAuthorizedProviders == ["codex"])
        #expect(!state.settings.dreamEnabled)
    }

    @Test func patchSendsOnlyRequestedFields() throws {
        let patch = GoatCoreMemorySettingsPatch(memoryEnabled: false, memoryDreamAuthorizedProviders: [])
        let object = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(patch)) as? [String: Any])
        #expect(Set(object.keys) == ["memoryEnabled", "memoryDreamAuthorizedProviders"])
        #expect(object["memoryEnabled"] as? Bool == false)
        #expect((object["memoryDreamAuthorizedProviders"] as? [String]) == [])
    }

    @Test func unknownSettingsAccessStateIsRejected() throws {
        let json = #"{"state":"unknown","settings":{"memoryEnabled":true,"episodicRetention":"90d","dreamEnabled":false,"dreamRequireL1Approval":true,"dreamAuthorizedProviders":[]}}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreMemorySettingsState.self, from: Data(json.utf8)) }
        let valid = try JSONDecoder().decode(GoatCoreMemorySettingsState.self, from: Data(json.replacingOccurrences(of: "unknown", with: "writable").utf8))
        let invalid = GoatCoreMemorySettingsState(state: "unknown", settings: valid.settings)
        #expect(throws: EncodingError.self) { try JSONEncoder().encode(invalid) }
    }

    @Test func unknownRetentionIsRejectedOnTheWire() throws {
        let json = #"{"memoryEnabled":true,"episodicRetention":"unknown","dreamEnabled":false,"dreamRequireL1Approval":true,"dreamAuthorizedProviders":[]}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreMemorySettings.self, from: Data(json.utf8)) }
        let invalid = GoatCoreMemorySettings(memoryEnabled: true, episodicRetention: "unknown", dreamEnabled: false,
            dreamRequireL1Approval: true, dreamAuthorizedProviders: [])
        #expect(throws: EncodingError.self) { try JSONEncoder().encode(invalid) }
    }

    @Test func invalidRetentionPatchIsRejectedOnTheWire() {
        let invalid = GoatCoreMemorySettingsPatch(memoryEpisodicRetention: "unknown")
        #expect(throws: EncodingError.self) { try JSONEncoder().encode(invalid) }
    }

    @Test func nullSettingsPatchIsRejectedOnTheWire() {
        let json = #"{"memoryEnabled":null}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreMemorySettingsPatch.self, from: Data(json.utf8)) }
    }
}
