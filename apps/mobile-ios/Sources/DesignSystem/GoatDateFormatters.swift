import Foundation

/// Shared locale-aware date, time, weekday, and relative-status formatters keyed on `GoatL10n.activeLocale`.
/// Eliminates mixed Korean/English date strings (`"Today"` above `"목요일"`, `"Sun, Dec 20, 2026"` in Korean,
/// `"Updated 12월 20일"`, hardcoded `"3 PM"` / `en_US_POSIX` display formatters).
public enum GoatDateFormatters {
    /// Resolves the effective formatting locale (explicit caller locale, else `GoatL10n.activeLocale`).
    public static func resolvedLocale(_ locale: Locale? = nil) -> Locale {
        locale ?? GoatL10n.activeLocale
    }

    /// Formats a `yyyy-MM-dd` ISO calendar day as a localized short month+day (e.g. `"Dec 20"` in `en`, `"12월 20일"` in `ko`).
    public static func shortMonthDay(
        isoDay: String,
        locale: Locale? = nil,
        timeZone: TimeZone = .gmt
    ) -> String {
        guard let date = parseISODay(isoDay, timeZone: timeZone) else { return isoDay }
        return shortMonthDay(date, locale: locale, timeZone: timeZone)
    }

    /// Formats a `Date` as a localized short month+day (e.g. `"Dec 20"` in `en`, `"12월 20일"` in `ko`).
    public static func shortMonthDay(
        _ date: Date,
        locale: Locale? = nil,
        timeZone: TimeZone = .current
    ) -> String {
        let effectiveLocale = resolvedLocale(locale)
        let formatter = DateFormatter()
        formatter.calendar = gregorianCalendar(timeZone: timeZone, locale: effectiveLocale)
        formatter.timeZone = timeZone
        formatter.locale = effectiveLocale
        if isEnglish(effectiveLocale) {
            formatter.dateFormat = "MMM d"
        } else {
            formatter.setLocalizedDateFormatFromTemplate("MMMd")
        }
        return formatter.string(from: date)
    }

    /// Formats a `yyyy-MM-dd` ISO calendar day as a localized full weekday+date
    /// (e.g. `"Sun, Dec 20, 2026"` in `en`, `"2026년 12월 20일 (일)"` in `ko`).
    public static func longWeekdayDate(
        isoDay: String,
        locale: Locale? = nil,
        timeZone: TimeZone = .gmt
    ) -> String {
        guard let date = parseISODay(isoDay, timeZone: timeZone) else { return isoDay }
        return longWeekdayDate(date, locale: locale, timeZone: timeZone)
    }

    /// Formats a `Date` as a localized full weekday+date.
    public static func longWeekdayDate(
        _ date: Date,
        locale: Locale? = nil,
        timeZone: TimeZone = .current
    ) -> String {
        let effectiveLocale = resolvedLocale(locale)
        let formatter = DateFormatter()
        formatter.calendar = gregorianCalendar(timeZone: timeZone, locale: effectiveLocale)
        formatter.timeZone = timeZone
        formatter.locale = effectiveLocale
        if isEnglish(effectiveLocale) {
            formatter.dateFormat = "EEE, MMM d, yyyy"
        } else {
            formatter.setLocalizedDateFormatFromTemplate("EEEMMMdyyyy")
        }
        return formatter.string(from: date)
    }

    /// Formats an hour tick label in the active locale (e.g. `"3 PM"` in `en`, `"오후 3시"` in `ko`).
    public static func shortHour(
        _ date: Date,
        locale: Locale? = nil,
        timeZone: TimeZone = .current
    ) -> String {
        let effectiveLocale = resolvedLocale(locale)
        let formatter = DateFormatter()
        formatter.calendar = gregorianCalendar(timeZone: timeZone, locale: effectiveLocale)
        formatter.timeZone = timeZone
        formatter.locale = effectiveLocale
        if isEnglish(effectiveLocale) {
            formatter.dateFormat = "h a"
        } else {
            formatter.setLocalizedDateFormatFromTemplate("j")
        }
        return formatter.string(from: date)
    }

