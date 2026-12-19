import XCTest
@testable import GoatMobileiOSCore

/// L8-06: the row time is formatted from the host's update time with RN's `relativeTime` (`lib/time.ts:13-30`), so
/// it ticks; the client hands over a date, not a label.
final class ThreadsRelativeTimeTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_800_000_000)

    func testRelativeTimeFollowsRN() {
        let label = { (seconds: TimeInterval?) in
            ThreadRelativeTime.label(since: seconds.map { self.now.addingTimeInterval(-$0) }, now: self.now)
        }
        XCTAssertEqual(label(nil), "<1m", "RN reads an unknown time as <1m")
        XCTAssertEqual(label(-30), "<1m", "a future time clamps to now")
        XCTAssertEqual(label(59), "<1m")
        XCTAssertEqual(label(60), "1m")
        XCTAssertEqual(label(59 * 60 + 59), "59m")
        XCTAssertEqual(label(3_600), "1h")
        XCTAssertEqual(label(23 * 3_600 + 3_599), "23h")
        XCTAssertEqual(label(86_400), "1d")
        XCTAssertEqual(label(9 * 86_400), "9d")
    }

    func testTheRowTimeMovesWithTheClock() {
        let updated = now.addingTimeInterval(-90)
        let thread = ThreadSummary(id: "t", title: "T", projectName: "", machineName: "", previewText: "",
                                   runState: .idle, unreadCount: 0, isPinned: false, updatedAt: updated)
        XCTAssertEqual(ThreadRelativeTime.label(since: thread.updatedAt, now: now), "1m")
        XCTAssertEqual(ThreadRelativeTime.label(since: thread.updatedAt, now: now.addingTimeInterval(3_600)), "1h")
    }
}
