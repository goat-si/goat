import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class ThreadsSnoozeDatesTests: XCTestCase {
    func testLocalSnoozeFieldsKeepTheLocalCalendarDay() throws {
        let losAngeles = try calendar("America/Los_Angeles")
        let early = try localDate(losAngeles, 2026, 9, 17, 0, 30)
        XCTAssertEqual(localSnoozeDate(early, calendar: losAngeles), "2026-09-17")
        XCTAssertEqual(localSnoozeTime(early, calendar: losAngeles), "00:30")

        let kiritimati = try calendar("Pacific/Kiritimati")
        let instant = try iso("2026-09-16T14:30:00.000Z")
        XCTAssertEqual(localSnoozeDate(instant, calendar: kiritimati), "2026-09-17")
        XCTAssertEqual(localSnoozeTime(instant, calendar: kiritimati), "04:30")
        let utc = threadsSnoozeCalendar(
            timeZone: try XCTUnwrap(TimeZone(secondsFromGMT: 0)),
            locale: Locale(identifier: "en_US_POSIX")
        )
        XCTAssertEqual(localSnoozeDate(instant, calendar: utc), "2026-09-16")
        XCTAssertEqual(localSnoozeTime(instant, calendar: utc), "14:30")
    }

    func testRejectsInvalidOrNonFutureCalendarInput() throws {
        let zone = try calendar("America/Los_Angeles")
        let now = try localDate(zone, 2026, 9, 14, 14, 30)
        let samples = [
            ("2026-09-14", "14:30"),
            ("2027-02-29", "09:00"),
            ("2026-09-15", "24:00"),
            ("2026-9-14", "09:00"),
        ]
        for sample in samples {
            let input = ThreadsCustomSnoozeInput.date(date: sample.0, time: sample.1)
            XCTAssertNil(resolveCustomSnooze(input, now: now, calendar: zone), sample.0)
            let decision = decideCustomSnooze(input, now: now, calendar: zone)
            XCTAssertNil(decision.wake)
            XCTAssertEqual(decision.errorMessage, "Choose a date and time in the future." as String?)
        }
    }

    func testResolvesAFutureLocalDate() throws {
        let zone = try calendar("America/Los_Angeles")
        let now = try localDate(zone, 2026, 9, 14, 14, 30)
        let input = ThreadsCustomSnoozeInput.date(date: "2026-09-16", time: "09:05")
        XCTAssertEqual(
            resolveCustomSnooze(input, now: now, calendar: zone),
            try localDate(zone, 2026, 9, 16, 9, 5) as Date?
        )
        XCTAssertNil(decideCustomSnooze(input, now: now, calendar: zone).errorMessage)
    }

    func testRejectsNonexistentLocalTimeAtSpringForward() throws {
        let zone = try calendar("America/Los_Angeles")
        let now = try iso("2027-03-01T00:00:00Z")
        XCTAssertNil(
            resolveCustomSnooze(.date(date: "2027-03-14", time: "02:30"), now: now, calendar: zone)
        )
    }

    func testResolvesDurationsFromTheConfirmationTime() throws {
        let zone = try calendar("UTC")
        let openedAt = try iso("2026-09-14T14:30:00.000Z")
        let confirmed = try iso("2026-09-14T14:35:00.000Z")
        XCTAssertEqual(
            resolveCustomSnooze(.duration(amount: "45", unit: .minutes), now: confirmed, calendar: zone),
            confirmed.addingTimeInterval(45 * 60) as Date?
        )
        XCTAssertEqual(
            resolveCustomSnooze(.duration(amount: "1.5", unit: .hours), now: confirmed, calendar: zone),
            confirmed.addingTimeInterval(90 * 60) as Date?
        )
        XCTAssertEqual(
            resolveCustomSnooze(.duration(amount: "2", unit: .days), now: confirmed, calendar: zone),
            confirmed.addingTimeInterval(48 * 3_600) as Date?
        )
        XCTAssertNotEqual(
            resolveCustomSnooze(.duration(amount: "45", unit: .minutes), now: confirmed, calendar: zone),
            openedAt.addingTimeInterval(45 * 60) as Date?
        )
    }

    func testDurationDaysAreTwentyFourHoursAcrossSpringForward() throws {
        let zone = try calendar("America/Los_Angeles")
        let before = try localDate(zone, 2027, 3, 13, 12, 0)
        XCTAssertEqual(
            resolveCustomSnooze(.duration(amount: "1", unit: .days), now: before, calendar: zone),
            try localDate(zone, 2027, 3, 14, 13, 0) as Date?
        )
    }

    func testRejectsInvalidDurations() throws {
        let zone = try calendar("UTC")
        let now = try iso("2026-09-14T14:30:00.000Z")
        for amount in ["0", "NaN", "1e300", "1,5"] {
            let input = ThreadsCustomSnoozeInput.duration(amount: amount, unit: .hours)
            XCTAssertNil(resolveCustomSnooze(input, now: now, calendar: zone), amount)
            XCTAssertEqual(
                decideCustomSnooze(input, now: now, calendar: zone).errorMessage,
                "Enter a positive duration." as String?
            )
        }
    }

    func testSnoozeWakeLabelMatchesClockMinutes() throws {
        let utc = try calendar("UTC")
        let wake = "2026-04-10T13:00:30.000Z"
        let now = "2026-04-10T12:00:00.000Z"
        XCTAssertEqual(snoozeWakeLabel(until: wake, now: now, calendar: utc), "1h")
        XCTAssertEqual(snoozeWakeLabel(until: wake, now: "2026-04-10T12:00:40.000Z", calendar: utc), "1h")
        XCTAssertEqual(snoozeWakeLabel(until: "2026-04-10T15:00:30.000Z", now: now, calendar: utc), "3h")
        XCTAssertEqual(snoozeWakeLabel(until: wake, now: "2026-04-10T12:01:00.000Z", calendar: utc), "59m")
        XCTAssertEqual(snoozeWakeLabel(until: wake, now: "2026-04-10T13:00:10.000Z", calendar: utc), "1m")
        XCTAssertEqual(snoozeWakeLabel(until: wake, now: "2026-04-10T13:00:30.000Z", calendar: utc), "now")

        let start = try iso(now)
        XCTAssertEqual(snoozeWakeLabel(until: start.addingTimeInterval(61 * 60), now: start, calendar: utc), "2h")
        XCTAssertEqual(snoozeWakeLabel(until: start.addingTimeInterval(24 * 3_600), now: start, calendar: utc), "1d")
        XCTAssertEqual(
            snoozeWakeLabel(until: start.addingTimeInterval(24 * 3_600 + 60), now: start, calendar: utc),
            "2d"
        )
        XCTAssertEqual(snoozeWakeLabel(until: "not-a-date", now: now, calendar: utc), "now")
        XCTAssertEqual(
            snoozeWakeLabel(until: wake, now: now, calendar: try calendar("America/Los_Angeles")),
            snoozeWakeLabel(until: wake, now: now, calendar: utc)
        )
    }

    func testCustomSnoozeCopyMatchesReactNativeiOS() {
        XCTAssertEqual(ThreadsCustomSnoozeCopy.title, "Custom snooze")
        XCTAssertEqual(ThreadsCustomSnoozeCopy.cancelAccessibilityLabel, "Cancel custom snooze")
        XCTAssertEqual(ThreadsCustomSnoozeCopy.confirmAccessibilityLabel, "Snooze")
        XCTAssertEqual(ThreadsCustomSnoozeCopy.modeAccessibilityLabel, "Snooze mode")
        XCTAssertEqual(ThreadsCustomSnoozeCopy.modeLabel(.date), "Date and time")
        XCTAssertEqual(ThreadsCustomSnoozeCopy.modeLabel(.duration), "Duration")
        XCTAssertEqual(ThreadsCustomSnoozeCopy.untilAccessibilityLabel, "Snooze until")
        XCTAssertEqual(ThreadsCustomSnoozeCopy.amountAccessibilityLabel, "Duration amount")
        XCTAssertEqual(ThreadsCustomSnoozeCopy.unitAccessibilityLabel, "Duration unit")
        XCTAssertEqual(ThreadsSnoozeDurationUnit.minutes.label, "Minutes")
        XCTAssertEqual(ThreadsSnoozeDurationUnit.hours.label, "Hours")
        XCTAssertEqual(ThreadsSnoozeDurationUnit.days.label, "Days")
        XCTAssertEqual(ThreadsSnoozeDurationUnit.minutes.rawValue, "minutes")
        XCTAssertEqual(ThreadsSnoozeDurationUnit.hours.rawValue, "hours")
        XCTAssertEqual(ThreadsSnoozeDurationUnit.days.rawValue, "days")
        XCTAssertEqual(ThreadsCustomSnoozeCopy.defaultMode, .date)
        XCTAssertEqual(ThreadsCustomSnoozeCopy.defaultDurationAmount, 2)
        XCTAssertEqual(ThreadsCustomSnoozeCopy.defaultDurationUnit, .hours)
        XCTAssertEqual(ThreadsCustomSnoozeCopy.defaultLeadTime, 3_600)
        XCTAssertEqual(ThreadsCustomSnoozeCopy.minimumDurationAmount, 1)
        XCTAssertEqual(ThreadsCustomSnoozeCopy.maximumDurationAmount, 99)
        XCTAssertEqual(ThreadsCustomSnoozeCopy.message(for: .date), "Choose a date and time in the future.")
        XCTAssertEqual(ThreadsCustomSnoozeCopy.message(for: .duration), "Enter a positive duration.")
    }
}

private func calendar(_ identifier: String) throws -> Calendar {
    let zone = try XCTUnwrap(TimeZone(identifier: identifier), identifier)
    return threadsSnoozeCalendar(timeZone: zone, locale: Locale(identifier: "en_US_POSIX"))
}

private func localDate(
    _ calendar: Calendar,
    _ year: Int,
    _ month: Int,
    _ day: Int,
    _ hour: Int,
    _ minute: Int
) throws -> Date {
    var parts = DateComponents()
    parts.calendar = calendar
    parts.timeZone = calendar.timeZone
    parts.year = year
    parts.month = month
    parts.day = day
    parts.hour = hour
    parts.minute = minute
    parts.second = 0
    parts.nanosecond = 0
    return try XCTUnwrap(calendar.date(from: parts))
}

private func iso(_ value: String) throws -> Date {
    let fractional = ISO8601DateFormatter()
    fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    if let date = fractional.date(from: value) { return date }
    let plain = ISO8601DateFormatter()
    plain.formatOptions = [.withInternetDateTime]
    return try XCTUnwrap(plain.date(from: value), value)
}
