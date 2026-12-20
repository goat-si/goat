import Testing
@testable import GoatMobileiOSCore

/// RN provider-accounts-selection.ts:69-75 and contracts/src/model.ts:214-225.
@Suite("Provider setup labels")
struct SettingsProviderSetupLabelTests {
    @Test func driverTakesPrecedenceAndUsesKnownDisplayName() {
        #expect(SettingsProviderAccountsSelection.label(driver: "claudeAgent", instanceID: "work") == "Claude")
        #expect(SettingsProviderAccountsSelection.label(driver: "custom", instanceID: "work") == "custom")
        #expect(SettingsProviderAccountsSelection.label(driver: nil, instanceID: "work") == "work")
    }
}
