import Foundation

/// EN/KO copy for board times, reply links and finished attention items.
public enum ThreadBoardL10n {
    private static func pick(_ en: String, ko: String, _ locale: Locale) -> String {
        GoatL10n.isKoreanLocale(locale) ? ko : en
    }

    public static func finishedTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Finished or left", ko: "완료했거나 나간 에이전트", locale)
    }

    public static func clearAll(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Clear all", ko: "모두 지우기", locale)
    }

    public static func clearing(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Clearing…", ko: "지우는 중…", locale)
    }

    public static func clearAllLabel(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Clear all \(count) items from agents that finished or left", ko: "완료했거나 나간 에이전트의 항목 \(count)개 모두 지우기", locale)
    }

    public static func replyTo(_ seq: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Reply to #\(seq)", ko: "#\(seq)에 답장", locale)
    }

    public static func jumpTo(_ seq: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Go to #\(seq)", ko: "#\(seq)(으)로 이동", locale)
    }

    public static func replyUnavailable(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Reply to an update that is not shown", ko: "표시되지 않은 업데이트에 답장", locale)
    }

    /// The time today, the date and time before. It does not go stale, so nothing has to redraw it.
    public static func time(
        _ date: Date, now: Date = Date(), locale: Locale = GoatL10n.activeLocale, calendar: Calendar = .current
    ) -> String {
        var style = calendar.isDate(date, inSameDayAs: now)
            ? Date.FormatStyle(date: .omitted, time: .shortened)
            : calendar.isDate(date, equalTo: now, toGranularity: .year)
                ? Date.FormatStyle().month(.abbreviated).day().hour().minute()
                : Date.FormatStyle(date: .abbreviated, time: .shortened)
        style.locale = locale
        style.calendar = calendar
        style.timeZone = calendar.timeZone
        return date.formatted(style)
    }

    public static func time(of post: ThreadBoardPost, now: Date = Date(), locale: Locale = GoatL10n.activeLocale) -> String {
        post.createdAt.map { time($0, now: now, locale: locale) } ?? post.timestampLabel
    }
}
