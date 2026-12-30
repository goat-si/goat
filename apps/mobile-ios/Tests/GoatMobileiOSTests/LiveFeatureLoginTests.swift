import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class LiveFeatureLoginTests: XCTestCase {
    func testSignOutInvalidatesPendingAdmissionThroughCleanup() throws {
        var fence = MobileSessionFence()
        let prior = fence.generation
        try fence.beginSignOut()
        XCTAssertThrowsError(try fence.check(prior))
        XCTAssertThrowsError(try fence.check(fence.generation))
        XCTAssertThrowsError(try fence.beginSignOut())
        fence.endSignOut()
        XCTAssertThrowsError(try fence.check(prior))
        XCTAssertNoThrow(try fence.check(fence.generation))
    }
}
