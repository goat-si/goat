import XCTest
@testable import GoatMobileiOSCore

final class Wave12CCloudPollingTests: XCTestCase {
    @MainActor
    func testApprovedRequestBecomesSignedIn() async {
        var snapshot = PreviewCloudAccountClient.sample
        snapshot.status = .awaitingApproval
        snapshot.pendingApproval = CloudPendingApproval(requestId: "r", nodeId: snapshot.machines[0].nodeId, machineName: "Mac", code: "123456", expiresAtMs: nil, startedAtMs: 0)
        let vm = CloudWorkspacesViewModel(accountClient: PreviewCloudAccountClient(snapshot: snapshot), runClient: PreviewCloudRunClient(), now: { 0 })
        await vm.refresh()
        await vm.pollApprovalOnce()
        XCTAssertEqual(vm.account.status, .signedIn)
    }
    @MainActor
    func testQrExpiryChangesCanApproveWithoutStateChange() async {
        let clock = Wave12CManualClock(1_000)
        let client = ScriptQrClient()
        await client.setExpires(2_000)
        let vm = makeWave12QR(clock: clock, client: client, authorizer: ScriptAuthorizer([.authorized]), expires: 2_000)
        await vm.load()
        vm.setVerifyCode("482917")
        XCTAssertTrue(vm.canApprove)
        clock.set(2_000)
        XCTAssertFalse(vm.canApprove)
    }

    @MainActor
    func testDeadlineStartsAtFirstPollAndRestoresOnce() async {
        let clock = Wave12CManualClock(500_000)
        var snapshot = PreviewCloudAccountClient.sample
        snapshot.status = .awaitingApproval
        snapshot.pendingApproval = CloudPendingApproval(requestId: "r", nodeId: snapshot.machines[0].nodeId, machineName: "Mac", code: "123456", expiresAtMs: nil, startedAtMs: 0)
        let client = PendingAccountClient(snapshot)
        let vm = CloudWorkspacesViewModel(accountClient: client, runClient: PreviewCloudRunClient(), now: { clock.now() })
        await vm.refresh()
        await vm.pollApprovalOnce()
        clock.set(1_099_999)
        await vm.pollApprovalOnce()
        XCTAssertEqual(vm.account.status, .awaitingApproval)
        clock.set(1_100_000)
        await vm.pollApprovalOnce()
        XCTAssertEqual(vm.account.status, .signedIn)
        XCTAssertEqual(vm.account.error, CloudAccountCopy.approvalExpired)
        await vm.pollApprovalOnce()
        let counts = await client.counts()
        XCTAssertEqual(counts.0, 2)
        XCTAssertEqual(counts.1, 2)
    }

}


private actor PendingAccountClient: CloudAccountClient {
    let snapshot: CloudAccountSnapshot
    var polls = 0
    var loads = 0
    init(_ snapshot: CloudAccountSnapshot) { self.snapshot = snapshot }
    func counts() -> (Int, Int) { (polls, loads) }
    func loadSnapshot() async throws -> CloudAccountSnapshot { loads += 1; return snapshot }
    func completeApprovedMachineConnection(nodeId: String) async throws -> CloudAccountSnapshot? { polls += 1; return nil }
    func startGoogleSignIn() async throws -> CloudAccountSnapshot { snapshot }
    func continueBrowserSignIn() async throws -> CloudAccountSnapshot { snapshot }
    func cancelBrowserSignIn() async throws -> CloudAccountSnapshot { snapshot }
    func startAppleSignIn() async throws -> CloudAccountSnapshot { snapshot }
    func requestMachineApproval(nodeId: String) async throws -> CloudAccountSnapshot { snapshot }
    func signOut() async throws -> CloudAccountSnapshot { .signedOut }
}
