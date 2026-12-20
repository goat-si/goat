import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Demo data for the keeper's device walks (coordinator item D): one pending connector approval and an account with
/// one web session, only under -goat-preview-demo, so Deny, Approve and Revoke can be tapped on a device.
@MainActor
@Suite("Settings preview demo data")
struct SettingsPreviewDemoTests {
    @Test func demoLaunchSeedsOnePendingConnectorApproval() {
        #expect(PreviewGoatCoreClient.demoConnectorApprovals(arguments: ["app"]).isEmpty)
        let seeded = PreviewGoatCoreClient.demoConnectorApprovals(arguments: ["app", "-goat-preview-demo"])
        #expect(seeded.count == 1)
    }

    @Test func accountPageOpensOnlyWithAnAccountService() {
        func context(_ service: (any SettingsAccountServing)?) -> SettingsPageContext {
            SettingsPageContext(client: PreviewGoatCoreClient(), preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
                                identity: .preview, machines: { [SettingsAccountPreviewFixtures.machine] }, accountService: service)
        }
        #expect(!SettingsPageDestinations.live(context(nil)).canOpen(.settingsAccount))
        #expect(SettingsPageDestinations.live(context(SettingsAccountPreviewFixtures.demoService())).canOpen(.settingsAccount))
    }

    @Test func demoRevokeRemovesTheSession() async throws {
        let service = SettingsAccountPreviewFixtures.demoService()
        let before = try await service.loadWebSessions(machineID: "studio")
        #expect(before.sessions.count == 1)
        _ = try await service.revokeWebSession(machineID: "studio", sessionID: before.sessions[0].id)
        #expect(try await service.loadWebSessions(machineID: "studio").sessions.isEmpty)
    }

    /// A row whose page cannot open is not drawn: the demo registers Account but not Delete account.
    @Test func deleteIsHiddenWhenItsPageCannotOpen() async {
        let model = SettingsAccountViewModel(machine: SettingsAccountPreviewFixtures.machine,
            service: SettingsAccountPreviewFixtures.demoService(), copier: SettingsPasteboardCopier(), onOpen: { _ in },
            canOpen: { $0 != .settingsAccountDelete })
        await model.load()
        #expect(model.showsDanger)
        #expect(!model.showsDelete)
    }
}
