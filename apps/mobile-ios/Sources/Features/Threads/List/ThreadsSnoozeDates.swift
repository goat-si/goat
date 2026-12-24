import Foundation

/// RN custom-snooze mode. The iOS sheet opens on date and time.
public enum ThreadsCustomSnoozeMode: String, CaseIterable, Hashable, Sendable {
    case date
    case duration
}

/// RN duration unit. Days are 24 hours of absolute time, not a local calendar day.
public enum ThreadsSnoozeDurationUnit: String, CaseIterable, Hashable, Sendable {
    case minutes
    case hours
    case days

    public var label: String {
        switch self {
        case .minutes: GoatL10n.sourceText("Minutes")
        case .hours: GoatL10n.sourceText("Hours")
        case .days: GoatL10n.sourceText("Days")
        }
    }

    var milliseconds: Double {
        switch self {
        case .minutes: 60_000
        case .hours: 3_600_000
        case .days: 24 * 3_600_000
        }
    }
}

/// Copy and defaults from the RN iOS custom snooze sheet. Strings that sheet does not show are not included.
public enum ThreadsCustomSnoozeCopy {
    public static var title: String { GoatL10n.sourceText("Custom snooze") }
    public static var cancelAccessibilityLabel: String { GoatL10n.sourceText("Cancel custom snooze") }
    public static var confirmAccessibilityLabel: String { GoatL10n.sourceText("Snooze") }
    public static var modeAccessibilityLabel: String { GoatL10n.sourceText("Snooze mode") }
    public static var dateModeLabel: String { GoatL10n.sourceText("Date and time") }
    public static var durationModeLabel: String { GoatL10n.sourceText("Duration") }
    public static var untilAccessibilityLabel: String { GoatL10n.sourceText("Snooze until") }
    public static var amountAccessibilityLabel: String { GoatL10n.sourceText("Duration amount") }
    public static var unitAccessibilityLabel: String { GoatL10n.sourceText("Duration unit") }
    public static var futureDateMessage: String { GoatL10n.sourceText("Choose a date and time in the future.") }
    public static var positiveDurationMessage: String { GoatL10n.sourceText("Enter a positive duration.") }
    public static let defaultMode = ThreadsCustomSnoozeMode.date
    public static let defaultDurationAmount = 2
    public static let defaultDurationUnit = ThreadsSnoozeDurationUnit.hours
    public static let defaultLeadTime: TimeInterval = 3_600
    public static let minimumDurationAmount = 1
    public static let maximumDurationAmount = 99

    public static func modeLabel(_ mode: ThreadsCustomSnoozeMode) -> String {
        switch mode {
        case .date: dateModeLabel
        case .duration: durationModeLabel
        }
    }

    public static func message(for mode: ThreadsCustomSnoozeMode) -> String {
        switch mode {
        case .date: futureDateMessage
        case .duration: positiveDurationMessage
        }
    }
}

public enum ThreadsCustomSnoozeInput: Equatable, Sendable {
    case date(date: String, time: String)
    case duration(amount: String, unit: ThreadsSnoozeDurationUnit)

    public var mode: ThreadsCustomSnoozeMode {
        switch self {
        case .date: .date
        case .duration: .duration
        }
    }
}

public struct ThreadsCustomSnoozeDecision: Equatable, Sendable {
    public let wake: Date?
    public let errorMessage: String?

    public init(wake: Date?, errorMessage: String?) {
        self.wake = wake
        self.errorMessage = errorMessage
    }
}

/// Gregorian clock matching JavaScript Date local fields, with an injected zone and locale.
public func threadsSnoozeCalendar(timeZone: TimeZone, locale: Locale) -> Calendar {
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = timeZone
    calendar.locale = locale
    return calendar
}

public func localSnoozeDate(_ date: Date, calendar: Calendar) -> String {
    let parts = calendar.dateComponents([.year, .month, .day], from: date)
    guard let year = parts.year, let month = parts.month, let day = parts.day else { return "" }
    return "\(padSnooze(year, 4))-\(padSnooze(month, 2))-\(padSnooze(day, 2))"
}

public func localSnoozeTime(_ date: Date, calendar: Calendar) -> String {
    let parts = calendar.dateComponents([.hour, .minute], from: date)
    guard let hour = parts.hour, let minute = parts.minute else { return "" }
    return "\(padSnooze(hour, 2)):\(padSnooze(minute, 2))"
}

/// RN resolveCustomSnooze. A date must round-trip through local fields, which drops DST gaps and rolled days.
public func resolveCustomSnooze(
    _ input: ThreadsCustomSnoozeInput,
    now: Date,
    calendar: Calendar
) -> Date? {
    let wake: Date?
    switch input {
    case .duration(let amount, let unit):
        wake = resolveSnoozeDuration(amount: amount, unit: unit, now: now)
    case .date(let date, let time):
        wake = parseLocalSnooze(date: date, time: time, calendar: calendar)
    }
    guard let wake, wake.timeIntervalSince1970.isFinite, wake > now else { return nil }
    return wake
}

