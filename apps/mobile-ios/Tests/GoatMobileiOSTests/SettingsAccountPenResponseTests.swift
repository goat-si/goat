import XCTest
@testable import GoatMobileiOSCore

final class SettingsAccountPenResponseTests: XCTestCase {
    func testDeleteTimeoutIsInFlightAndNeverClaimsDeletion() throws {
        let result = try SettingsAccountPenResponse.delete(statusCode: 504, body: [:])
        XCTAssertTrue(result.inFlight)
        XCTAssertFalse(result.deleted)
    }

    func testDeletionPendingSuppressesIdentity() throws {
        let status = try SettingsAccountPenResponse.status(["authenticated": true, "deletionPending": true, "account": ["accountId": "abc", "displayName": "Name"]])
        XCTAssertFalse(status.authenticated)
        XCTAssertNil(status.account)
        XCTAssertTrue(status.deletionPending)
    }
}
