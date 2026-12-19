import Testing
@testable import GoatMobileiOSCore

/// Route state copy (packages/client-runtime/src/state/providerInstanceDisplay.ts:111-170).
@Suite("Provider Home status")
struct SettingsProviderHomeStatusTests {
    @Test func codexDistinguishesDisconnectedAndUnavailableHome() {
        #expect(SettingsProviderHomeStatus.summary(driver: "codex", modelRoute: "opencodex", state: "not_linked", endpoint: nil, label: nil, reason: nil, machine: "Studio") == "Not linked to Home.")
        #expect(SettingsProviderHomeStatus.summary(driver: "codex", modelRoute: "opencodex", state: "not_running", endpoint: nil, label: nil, reason: nil, machine: "Studio") == "OpenCodex isn't running on Studio.")
        #expect(SettingsProviderHomeStatus.needsSetup(driver: "codex", modelRoute: "opencodex", state: "failed"))
        #expect(!SettingsProviderHomeStatus.needsSetup(driver: "codex", modelRoute: "opencodex", state: "connected"))
    }
}