public func decideCustomSnooze(
    _ input: ThreadsCustomSnoozeInput,
    now: Date,
    calendar: Calendar
) -> ThreadsCustomSnoozeDecision {
    if let wake = resolveCustomSnooze(input, now: now, calendar: calendar) {
        return ThreadsCustomSnoozeDecision(wake: wake, errorMessage: nil)
    }
    return ThreadsCustomSnoozeDecision(
        wake: nil,
        errorMessage: ThreadsCustomSnoozeCopy.message(for: input.mode)
    )
}

/// RN snoozeWakeLabel. Counts absolute clock minutes. The calendar is the injected clock context and does not change the label.
public func snoozeWakeLabel(until: String, now: String, calendar: Calendar, locale: Locale? = nil) -> String {
    guard let wake = parseSnoozeInstant(until), let current = parseSnoozeInstant(now) else { return GoatL10n.sourceText("now", locale: locale) }
    return snoozeWakeLabel(until: wake, now: current, calendar: calendar, locale: locale)
}

public func snoozeWakeLabel(until wake: Date, now: Date, calendar _: Calendar, locale: Locale? = nil) -> String {
    guard let wakeMs = epochMilliseconds(wake), let nowMs = epochMilliseconds(now), wakeMs > nowMs else {
        return GoatL10n.sourceText("now", locale: locale)
    }
    let minutes = max(Int64(1), flooredMinute(wakeMs) - flooredMinute(nowMs))
    if minutes < 60 { return GoatL10n.sourceText("\(minutes)m", locale: locale) }
    if minutes < 24 * 60 { return GoatL10n.sourceText("\((minutes + 59) / 60)h", locale: locale) }
    return GoatL10n.sourceText("\((minutes + 24 * 60 - 1) / (24 * 60))d", locale: locale)
}

private func resolveSnoozeDuration(amount: String, unit: ThreadsSnoozeDurationUnit, now: Date) -> Date? {
    let trimmed = amount.trimmingCharacters(in: .whitespacesAndNewlines)
    guard let value = Double(trimmed), value.isFinite, value > 0 else { return nil }
    let delta = value * unit.milliseconds
    guard delta.isFinite else { return nil }
    let nowMs = now.timeIntervalSince1970 * 1_000
    let wakeMs = nowMs + delta
    // JavaScript Date rejects instants outside about 8.64e15 ms, including 1e300 hours.
    guard wakeMs.isFinite, abs(wakeMs) <= 8.64e15, wakeMs > nowMs else { return nil }
    return Date(timeIntervalSince1970: wakeMs / 1_000)
}

private func parseLocalSnooze(date: String, time: String, calendar: Calendar) -> Date? {
    guard isSnoozeDate(date), isSnoozeTime(time) else { return nil }
    let dateParts = date.split(separator: "-")
    let timeParts = time.split(separator: ":")
    guard dateParts.count == 3, timeParts.count == 2,
          let year = Int(dateParts[0]), let month = Int(dateParts[1]), let day = Int(dateParts[2]),
          let hour = Int(timeParts[0]), let minute = Int(timeParts[1]) else { return nil }
    var components = DateComponents()
    components.year = year
    components.month = month
    components.day = day
    components.hour = hour
    components.minute = minute
    components.second = 0
    components.nanosecond = 0
    guard let wake = calendar.date(from: components) else { return nil }
    guard localSnoozeDate(wake, calendar: calendar) == date,
          localSnoozeTime(wake, calendar: calendar) == time else { return nil }
    return wake
}

private func isSnoozeDate(_ value: String) -> Bool {
    let chars = Array(value)
    guard chars.count == 10, chars[4] == "-", chars[7] == "-" else { return false }
    return chars.enumerated().allSatisfy { index, character in
        index == 4 || index == 7 || isSnoozeASCIIDigit(character)
    }
}

private func isSnoozeTime(_ value: String) -> Bool {
    let chars = Array(value)
    guard chars.count == 5, chars[2] == ":" else { return false }
    return [chars[0], chars[1], chars[3], chars[4]].allSatisfy(isSnoozeASCIIDigit)
}

private func isSnoozeASCIIDigit(_ character: Character) -> Bool {
    character.isASCII && character.isNumber
}

private func padSnooze(_ value: Int, _ width: Int) -> String {
    let digits = String(abs(value))
    let body = digits.count >= width ? digits : String(repeating: "0", count: width - digits.count) + digits
    return value < 0 ? "-" + body : body
}

private func parseSnoozeInstant(_ value: String) -> Date? {
    let fractional = ISO8601DateFormatter()
    fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    if let date = fractional.date(from: value) { return date }
    let plain = ISO8601DateFormatter()
    plain.formatOptions = [.withInternetDateTime]
    return plain.date(from: value)
}

private func epochMilliseconds(_ date: Date) -> Int64? {
    let milliseconds = (date.timeIntervalSince1970 * 1_000).rounded()
    guard milliseconds.isFinite, milliseconds <= Double(Int64.max), milliseconds >= Double(Int64.min) else {
        return nil
    }
    return Int64(milliseconds)
}

private func flooredMinute(_ milliseconds: Int64) -> Int64 {
    let minute = Int64(60_000)
    if milliseconds >= 0 { return milliseconds / minute }
    let quotient = milliseconds / minute
    return milliseconds % minute == 0 ? quotient : quotient - 1
}

