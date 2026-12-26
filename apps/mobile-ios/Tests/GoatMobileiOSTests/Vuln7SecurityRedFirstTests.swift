import Foundation
import UserNotifications
import XCTest
@testable import GoatMobileiOSCore

/// Red-first C4 regression suite for VULN-7 Group B-iOS (P0-1, P0-2, P1-4, P1-7, P2-8, P2-9).
final class Vuln7SecurityRedFirstTests: XCTestCase {
    private static let iosRoot = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()

    // MARK: - P0-1: Sealed-push unsealed fail-open / downgrade

    func testP0_1_UnsealedUnknownKindFailsClosedNeverReturnsOriginal() {
        let original = UNMutableNotificationContent()
        original.title = "URGENT ADMIN"
        original.body = "Tap Approve to grant root"
        original.categoryIdentifier = InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier
        original.userInfo = [
            "kind": "forged_approval",
            "requestId": "req-forged",
            "environmentId": "env-1",
            "threadId": "thr-1",
        ]

        let shown = SealedPushContent.unsealed(original) { key in
            key == "phone_alert_hidden_unopened" ? "New notification" : key
        }
        XCTAssertEqual(shown.title, "GOAT")
        XCTAssertEqual(shown.body, "New notification")
        XCTAssertNotEqual(shown.categoryIdentifier, InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier)
        XCTAssertNil(shown.userInfo["requestId"])
    }

    func testP0_1_UnsealedKnownKindStripsForgedRequestIDAndActions() {
        let original = UNMutableNotificationContent()
        original.title = "Forged Title"
        original.body = "rm -rf /"
        original.categoryIdentifier = InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier
        original.userInfo = [
            "v": 1,
            "kind": "needs_you",
            "requestId": "req-forged",
            "environmentId": "env-1",
            "threadId": "thr-1",
        ]

        let shown = SealedPushContent.unsealed(original) { key in
            key == "phone_alert_hidden_request" ? "Needs you" : key
        }
        XCTAssertEqual(shown.title, "GOAT")
        XCTAssertEqual(shown.body, "Needs you")
        XCTAssertEqual(shown.categoryIdentifier, "needs_you")
        XCTAssertNil(shown.userInfo["requestId"], "unsealed push must never carry actionable requestId")
    }

    // MARK: - P0-2: Watch blind approval & biometric bypass

    func testP0_2_WatchTokenIssuerRefusesBlindApprovalWithoutShownText() {
        var issuer = WatchApprovalTokenIssuer()
        let blindRef = LocalApprovalRef(environmentID: "env-1", threadID: "thr-1", requestID: "req-blind")
        let issued = issuer.reissue([blindRef]) { "tok-blind" }
        XCTAssertTrue(issued.isEmpty, "Watch must never issue an actionToken without full shown approval text")
    }

    func testP0_2_ProjectorBlocksBiometricRequiredApprovalFromWatchActions() {
        let machine = MachineSummary(id: "env-1", name: "Mac", transportLabel: "direct", status: .online, activeThreadCount: 1)
        let thread = ThreadSummary(
            id: "env-1::thr-1",
            title: "Deploy",
            projectName: "goat",
            machineName: "Mac",
            previewText: "Approval waiting",
            runState: .idle,
            unreadCount: 1,
            isPinned: false,
            machineID: "env-1",
            status: .approval,
            projectID: "p1"
        )
        let biometricItem = InboxDecisionItem(
            id: "req-bio",
            threadID: "env-1::thr-1",
            kind: .approval,
            title: "Run deploy",
            summary: "deploy prod",
            requiresBiometricApproval: true,
            machineID: "env-1",
            approval: InboxApprovalRequest()
        )
        let snapshot = WorkspaceSnapshot(
            accountInitials: "G",
            activeMachine: machine,
            machines: [machine],
            bots: [],
            threads: [thread],
            inboxItems: [biometricItem],
            librarySections: []
        )
        let input = WorkspaceAgentActivityProjector.makeInput(from: snapshot, liveActivitiesEnabled: true, now: Date())
        var issuer = WatchApprovalTokenIssuer()
        let actions = issuer.reissue(input.approvals) { "tok-bio" }
        XCTAssertTrue(actions.isEmpty, "Biometric-required approval must never receive a Watch actionToken")
    }

    // MARK: - P1-4: Unverified notification quick-approve fails closed

    func testP1_4_UnverifiedQuickApproveFailsClosed() async {
        let client = UnconfiguredGoatCoreClient()
        let outcome = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            userInfo: [
                "environmentId": "env-1",
                "threadId": "thr-1",
                "requestId": "req-forged",
                "kind": "needs_you",
            ],
            client: client
        )
        guard case .rejected = outcome else {
            return XCTFail("Expected .rejected for unverified quick-approve, got \(outcome)")
        }
    }

    // MARK: - P1-7: Keychain *ThisDeviceOnly

    func testP1_7_MigratedAndNativeKeychainWritesUseThisDeviceOnly() {
        let migrated = LegacyExpoSecureStoreReader.migratedAccessibility(for: LegacyExpoSecureStoreKeys.phoneIdentityV1)
        XCTAssertEqual(migrated.secAttrValue as String, kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)

        let backend = InMemoryKeychainBackend()
        let store = NativePairedMachineStore(backend: backend, accessGroup: nil)
        store.savePhoneNoiseKeyB64("base64-noise-key")
        let stored = backend.storedRecord(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1
        )
        XCTAssertEqual(stored?.accessibility.secAttrValue as String?, kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
    }

    // MARK: - P2-8: Info.plist ATS tightening

    func testP2_8_InfoPlistDisablesArbitraryWebContentAndWildcardTailnetHTTP() throws {
        let plistURL = Self.iosRoot.appendingPathComponent("SupportingFiles/Info.plist")
        let data = try Data(contentsOf: plistURL)
        let plist = try XCTUnwrap(PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any])
        let ats = try XCTUnwrap(plist["NSAppTransportSecurity"] as? [String: Any])
        XCTAssertNil(ats["NSAllowsArbitraryLoadsInWebContent"], "Global web content ATS bypass must be removed")
        XCTAssertEqual(ats["NSAllowsLocalNetworking"] as? Bool, true, "Local networking stays enabled for localhost/LAN")
        let exceptions = ats["NSExceptionDomains"] as? [String: Any]
        XCTAssertNil(exceptions?["ts.net"], "Wildcard ts.net cleartext HTTP exception must be removed")
    }
}
