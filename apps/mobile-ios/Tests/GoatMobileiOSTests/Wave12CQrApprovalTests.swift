import XCTest
@testable import GoatMobileiOSCore

final class Wave12CQrApprovalTests: XCTestCase {
    func testQrCopyHostDefaultsAndErrorTable() {
        XCTAssertEqual(normalizeQrMeshVerifyCode("482-917"), "482 917")
        XCTAssertNil(normalizeQrMeshVerifyCode("48291"))
        XCTAssertEqual(qrApprovalRemainingSeconds(expiresAtMs: 2_500, nowMs: 1_000), 2)
        XCTAssertEqual(qrApprovalRemainingSeconds(expiresAtMs: 1_000, nowMs: 1_000), 0)
        XCTAssertEqual(defaultQrApprovalHostID([
            QrApprovalHostOption(id: "a", label: "A", connected: false),
            QrApprovalHostOption(id: "b", label: "B", connected: true),
        ], approverNodeID: "missing"), "b")
        XCTAssertEqual(qrMeshDeviceName("  "), "New device")
        XCTAssertEqual(qrNetworkLabel(ip: "10.0.0.8", region: "Seoul"), "10.0.0.8 \u{00B7} Seoul")
        let codes = [
            "qr_challenge_expired", "challenge_expired", "qr_challenge_burned", "challenge_burned",
            "rate_limited", "invalid_verify_code", "conflict_non_solo", "origin_not_allowed",
            "pubkey_hash_mismatch", "approval_sign_key_required", "pairing_gen_mismatch",
        ]
        let expected = [
            "This QR code expired. Show a fresh QR code and scan again.",
            "This QR code expired. Show a fresh QR code and scan again.",
            "This QR code was canceled after an incorrect code. Show a new QR code and try again.",
            "This QR code was canceled after an incorrect code. Show a new QR code and try again.",
            "Too many QR approval attempts. Wait a few minutes and try again.",
            "The 6-digit code did not match. Show a new QR code and try again.",
            "That computer already belongs to another mesh or has paired devices.",
            "This website origin is not allowed for temporary web login.",
            "The device keys from the server did not match the scanned QR code.",
            "Confirm this phone's biometric approval key on your computer first.",
            "server said mismatch",
        ]
        for (code, message) in zip(codes, expected) {
            let error = QrApprovalServerError(status: 400, code: code, message: "server said mismatch")
            XCTAssertEqual(qrApprovalErrorMessage(error), message, code)
        }
        XCTAssertNil(qrBiometricFailureMessage(.authorized))
        XCTAssertEqual(qrBiometricFailureMessage(.cancelled), "Biometric confirmation was canceled.")
        XCTAssertEqual(qrBiometricFailureMessage(.unavailable("ignored")), "Face ID or device biometrics must be enabled to approve.")
        XCTAssertEqual(qrBiometricFailureMessage(.denied("nope")), "nope")
    }

    @MainActor
    func testQrApproveWhenExpiredMakesNoBiometricOrClientCall() async {
        let clock = Wave12CManualClock(1_000_000)
        let client = ScriptQrClient()
        await client.setExpires(1_005_000)
        let authorizer = ScriptAuthorizer([.authorized, .authorized])
        let vm = makeWave12QR(clock: clock, client: client, authorizer: authorizer, expires: 1_005_000)
        await vm.load()
        vm.setVerifyCode("482917")
        XCTAssertGreaterThan(vm.remainingSeconds, 0)
        XCTAssertTrue(vm.canApprove)
        clock.set(1_005_000)
        await vm.approve()
        let calls = await client.approveCount
        XCTAssertEqual(calls, 0)
        let reasons = await authorizer.reasons.count
        XCTAssertEqual(reasons, 0)
        XCTAssertEqual(vm.remainingSeconds, 0)
        XCTAssertFalse(vm.canApprove)
    }

    @MainActor
    func testQrServerChallengeExpiredMapsCopy() async {
        let clock = Wave12CManualClock(1_000_000)
        let client = ScriptQrClient()
        await client.setExpires(1_005_000)
        let vm = makeWave12QR(clock: clock, client: client, authorizer: ScriptAuthorizer([.authorized]), expires: 1_005_000)
        await vm.load()
        vm.setVerifyCode("482917")
        clock.set(1_000_000)
        await client.setThrown(QrApprovalServerError(status: 410, code: "qr_challenge_expired", message: "raw expiry"))
        await vm.approve()
        XCTAssertEqual(vm.errorMessage, "This QR code expired. Show a fresh QR code and scan again.")
        XCTAssertEqual(vm.phase, .ready)
        let calls = await client.approveCount
        XCTAssertEqual(calls, 1)
    }

