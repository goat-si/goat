import Testing
@testable import GoatMobileiOSCore

/// Setup checklist per packages/goat2-client/src/onboarding/checklist.ts:60-102 and MobileSetupChecklistSection.tsx.
@Suite("Settings setup checklist")
struct SettingsChecklistTests {
    private func input(
        paired: Int = 0, online: Int = 0, errored: Bool = false,
        permission: SettingsNotificationPermission = .undetermined, alerts: Bool? = nil,
        dismissed: Bool = false, computerUse: SettingsComputerUseStatus? = nil, liveMachineID: String? = nil
    ) -> SettingsChecklistInput {
        SettingsChecklistInput(
            pairedCount: paired, onlineCount: online, hasErroredMachine: errored,
            notificationPermission: permission, goatBotLocalAlerts: alerts, dismissed: dismissed,
            computerUse: computerUse, liveMachineID: liveMachineID
        )
    }

    @Test func goat2OrderDropsAccountProvidersAndUnknownComputerUse() {
        let checklist = SettingsChecklistModel.derive(input())
        #expect(checklist.items.map(\.step) == [.pairMachine, .verifyConnection, .notifications])
        #expect(checklist.items.map(\.title) == ["Pair a computer", "Verify live connection", "Enable notifications"])
        #expect(checklist.progressText == "0 of 3 complete")
        #expect(!checklist.collapsed)
    }

    @Test func computerUseOnlyWhenTheHostReportsASupportedPlatform() {
        #expect(SettingsChecklistModel.derive(input(computerUse: SettingsComputerUseStatus(platformSupported: false, ready: false))).items.count == 3)
        let ready = SettingsChecklistModel.derive(input(computerUse: SettingsComputerUseStatus(platformSupported: true, ready: true), liveMachineID: "m1"))
        #expect(ready.items.last?.step == .computerUse)
        #expect(ready.items.last?.status == .done)
        #expect(ready.items.last?.request == SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": "m1"]))
    }

    @Test func notificationsAreDoneOnlyWithPermissionAndAlertsOn() {
        func status(_ permission: SettingsNotificationPermission, _ alerts: Bool?) -> SettingsChecklistStatus? {
            SettingsChecklistModel.derive(input(permission: permission, alerts: alerts)).items.first { $0.step == .notifications }?.status
        }
        #expect(status(.enabled, nil) == .done)
        #expect(status(.enabled, true) == .done)
        #expect(status(.enabled, false) == .pending)
        #expect(status(.disabled, nil) == .skipped)
        #expect(status(.undetermined, nil) == .pending)
    }

    @Test func pairedButUnreachableWithAnErrorNeedsAttention() {
        let checklist = SettingsChecklistModel.derive(input(paired: 1, online: 0, errored: true))
        #expect(checklist.items[0].status == .done)
        #expect(checklist.items[1].status == .attention)
        #expect(checklist.items[1].statusLabel == "Needs attention")
        #expect(checklist.items[1].symbol == "exclamationmark.circle")
    }

    @Test func collapsesWhenDismissedOrEverythingIsDone() {
        #expect(SettingsChecklistModel.derive(input(dismissed: true)).collapsed)
        let done = SettingsChecklistModel.derive(input(paired: 1, online: 1, permission: .enabled))
        #expect(done.allDone)
        #expect(done.collapsed)
        #expect(done.progressText == "All setup steps complete")
    }

    @Test func stepsOpenTheirRNDestinations() {
        let items = SettingsChecklistModel.derive(input()).items
        #expect(items[0].request == SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "hub"]))
        #expect(items[1].request == SettingsRouteRequest(.settingsEnvironments))
        #expect(items[2].request == SettingsRouteRequest(.settingsNotifications))
    }
}
