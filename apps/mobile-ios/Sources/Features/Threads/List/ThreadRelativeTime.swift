import SwiftUI

/// RN `relativeTime` (`apps/mobile/src/lib/time.ts:13-30`): "<1m", then whole minutes, hours and days. An unknown or
/// future time reads "<1m".
public enum ThreadRelativeTime {
    /// Without a locale it reads in the language of the app.
    public static func label(since date: Date?, now: Date, locale: Locale? = nil) -> String {
        guard let date else { return GoatL10n.sourceText("<1m", locale: locale) }
        let seconds = max(0, Int(now.timeIntervalSince(date).rounded(.down)))
        if seconds < 60 { return GoatL10n.sourceText("<1m", locale: locale) }
        let minutes = seconds / 60
        if minutes < 60 { return GoatL10n.sourceText("\(minutes)m", locale: locale) }
        let hours = minutes / 60
        if hours < 24 { return GoatL10n.sourceText("\(hours)h", locale: locale) }
        return GoatL10n.sourceText("\(hours / 24)d", locale: locale)
    }

    /// RN `msUntilRelativeTimeChange` (`lib/time.ts:32-44`): when the label next changes, counted in whole minutes,
    /// hours or days from the timestamp, at most a day ahead. Nil for an unknown time.
    public static func nextChange(since date: Date?, now: Date) -> Date? {
        guard let date else { return nil }
        let elapsed = max(0, now.timeIntervalSince(date))
        let unit: TimeInterval = elapsed < 3_600 ? 60 : elapsed < 86_400 ? 3_600 : 86_400
        let next = date.addingTimeInterval((floor(elapsed / unit) + 1) * unit)
        return min(next, now.addingTimeInterval(86_400))
    }
}

/// Redraws a row time exactly when its label changes.
struct ThreadRelativeTimeSchedule: TimelineSchedule {
    let since: Date?

    func entries(from startDate: Date, mode: TimelineScheduleMode) -> Entries {
        Entries(since: since, current: startDate)
    }

    struct Entries: Sequence, IteratorProtocol {
        let since: Date?
        var current: Date?

        mutating func next() -> Date? {
            guard let date = current else { return nil }
            current = ThreadRelativeTime.nextChange(since: since, now: date)
            return date
        }
    }
}
