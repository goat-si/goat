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
}
