import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// RN MobileRoutineRunStrip / MobileRoutineRunPanel (MobileRoutineRunStrip.tsx:42-130) and the run time rules in
/// goat2-client runtime/scheduledTasks/routineRuns.ts:142-195.
final class GoatBotRunPanelTests: XCTestCase {
    private func clock(_ locale: String) -> GoatBotClock {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        return GoatBotClock(calendar: calendar, locale: Locale(identifier: locale))
    }

    private func date(_ iso: String) -> Date { ISO8601DateFormatter().date(from: iso)! }

    /// ICU may put a narrow no-break space before AM/PM; the assertions compare the visible words.
    private func plain(_ text: String?) -> String? { text?.replacingOccurrences(of: "\u{202F}", with: " ") }

    private func run(
        _ status: String = "completed",
        id: String = "f1",
        origin: GoatBotRunOrigin? = .schedule,
        completed: String? = "2026-12-19T09:30:00Z",
        dispatchFailed: Bool = false
    ) -> GoatBotRoutineRun {
        GoatBotRoutineRun(
            firingID: id,
            status: status,
            dispatchFailed: dispatchFailed,
            origin: origin,
            requestedAt: date("2026-12-19T09:05:00Z"),
            completedAt: completed.map(date)
        )
    }

    /// routineRunTime: short month and day, a comma, then the time in the locale's hour cycle.
    func testRunTimeIsMonthDayCommaTime() {
        XCTAssertEqual(plain(clock("en_US").runTime(date("2026-12-19T09:05:00Z"))), "Dec 19, 9:05 AM")
        XCTAssertEqual(plain(clock("en_GB").runTime(date("2026-12-19T09:05:00Z"))), "19 Dec, 09:05")
    }

    /// routineRunFinished: time only on the start day, with its date otherwise, nil while running.
    func testFinishedReadsTimeOnTheSameDayAndDateOtherwise() {
        let us = clock("en_US")
        let start = date("2026-12-19T09:05:00Z")
        XCTAssertEqual(plain(us.runFinished(requestedAt: start, completedAt: date("2026-12-19T09:30:00Z"))), "finished 9:30 AM")
        XCTAssertEqual(plain(us.runFinished(requestedAt: start, completedAt: date("2026-12-20T01:00:00Z"))), "finished Dec 20, 1:00 AM")
        XCTAssertNil(us.runFinished(requestedAt: start, completedAt: nil))
    }

    /// Panel header: "{Word} · {time}[, finished …][ · {origin}]" (MobileRoutineRunStrip.tsx:118-123).
    func testPanelHeaderJoinsWordTimeFinishAndOrigin() {
        let us = clock("en_US")
        XCTAssertEqual(plain(goatBotRunPanelHeader(run(), clock: us)), "Completed · Dec 19, 9:05 AM, finished 9:30 AM · Schedule")
        XCTAssertEqual(plain(goatBotRunPanelHeader(run("running", origin: nil, completed: nil), clock: us)), "Running · Dec 19, 9:05 AM")
        XCTAssertEqual(plain(goatBotRunPanelHeader(run(origin: .manual), clock: us)), "Completed · Dec 19, 9:05 AM, finished 9:30 AM · Run now")
    }

    /// accessibleName uses routineRunTime too (routineRuns.ts:59).
    func testAccessibleNameUsesTheRunTime() {
        XCTAssertEqual(plain(run().accessibleName(clock: clock("en_US"))), "Run on Dec 19, 9:05 AM, completed, Schedule")
    }

    /// "Couldn't read runs" shows even with no dots; with neither, the strip is absent (MobileRoutineRunStrip.tsx:42-47).
    func testIncompleteRunsShowTheNoteEvenWithoutDots() {
        let incomplete = GoatBotRoutine(id: "r", title: "T", prompt: "", schedule: .daily(weekdays: [], timeOfDay: "09:00"), enabled: true, recentRunsIncomplete: true)
        XCTAssertTrue(incomplete.showsRunStrip)
        XCTAssertEqual(GoatBotRoutineCopy.couldNotReadRuns, "Couldn't read runs")
        let empty = GoatBotRoutine(id: "r", title: "T", prompt: "", schedule: .daily(weekdays: [], timeOfDay: "09:00"), enabled: true)
        XCTAssertFalse(empty.showsRunStrip)
    }

    /// A dispatch failure shows the routine's last error only when that run is the routine's last run
    /// (MobileRoutineRunStrip.tsx:186-191); otherwise the generic line.
    func testDispatchErrorOnlyForTheLastRun() {
        let failed = run("failed", id: "f9", dispatchFailed: true)
        let matching = GoatBotRoutineLastRun(at: nil, status: "failed", dispatchFailed: true, error: "Host asleep\nmore", firingID: "f9")
        let other = GoatBotRoutineLastRun(at: nil, status: "failed", dispatchFailed: true, error: "Host asleep", firingID: "f8")
        XCTAssertEqual(goatBotRunPanelText(failed, isNewest: true, lastRun: matching, botName: "GOAT"), "Host asleep")
        XCTAssertEqual(goatBotRunPanelText(failed, isNewest: true, lastRun: other, botName: "GOAT"), "This run didn't reach GOAT.")
        XCTAssertEqual(goatBotRunPanelText(failed, isNewest: false, lastRun: matching, botName: "GOAT"), "This run didn't reach GOAT.")
    }
}