    @MainActor
    func testQrBiometricCancelledFailsClosed() async {
        let client = ScriptQrClient()
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: ScriptAuthorizer([.cancelled]), expires: 9_000_000)
        await vm.load()
        vm.setVerifyCode("482917")
        await vm.approve()
        XCTAssertEqual(vm.errorMessage, "Biometric confirmation was canceled.")
        XCTAssertEqual(vm.phase, .ready)
        let calls = await client.approveCount
        XCTAssertEqual(calls, 0)
    }

    @MainActor
    func testQrBiometricUnavailableFailsClosed() async {
        let client = ScriptQrClient()
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: ScriptAuthorizer([.unavailable("device reason")]), expires: 9_000_000)
        await vm.load()
        vm.setVerifyCode("482917")
        await vm.approve()
        XCTAssertEqual(vm.errorMessage, "Face ID or device biometrics must be enabled to approve.")
        XCTAssertEqual(vm.phase, .ready)
        let calls = await client.approveCount
        XCTAssertEqual(calls, 0)
    }

    @MainActor
    func testQrBiometricDeniedFailsClosed() async {
        let client = ScriptQrClient()
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: ScriptAuthorizer([.denied("nope")]), expires: 9_000_000)
        await vm.load()
        vm.setVerifyCode("482917")
        await vm.approve()
        XCTAssertEqual(vm.errorMessage, "nope")
        XCTAssertEqual(vm.phase, .ready)
        let calls = await client.approveCount
        XCTAssertEqual(calls, 0)
    }

    @MainActor
    func testQrFailClosedAuthorizerMakesNoClientCall() async {
        let client = ScriptQrClient()
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: FailClosedBiometricAuthorizer(), expires: 9_000_000)
        await vm.load()
        vm.setVerifyCode("482917")
        await vm.approve()
        XCTAssertEqual(vm.errorMessage, "Face ID or device biometrics must be enabled to approve.")
        let calls = await client.approveCount
        XCTAssertEqual(calls, 0)
    }

    @MainActor
    func testQrAuthorizedApproveSendsNormalizedCode() async {
        let client = ScriptQrClient()
        let authorizer = ScriptAuthorizer([.authorized])
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: authorizer, expires: 9_000_000)
        await vm.load()
        vm.setVerifyCode("482 917")
        await vm.approve()
        let codes = await client.codes
        XCTAssertEqual(codes, ["482 917"])
        let reasons = await authorizer.reasons
        XCTAssertEqual(reasons, ["Approve new computer joining your GOAT 2 mesh"])
        XCTAssertEqual(vm.phase, .approved(.meshJoin))
    }

    @MainActor
    func testQrSubmittingReentryMakesOneClientCall() async {
        let client = ScriptQrClient()
        await client.armSuspend()
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: ScriptAuthorizer([.authorized, .authorized]), expires: 9_000_000)
        await vm.load()
        vm.setVerifyCode("482917")
        let first = Task { @MainActor in
            await vm.approve()
            await client.markCallerReturned()
        }
        let entered = await client.waitUntilEnteredOrReturned()
        if entered {
            await vm.approve()
            await client.releaseApprove()
        }
        await first.value
        let calls = await client.approveCount
        XCTAssertEqual(calls, entered ? 1 : -1)
        let codes = await client.codes
        XCTAssertEqual(codes, ["482 917"])
    }

    @MainActor
    func testQrApproveAfterApprovedMakesNoExtraCall() async {
        let client = ScriptQrClient()
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: ScriptAuthorizer([.authorized, .authorized]), expires: 9_000_000)
        await vm.load()
        vm.setVerifyCode("482917")
        await vm.approve()
        await vm.approve()
        let calls = await client.approveCount
        XCTAssertEqual(calls, 1)
    }

    @MainActor
    func testQrServerBurnedMapsCopy() async {
        let client = ScriptQrClient()
        await client.setThrown(QrApprovalServerError(status: 409, code: "challenge_burned", message: "burned raw"))
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: ScriptAuthorizer([.authorized]), expires: 9_000_000)
        await vm.load()
        vm.setVerifyCode("111111")
        await vm.approve()
        XCTAssertEqual(vm.errorMessage, "This QR code was canceled after an incorrect code. Show a new QR code and try again.")
    }

    @MainActor
    func testQrServerExpiredCodeMapsCopy() async {
        let client = ScriptQrClient()
        await client.setThrown(QrApprovalServerError(status: 410, code: "challenge_expired", message: "expired raw"))
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: ScriptAuthorizer([.authorized]), expires: 9_000_000)
        await vm.load()
        vm.setVerifyCode("111111")
        await vm.approve()
        XCTAssertEqual(vm.errorMessage, "This QR code expired. Show a fresh QR code and scan again.")
    }

    @MainActor
    func testQrKeyBindingRequiredSetsNeedsKeyBinding() async {
        let client = ScriptQrClient()
        await client.setThrown(QrApprovalServerError(status: 409, code: "approval_sign_key_required", message: "bind"))
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: ScriptAuthorizer([.authorized]), expires: 9_000_000)
        await vm.load()
        vm.setVerifyCode("482917")
        await vm.approve()
        XCTAssertTrue(vm.needsKeyBinding)
        XCTAssertEqual(vm.errorMessage, "Confirm this phone's biometric approval key on your computer first.")
        XCTAssertEqual(vm.phase, .ready)
        let calls = await client.approveCount
        XCTAssertEqual(calls, 1)
    }

    @MainActor
    func testQrPairingGenMismatchRetriesOnceWithServerGen() async {
        let client = ScriptQrClient()
        await client.setBindingError(QrApprovalServerError(status: 409, code: "pairing_gen_mismatch", message: "stale", pairingGen: 7))
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: ScriptAuthorizer([.authorized]), expires: 9_000_000)
        await vm.requestKeyBinding()
        let gens = await client.bindingGens
        XCTAssertEqual(gens, [0, 7])
        XCTAssertTrue(vm.bindPendingOnDesktop)
    }

    @MainActor
    func testQrPairingGenMismatchWithoutGenDoesNotRetry() async {
        let client = ScriptQrClient()
        await client.setBindingError(QrApprovalServerError(status: 409, code: "pairing_gen_mismatch", message: "no gen"))
        let vm = makeWave12QR(clock: Wave12CManualClock(1_000), client: client, authorizer: ScriptAuthorizer([.authorized]), expires: 9_000_000)
        await vm.requestKeyBinding()
        let gens = await client.bindingGens
        XCTAssertEqual(gens, [0])
        XCTAssertEqual(vm.errorMessage, "no gen")
    }
}
