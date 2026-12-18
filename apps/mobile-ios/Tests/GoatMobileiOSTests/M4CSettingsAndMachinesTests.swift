import Foundation
import XCTest
@testable import GoatMobileiOSCore

private struct M4CStubBiometricAuthorizer: BiometricApprovalAuthorizer {
    let outcome: BiometricAuthorizationOutcome
    func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome { outcome }
}

final class M4CSettingsAndMachinesTests: XCTestCase {
    @MainActor
    func testSettingsSupportsAppearanceNotificationPrivacySecurityTogglesAndSignOutReverseFlow() async {
        let service = PreviewSettingsService()
        let vm = SettingsViewModel(
            service: service,
            biometricAuthorizer: M4CStubBiometricAuthorizer(outcome: .authorized)
        )

        await vm.load()
        XCTAssertEqual(vm.snapshot?.appearance, .system)
        XCTAssertEqual(vm.snapshot?.notificationPrivacy, .safeGeneric)
        XCTAssertEqual(vm.snapshot?.showAgentCursor, true)
        XCTAssertEqual(vm.snapshot?.requireBiometricLock, true)
        XCTAssertEqual(vm.snapshot?.protectedAppCount, 3)

        // Appearance System -> Dark -> Light -> System
        await vm.updateAppearance(.dark)
        XCTAssertEqual(vm.snapshot?.appearance, .dark)
        await vm.updateAppearance(.light)
        XCTAssertEqual(vm.snapshot?.appearance, .light)

        // Notification prefs + reverse states
        await vm.updateNotificationPrivacy(.senderAndTitle)
        XCTAssertEqual(vm.snapshot?.notificationPrivacy, .senderAndTitle)
        await vm.setPushNotificationsEnabled(false)
        XCTAssertEqual(vm.snapshot?.pushNotificationsEnabled, false)
        await vm.setPushNotificationsEnabled(true)
        XCTAssertEqual(vm.snapshot?.pushNotificationsEnabled, true)
        await vm.setQuietHoursEnabled(true)
        XCTAssertEqual(vm.snapshot?.quietHoursEnabled, true)

        // showAgentCursor + protected app toggle reverse states
        await vm.setShowAgentCursor(false)
        XCTAssertEqual(vm.snapshot?.showAgentCursor, false)
        await vm.setShowAgentCursor(true)
        XCTAssertEqual(vm.snapshot?.showAgentCursor, true)

        await vm.toggleProtectedApp(appID: "app-messages")
        XCTAssertEqual(vm.snapshot?.protectedAppCount, 4)
        await vm.toggleProtectedApp(appID: "app-messages")
        XCTAssertEqual(vm.snapshot?.protectedAppCount, 3)

        // Biometric lock toggle succeeds when biometric authorizer authorizes
        await vm.setRequireBiometricLock(false)
        XCTAssertEqual(vm.snapshot?.requireBiometricLock, false)
        await vm.setRequireBiometricLock(true)
        XCTAssertEqual(vm.snapshot?.requireBiometricLock, true)

        // Sign out requires explicit confirmation, survives SwiftUI dialog dismissal race,
        // and supports Sign Back In reverse state
        vm.requestSignOutConfirmation()
        let capturedSignOut = try! XCTUnwrap(vm.pendingConfirmation)
        vm.cancelConfirmation()
        XCTAssertNil(vm.pendingConfirmation)
        XCTAssertEqual(vm.snapshot?.account.isSignedIn, true)

        // Simulate SwiftUI dismissing dialog (calling cancelConfirmation) before Task invokes confirmSignOut(captured)
        await vm.confirmSignOut(capturedSignOut)
        XCTAssertEqual(vm.snapshot?.account.isSignedIn, false)
        XCTAssertNil(vm.pendingConfirmation)

        await vm.signBackIn()
        XCTAssertEqual(vm.snapshot?.account.isSignedIn, true)
    }

    @MainActor
    func testSettingsBiometricLockFailsClosedWhenUnavailableOrDenied() async {
        let service = PreviewSettingsService()
        let vm = SettingsViewModel(
            service: service,
            biometricAuthorizer: FailClosedBiometricAuthorizer()
        )
        await vm.load()
        XCTAssertEqual(vm.snapshot?.requireBiometricLock, true)

        await vm.setRequireBiometricLock(false)
        XCTAssertEqual(vm.snapshot?.requireBiometricLock, true)
        XCTAssertNotNil(vm.actionErrorMessage)
        XCTAssertTrue(vm.actionErrorMessage?.contains("blocked") == true)
    }

    @MainActor
    func testMachinesSupportsFiltersSelectSetHomeReconnectForgetConfirmationAndReAddReverseState() async {
        let service = PreviewMachinesService()
        let vm = MachinesViewModel(service: service)

        await vm.load()
        XCTAssertEqual(vm.snapshot?.hosts.count, 4)
        XCTAssertEqual(vm.snapshot?.onlineCount, 2)
        XCTAssertEqual(vm.snapshot?.homeHost?.id, "host-mac-studio")
        XCTAssertEqual(vm.snapshot?.selectedHost?.id, "host-mac-studio")

        // Route & status filters
        vm.filter = .online
        XCTAssertEqual(vm.filteredHosts.map(\.id), ["host-mac-studio", "host-cc-05"])
        vm.filter = .relay
        XCTAssertEqual(vm.filteredHosts.map(\.id), ["host-gpu-relay"])
        vm.searchQuery = "cc-linux"
        vm.filter = .all
        XCTAssertEqual(vm.filteredHosts.map(\.id), ["host-cc-05"])
        vm.resetFilters()
        XCTAssertEqual(vm.filteredHosts.count, 4)

        // Select + Set Home
        await vm.selectMachine(id: "host-cc-05")
        XCTAssertEqual(vm.snapshot?.selectedHost?.id, "host-cc-05")
        await vm.setHomeMachine(id: "host-cc-05")
        XCTAssertEqual(vm.snapshot?.homeHost?.id, "host-cc-05")

        // Reconnect offline host
        await vm.reconnectMachine(id: "host-mbp-travel")
        let reconnected = vm.snapshot?.hosts.first(where: { $0.id == "host-mbp-travel" })
        XCTAssertEqual(reconnected?.status, .online)
        XCTAssertNotNil(reconnected?.latencyMillis)

        // Forget requires confirmation, survives SwiftUI dialog dismissal race,
        // and reassigns Home when forgetting Home host
        let homeHost = try! XCTUnwrap(vm.snapshot?.homeHost)
        vm.requestForgetConfirmation(host: homeHost)
        let capturedForget = try! XCTUnwrap(vm.pendingConfirmation)
        vm.cancelConfirmation()
        await vm.confirmForgetMachine(capturedForget)
        XCTAssertEqual(vm.snapshot?.hosts.count, 3)
        XCTAssertEqual(vm.snapshot?.forgottenHosts.map(\.id), ["host-cc-05"])
        XCTAssertNotEqual(vm.snapshot?.homeHost?.id, "host-cc-05")
        XCTAssertNotNil(vm.snapshot?.homeHost)

        // Reverse state: Re-add forgotten host
        await vm.reAddMachine(id: "host-cc-05")
        XCTAssertEqual(vm.snapshot?.hosts.count, 4)
        XCTAssertTrue(vm.snapshot?.forgottenHosts.isEmpty == true)
        XCTAssertEqual(
            vm.snapshot?.hosts.first(where: { $0.id == "host-cc-05" })?.status,
            .online
        )
    }
}
