import Testing
@testable import GoatMobileiOSCore

/// RN providerInstanceDisplay.ts:12-35.
@Suite("Provider instance display names")
struct SettingsProviderDisplayNameTests {
    @Test func extraInstancesAreHumanizedAndCodexHomeIsNamed() {
        #expect(SettingsProviderAccountsSelection.displayName(driver: "claudeAgent", instanceID: "claudeAgent_work", displayName: nil, modelRoute: nil) == "Claude Agent Work")
        #expect(SettingsProviderAccountsSelection.displayName(driver: "codex", instanceID: "codex", displayName: nil, modelRoute: "opencodex") == "Codex · OpenCodex Home")
        #expect(SettingsProviderAccountsSelection.displayName(driver: "codex", instanceID: "codex_work", displayName: "Work", modelRoute: nil) == "Work")
    }
}
