import Foundation

/// One entry of the host's snooze menu (`HostSettings.snoozePresets`, `crates/goat2-contracts/src/snooze.rs`).
public enum ThreadsSnoozePresetSetting: Sendable, Equatable {
    case after(minutes: Int)
    /// `day` is today, tomorrow or a weekday name; `hour` and `minute` are local clock time.
    case at(day: String, hour: Int, minute: Int)

    /// The host's own default menu, used until its settings arrive (`default_snooze_presets`).
    public static let hostDefaults: [Self] = [
        .after(minutes: 60), .after(minutes: 180),
        .at(day: "today", hour: 18, minute: 0), .at(day: "tomorrow", hour: 9, minute: 0), .at(day: "monday", hour: 9, minute: 0),
    ]

    init?(wire: [String: Any]) {
        switch wire["kind"] as? String {
        case "after":
            guard let minutes = wire["minutes"] as? Int, minutes > 0 else { return nil }
            self = .after(minutes: minutes)
        case "at":
            guard let day = wire["day"] as? String, let time = wire["time"] as? String else { return nil }
            let parts = time.split(separator: ":").compactMap { Int($0) }
            guard parts.count == 2, (0..<24).contains(parts[0]), (0..<60).contains(parts[1]) else { return nil }
            self = .at(day: day, hour: parts[0], minute: parts[1])
        default: return nil
        }
    }

    /// The list in a `settings` frame. A host leaves the key out only when it predates it, so that reads as the default;
    /// an empty list is the person's choice to have no presets.
    static func list(fromSettings settings: [String: Any]) -> [Self] {
        guard let rows = settings["snoozePresets"] as? [[String: Any]] else { return hostDefaults }
        return rows.compactMap(Self.init(wire:))
    }
}

/// Turns the host's presets into menu rows (`packages/goat2-client/src/shared/snoozePresets.ts:66-152`).
public enum ThreadsSnoozePresets {
    private static let weekdays = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"]

    /// Soonest first, one row per wake minute. `now` is floored to the minute, so the rows stay equal within it.
    public static func resolve(
        _ settings: [ThreadsSnoozePresetSetting], now: Date, calendar: Calendar = .current, locale: Locale = GoatL10n.activeLocale
    ) -> [ThreadListSnoozePreset] {
        let minute = Date(timeIntervalSince1970: floor(now.timeIntervalSince1970 / 60) * 60)
        var seen = Set<Date>()
        return settings.compactMap { row($0, now: minute, calendar: calendar, locale: locale) }
            .enumerated().sorted { ($0.element.until, $0.offset) < ($1.element.until, $1.offset) }
            .map(\.element).filter { seen.insert($0.until).inserted }
    }

    private static func row(
        _ setting: ThreadsSnoozePresetSetting, now: Date, calendar: Calendar, locale: Locale
    ) -> ThreadListSnoozePreset? {
        switch setting {
        case .after(let minutes):
            let until = now.addingTimeInterval(Double(minutes) * 60)
            return ThreadListSnoozePreset(
                id: "in-\(duration(minutes, korean: false).replacingOccurrences(of: " ", with: "-"))",
                label: isKorean(locale) ? "\(duration(minutes, korean: true)) 후" : "In \(duration(minutes, korean: false))",
                whenLabel: whenLabel(until, now: now, namesDay: false, calendar: calendar, locale: locale), until: until, minutes: minutes
            )
        case .at(let day, let hour, let minute):
            guard let ahead = daysAhead(day, now: now, calendar: calendar),
                  let date = calendar.date(byAdding: .day, value: ahead, to: now),
                  let until = calendar.date(bySettingHour: hour, minute: minute, second: 0, of: date), until > now else { return nil }
            // "Next week" is the one day label that does not name its day.
            let nextWeek = day == "monday" && ahead > 1
            return ThreadListSnoozePreset(
                id: "at-\(day)-\(hour)-\(minute)", label: dayLabel(day, ahead: ahead, hour: hour, locale: locale),
                whenLabel: whenLabel(until, now: now, namesDay: !nextWeek, calendar: calendar, locale: locale), until: until
            )
        }
    }

    /// Nil for a day a newer host may send; its row is left out.
    private static func daysAhead(_ day: String, now: Date, calendar: Calendar) -> Int? {
        if day == "today" { return 0 }
        if day == "tomorrow" { return 1 }
        guard let target = weekdays.firstIndex(of: day) else { return nil }
        let gap = (target - (calendar.component(.weekday, from: now) - 1) + 7) % 7
        return gap == 0 ? 7 : gap
    }

    /// Follows the real day gap, so a Monday preset on a Sunday reads "Tomorrow".
    private static func dayLabel(_ day: String, ahead: Int, hour: Int, locale: Locale) -> String {
        let korean = isKorean(locale)
        if ahead == 0 {
            if hour < 12 { return korean ? "오늘 아침" : "This morning" }
            return hour < 17 ? (korean ? "오늘 오후" : "This afternoon") : (korean ? "오늘 저녁" : "This evening")
        }
        if ahead == 1 { return korean ? "내일" : "Tomorrow" }
        if day == "monday" { return korean ? "다음 주" : "Next week" }
        let index = weekdays.firstIndex(of: day) ?? 0
        let name = korean ? ["일", "월", "화", "수", "목", "금", "토"][index] + "요일" : day.capitalized
        return ahead == 7 ? (korean ? "다음 \(name)" : "Next \(name)") : name
    }

    /// The largest unit that divides evenly: "3 hours", "90 minutes", "2 days".
    private static func duration(_ minutes: Int, korean: Bool) -> String {
        let (count, en, ko) = minutes % 1440 == 0 ? (minutes / 1440, "day", "일")
            : minutes % 60 == 0 ? (minutes / 60, "hour", "시간") : (minutes, "minute", "분")
        return korean ? "\(count)\(ko)" : "\(count) \(en)\(count == 1 ? "" : "s")"
    }

    private static func whenLabel(_ wake: Date, now: Date, namesDay: Bool, calendar: Calendar, locale: Locale) -> String {
        let formatter = DateFormatter()
        formatter.locale = locale
        formatter.calendar = calendar
        formatter.timeZone = calendar.timeZone
        formatter.setLocalizedDateFormatFromTemplate(namesDay || calendar.isDate(wake, inSameDayAs: now) ? "jmm" : "Ejmm")
        return formatter.string(from: wake)
    }

    private static func isKorean(_ locale: Locale) -> Bool { GoatL10n.isKoreanLocale(locale) }
}
