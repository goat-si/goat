#if DEBUG
import Testing
@testable import GoatMobileiOSCore

/// P16M-01. In the preview demo, confirming Sign out or Unbind mesh must change the account the way the host does
/// (RN goat2AccountClient.ts: logout returns a signed-out status, unbind an unbound one), so a device walk sees it land.
@MainActor
@Suite("Settings account preview demo")
struct SettingsAccountPreviewDemoTests {
    @Test func signOutLeavesTheDemoAccountSignedOut() async throws {
        let service = SettingsAccountPreviewFixtures.demoService()
        let after = try await service.logout(machineID: "studio")
        #expect(!after.authenticated)
        #expect(after.account == nil)
        #expect(try await service.loadStatus(machineID: "studio").authenticated == false)
    }

    @Test func unbindLeavesTheDemoAccountSignedInButUnbound() async throws {
        let service = SettingsAccountPreviewFixtures.demoService()
        let after = try await service.unbind(machineID: "studio")
        #expect(after.authenticated)
        #expect(!after.meshBound)
        #expect(try await service.loadStatus(machineID: "studio").meshBound == false)
    }
}
#endif