    /// Localized day stamp label (`Today`/`Yesterday` -> `"오늘"`/`"어제"` in Korean, weekday within 6 days, else short date).
    public static func dayLabel(
        _ date: Date,
        now: Date,
        calendar: Calendar = .current,
        locale: Locale? = nil
    ) -> String {
        let effectiveLocale = resolvedLocale(locale)
        let days = calendar.dateComponents(
            [.day],
            from: calendar.startOfDay(for: date),
            to: calendar.startOfDay(for: now)
        ).day ?? 0
        if days == 0 {
            return GoatTypography.isKoreanLocale(effectiveLocale) ? "오늘" : "Today"
        }
        if days == 1 {
            return GoatTypography.isKoreanLocale(effectiveLocale) ? "어제" : "Yesterday"
        }
        let template = (days > 1 && days <= 6) ? "EEEE" : "EEEMMMd"
        return cachedDayString(
            date,
            calendar: calendar,
            locale: effectiveLocale,
            template: template
        )
    }

    private static let formatterLock = NSLock()
    nonisolated(unsafe) private static var dayFormatters: [String: DateFormatter] = [:]

    private static func cachedDayString(
        _ date: Date,
        calendar: Calendar,
        locale: Locale,
        template: String
    ) -> String {
        let key = "\(calendar.identifier)|\(calendar.timeZone.identifier)|\(locale.identifier)|\(template)"
        return formatterLock.withLock {
            if let existing = dayFormatters[key] {
                return existing.string(from: date)
            }
            let formatter = DateFormatter()
            formatter.calendar = calendar
            formatter.timeZone = calendar.timeZone
            formatter.locale = locale
            formatter.setLocalizedDateFormatFromTemplate(template)
            if dayFormatters.count > 32 {
                dayFormatters.removeAll(keepingCapacity: true)
            }
            dayFormatters[key] = formatter
            return formatter.string(from: date)
        }
    }

    /// Localized `"Updated <relative>"` label without mixing English `"Updated"` with Korean timestamps.
    public static func updatedRelativeLabel(
        _ relativeTime: String,
        locale: Locale? = nil
    ) -> String {
        let effectiveLocale = resolvedLocale(locale)
        if GoatTypography.isKoreanLocale(effectiveLocale) {
            return "\(relativeTime) 업데이트"
        }
        return "Updated \(relativeTime)"
    }

    /// Localized short weekday symbols starting from Sunday (`0...6`).
    public static func shortWeekdaySymbols(locale: Locale? = nil) -> [String] {
        let effectiveLocale = resolvedLocale(locale)
        var calendar = Calendar(identifier: .gregorian)
        calendar.locale = effectiveLocale
        let symbols = calendar.shortWeekdaySymbols
        return symbols.count == 7 ? symbols : ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]
    }

    /// Localized short month symbols (`0...11`).
    public static func shortMonthSymbols(locale: Locale? = nil) -> [String] {
        let effectiveLocale = resolvedLocale(locale)
        var calendar = Calendar(identifier: .gregorian)
        calendar.locale = effectiveLocale
        let symbols = calendar.shortMonthSymbols
        return symbols.count == 12 ? symbols : ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
    }

    // MARK: - Private Helpers

    private static func isEnglish(_ locale: Locale) -> Bool {
        if let code = locale.language.languageCode?.identifier.lowercased() {
            return code == "en"
        }
        let id = locale.identifier.lowercased()
        return id == "en" || id.hasPrefix("en_") || id.hasPrefix("en-")
    }

    private static func gregorianCalendar(timeZone: TimeZone, locale: Locale) -> Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        calendar.locale = locale
        return calendar
    }

    private static func parseISODay(_ day: String, timeZone: TimeZone) -> Date? {
        let parts = day.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 3, (1...12).contains(parts[1]), (1...31).contains(parts[2]) else {
            return nil
        }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        return calendar.date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2], hour: 12))
    }
}
