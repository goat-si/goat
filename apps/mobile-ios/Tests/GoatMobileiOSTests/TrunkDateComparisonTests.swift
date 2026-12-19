import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The macOS 27.2 / iOS 27 Foundation runtime lacks the weakly linked `Date.<=` and `Date.>=` that the 27.2 SDK
/// declares: a call jumps to address 0. These run the two code paths that used them, so a reintroduced call crashes
/// the test process here instead of the app.
final class TrunkDateComparisonTests: XCTestCase {
    func testUsageDaysAreInclusiveAndEmptyWhenReversed() {
        XCTAssertEqual(
            enumerateUsageDays(sinceDay: "2026-12-17", untilDay: "2026-12-19"),
            ["2026-12-17", "2026-12-18", "2026-12-19"]
        )
        XCTAssertEqual(enumerateUsageDays(sinceDay: "2026-12-19", untilDay: "2026-12-19"), ["2026-12-19"])
        XCTAssertEqual(enumerateUsageDays(sinceDay: "2026-12-19", untilDay: "2026-12-18"), [])
    }
}
