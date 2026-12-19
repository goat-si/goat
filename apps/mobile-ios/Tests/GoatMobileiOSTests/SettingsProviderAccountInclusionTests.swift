import Testing
@testable import GoatMobileiOSCore

/// RN CodexHomeRouteStatus.tsx:45-60; its logic tests enumerate Home adapters.
@Suite("Provider account inclusion")
struct SettingsProviderAccountInclusionTests {
    @Test func homeAdaptersRemainVisibleWithoutInAppSignIn() {
        for driver in ["codex", "claudeAgent", "opencode", "pi"] {
            #expect(SettingsProviderAccountInclusion.includes(driver: driver, installed: false, canAuthenticate: false))
        }
        #expect(!SettingsProviderAccountInclusion.includes(driver: "cursor", installed: false, canAuthenticate: false))
    }
    @Test func installedRegistryAgentsCanSignIn() {
        #expect(SettingsProviderAccountInclusion.signsInHere(driver: "acpRegistry", installed: true, canAuthenticate: false))
        #expect(!SettingsProviderAccountInclusion.signsInHere(driver: "acpRegistry", installed: false, canAuthenticate: false))
    }
}
