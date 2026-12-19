import XCTest
@testable import GoatMobileiOSCore

final class Wave12CCloudAccountTests: XCTestCase {
    func testCloudAccountHeaderFollowsAccountPresence() {
        XCTAssertEqual(cloudAccountHeaderTitle(.signedOut), "Connect with Google")
        var signed = CloudAccountSnapshot(status: .signedIn, roomState: .paused, email: "", accountId: "acct-1")
        XCTAssertEqual(cloudAccountHeaderTitle(signed), "GOAT Account")
        XCTAssertEqual(cloudAccountSubtitle(.signedOut), "Find your signed-in machines automatically")
        XCTAssertEqual(cloudAccountSubtitle(signed), "acct-1")
        signed.email = "jun@example.com"
        XCTAssertEqual(cloudAccountSubtitle(signed), "jun@example.com")
    }

    func testCloudRoomPillAndMachineStatusLabels() {
        XCTAssertEqual(cloudRoomPillLabel(.connected), "Live")
        XCTAssertEqual(cloudRoomPillLabel(.connecting), "Connecting")
        XCTAssertEqual(cloudRoomPillLabel(.paused), "Paused")
        XCTAssertEqual(cloudRoomPillLabel(.error), "Pen 2 E2EE")
        XCTAssertEqual(cloudMachineStatusLabel(CloudAccountMachine(nodeId: "a", name: "A", online: true, revokedAtMs: 5)), "Removed from machine")
        XCTAssertEqual(cloudMachineStatusLabel(CloudAccountMachine(nodeId: "a", name: "A", online: true)), "Online on your account")
        XCTAssertEqual(cloudMachineStatusLabel(CloudAccountMachine(nodeId: "a", name: "A", online: false)), "Offline")
    }

    func testFormatCloudApprovalCodeStripsWhitespaceOnly() {
        XCTAssertEqual(formatCloudApprovalCode("123456"), "123 456")
        XCTAssertEqual(formatCloudApprovalCode("123 456"), "123 456")
        XCTAssertEqual(formatCloudApprovalCode("12  3456"), "123 456")
        XCTAssertEqual(formatCloudApprovalCode("12345"), "12345")
        XCTAssertEqual(formatCloudApprovalCode("abc123"), "abc 123")
    }

    func testCloudMachineConnectEnabledIgnoresRevocation() {
        XCTAssertFalse(isCloudMachineConnectEnabled(CloudAccountMachine(nodeId: "a", name: "A", online: false), busyNodeID: nil))
        XCTAssertFalse(isCloudMachineConnectEnabled(CloudAccountMachine(nodeId: "a", name: "A", online: true, revokedAtMs: 1), busyNodeID: "busy"))
        XCTAssertTrue(isCloudMachineConnectEnabled(CloudAccountMachine(nodeId: "a", name: "A", online: true, revokedAtMs: 1), busyNodeID: nil))
    }

    func testCloudApprovalDeadlineUsesEarlierCap() {
        let pending = CloudPendingApproval(requestId: "r", nodeId: "n", machineName: "M", code: "1", expiresAtMs: 5_000, startedAtMs: 1_000)
        XCTAssertEqual(cloudApprovalDeadlineMs(pending), 5_000)
        let far = CloudPendingApproval(requestId: "r", nodeId: "n", machineName: "M", code: "1", expiresAtMs: nil, startedAtMs: 1_000)
        XCTAssertEqual(cloudApprovalDeadlineMs(far), 601_000)
    }

    func testSanitizeCloudAccountErrorRedactsJwt() {
        let jwt = "prefix eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJqdW4ifQ.signature tail"
        let redacted = sanitizeCloudAccountError(jwt)
        XCTAssertFalse(redacted.contains("eyJ"))
        XCTAssertTrue(redacted.contains("[redacted-jwt]"))
    }

    func testSanitizeCloudAccountErrorRedactsBearerJsonQueryAndCaps() {
        XCTAssertEqual(sanitizeCloudAccountError("bearer abc.def-123"), "Bearer [redacted]")
        XCTAssertEqual(sanitizeCloudAccountError("{\"token\": \"secret\", \"noiseKey\": \"abc\"}"), "{\"[redacted]\", \"[redacted]\"}")
        XCTAssertEqual(sanitizeCloudAccountError("ok token=secret&noiseKey=keep"), "ok [redacted]&noiseKey=keep")
        XCTAssertEqual(sanitizeCloudAccountError("   "), "Sign-in could not be completed.")
        XCTAssertEqual(sanitizeCloudAccountError(nil), "Sign-in could not be completed.")
        let long = String(repeating: "a", count: 221)
        XCTAssertEqual(sanitizeCloudAccountError(long), String(repeating: "a", count: 217) + "...")
    }

    func testCloudAccountCopyConstants() {
        XCTAssertEqual(CloudAccountCopy.emptyMachines, "No online machines found on this account yet. Sign into GOAT Desktop with the same account or scan a QR code below.")
        XCTAssertEqual(CloudAccountCopy.approvalExpired, "The approval request expired. Tap Connect to try again.")
        XCTAssertEqual(CloudAccountCopy.openingBrowser, "Opening browser\u{2026}")
    }

    @MainActor
    func testCloudAccountViewModelShowsSanitizedJwtOnly() async {
        let account = ThrowingAccountClient()
        let runs = PreviewCloudRunClient()
        let vm = CloudWorkspacesViewModel(accountClient: account, runClient: runs, now: { 0 })
        await vm.startGoogleSignIn()
        let error = vm.accountError ?? ""
        XCTAssertFalse(error.contains("eyJ"))
        XCTAssertTrue(error.contains("[redacted-jwt]"))
        XCTAssertFalse(error.contains("super-secret-token"))
    }

    @MainActor
    func testPreviewCloudAccountAndRunsCarrySampleData() async {
        let cloud = CloudWorkspacesViewModel(accountClient: PreviewCloudAccountClient(), runClient: PreviewCloudRunClient(), now: { 0 })
        await cloud.refresh()
        XCTAssertEqual(cloud.account.machines.count, 3)
        XCTAssertEqual(cloud.account.machines.filter { !$0.online }.count, 2)
        XCTAssertEqual(cloud.account.machines.filter { $0.revokedAtMs != nil }.count, 1)
        XCTAssertEqual(Set(cloud.runs.map(\.phase)), [.running, .succeeded, .failed])
        XCTAssertNotNil(cloud.runs.first { $0.phase == .succeeded }?.prUrl)
        XCTAssertEqual(cloud.runs.first { $0.phase == .failed }?.canRetry, true)
    }
}
