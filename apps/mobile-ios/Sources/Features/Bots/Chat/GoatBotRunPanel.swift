import Foundation

// RN run times and the run panel's header line (goat2-client runtime/scheduledTasks/routineRuns.ts:142-195,
// apps/mobile/src/features/goat-bot/MobileRoutineRunStrip.tsx:112-123).

extension GoatBotClock {
    /// RN routineRunTime: short month and day, a comma, then the time in the device's hour cycle ("Dec 19, 9:05 AM").
    public func runTime(_ date: Date) -> String {
        "\(formatted(date, template: "MMMd")), \(runClockTime(date))"
    }

    /// RN routineRunFinished: "finished {time}" on the day the run started, with its date otherwise; nil while it runs.
    public func runFinished(requestedAt: Date, completedAt: Date?, locale wording: Locale = GoatL10n.activeLocale) -> String? {
        guard let completedAt else { return nil }
        let sameDay = calendar.isDate(requestedAt, inSameDayAs: completedAt)
        return BotL10n.chatRunFinished(sameDay ? runClockTime(completedAt) : runTime(completedAt), wording)
    }

    /// RN runTime's clock: a 24-hour locale reads "09:00", a 12-hour one "9:00 AM" (routineRuns.ts:157-160).
    func runClockTime(_ date: Date) -> String {
        let cycle = DateFormatter.dateFormat(fromTemplate: "j", options: 0, locale: locale) ?? "h"
        let twentyFour = cycle.contains("H") || cycle.contains("k")
        return formatted(date, template: twentyFour ? "HHmm" : "hmm")
    }

    private func formatted(_ date: Date, template: String) -> String {
        let formatter = DateFormatter()
        formatter.calendar = calendar
        formatter.timeZone = calendar.timeZone
        formatter.locale = locale
        formatter.setLocalizedDateFormatFromTemplate(template)
        return formatter.string(from: date)
    }
}

/// RN MobileRoutineRunPanel header: "{Word} · {time}[, finished …][ · {origin}]" (MobileRoutineRunStrip.tsx:118-123).
public func goatBotRunPanelHeader(
    _ run: GoatBotRoutineRun,
    clock: GoatBotClock,
    locale: Locale = GoatL10n.activeLocale
) -> String {
    let runWord = run.localizedWord(locale: locale)
    let word = runWord.prefix(1).uppercased() + runWord.dropFirst()
    let finished = clock.runFinished(requestedAt: run.requestedAt, completedAt: run.completedAt, locale: locale)
        .map { ", \($0)" } ?? ""
    let origin = run.origin.map { " · \($0.localizedLabel(locale: locale))" } ?? ""
    return "\(word) · \(clock.runTime(run.requestedAt))\(finished)\(origin)"
}
