import XCTest
@testable import GoatMobileiOSCore

final class Wave12CCloudAccountTests: XCTestCase {

    func testFormatCloudApprovalCodeStripsWhitespaceOnly() {
        XCTAssertEqual(formatCloudApprovalCode("123456"), "123 456")
        XCTAssertEqual(formatCloudApprovalCode("123 456"), "123 456")
        XCTAssertEqual(formatCloudApprovalCode("12  3456"), "123 456")
        XCTAssertEqual(formatCloudApprovalCode("12345"), "12345")
        XCTAssertEqual(formatCloudApprovalCode("abc123"), "abc 123")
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
}
