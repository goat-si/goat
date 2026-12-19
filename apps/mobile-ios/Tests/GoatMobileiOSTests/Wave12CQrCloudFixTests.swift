import XCTest
@testable import GoatMobileiOSCore

final class Wave12CQrCloudFixTests: XCTestCase {
    @MainActor
    func testBindingDoesNotDiscardInFlightApproval() async {
        let client = ScriptQrClient()
        await client.armSuspend()
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: ScriptAuthorizer([.authorized, .authorized]), expires: 9_000_000)
        await vm.load()
        vm.setVerifyCode("482917")
        let approval = Task { @MainActor in
            await vm.approve()
            await client.markCallerReturned()
        }
        let entered = await client.waitUntilEnteredOrReturned()
        XCTAssertTrue(entered)
        if entered {
            await vm.requestKeyBinding()
            await client.releaseApprove()
        }
        await approval.value
        XCTAssertEqual(vm.phase, .approved(.meshJoin))
    }
}
