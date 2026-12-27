import Foundation

// RN scheduledTaskPresentation.ts:65-175,208-238,253-264; operationalRoutines.ts:43-61;
// packages/goat2-client/src/shared/scheduledTaskRun.ts:9-39; scheduledTaskTimeZone.ts:10-21.
enum ScheduledTaskPresentation {
    struct Confirmation {
        let title: String
        let message: String
        let confirm: String
        let cancel: String
    }

    static var weekdayItems: [(index: Int, shortLabel: String, fullLabel: String)] { [
        (1, GoatL10n.sourceText("Mon"), GoatL10n.sourceText("Monday")),
        (2, GoatL10n.sourceText("Tue"), GoatL10n.sourceText("Tuesday")),
        (3, GoatL10n.sourceText("Wed"), GoatL10n.sourceText("Wednesday")),
        (4, GoatL10n.sourceText("Thu"), GoatL10n.sourceText("Thursday")),
        (5, GoatL10n.sourceText("Fri"), GoatL10n.sourceText("Friday")),
        (6, GoatL10n.sourceText("Sat"), GoatL10n.sourceText("Saturday")),
        (0, GoatL10n.sourceText("Sun"), GoatL10n.sourceText("Sunday")),
    ] }

    static func confirmation(title: String, machine: String) -> Confirmation {
        Confirmation(title: GoatL10n.sourceText("Run routine on \(machine)?"), message: GoatL10n.sourceText("Start “\(title)” now on \(machine)?"),
                     confirm: GoatL10n.sourceText("Run on \(machine)"), cancel: GoatL10n.sourceText("Cancel"))
    }

    static func interval(milliseconds: Int) -> String {
        let units: [IntervalUnit] = [.week, .day, .hour, .minute, .second, .millisecond]
        var remaining = milliseconds
        var parts: [String] = []
        for unit in units {
            let size = unit.rawValue
            let count = remaining / size
            if count == 0 { continue }
            if count == 1 && remaining == milliseconds && remaining == size { return unit.every }
            parts.append(unit.counted(count))
            remaining %= size
        }
        return GoatL10n.sourceText("Every \(parts.joined(separator: " "))")
    }

    /// The parts of an interval, each worth its raw value in milliseconds.
    private enum IntervalUnit: Int {
        case week = 604_800_000, day = 86_400_000, hour = 3_600_000, minute = 60_000, second = 1_000, millisecond = 1

        var every: String {
            switch self {
            case .week: GoatL10n.sourceText("Every week")
            case .day: GoatL10n.sourceText("Every day")
            case .hour: GoatL10n.sourceText("Every hour")
            case .minute: GoatL10n.sourceText("Every minute")
            case .second: GoatL10n.sourceText("Every second")
            case .millisecond: GoatL10n.sourceText("Every millisecond")
            }
        }

        func counted(_ count: Int) -> String {
            switch self {
            case .week: count == 1 ? GoatL10n.sourceText("1 week") : GoatL10n.sourceText("\(count) weeks")
            case .day: count == 1 ? GoatL10n.sourceText("1 day") : GoatL10n.sourceText("\(count) days")
            case .hour: count == 1 ? GoatL10n.sourceText("1 hour") : GoatL10n.sourceText("\(count) hours")
            case .minute: count == 1 ? GoatL10n.sourceText("1 minute") : GoatL10n.sourceText("\(count) minutes")
            case .second: count == 1 ? GoatL10n.sourceText("1 second") : GoatL10n.sourceText("\(count) seconds")
            case .millisecond: count == 1 ? GoatL10n.sourceText("1 millisecond") : GoatL10n.sourceText("\(count) milliseconds")
            }
        }
    }

    static func run(_ task: GoatScheduledTask) -> (label: String, error: String?) {
        guard let run = task.lastRun else {
            let label: String
            switch task.lastRunStatus {
            case "succeeded": label = GoatL10n.sourceText("Dispatched (legacy)")
            case "never": label = GoatL10n.sourceText("Not run")
            case "failed": label = GoatL10n.sourceText("Failed")
            default: label = GoatL10n.sourceText("Outcome unavailable")
            }
            return (label, task.lastRunError)
        }
        let label: String
        switch run.status {
        case "dispatching": label = GoatL10n.sourceText("Dispatching")
        case "queued": label = GoatL10n.sourceText("Queued")
        case "running": label = GoatL10n.sourceText("Running")
        case "completed": label = GoatL10n.sourceText("Completed")
        case "failed": label = run.dispatchStatus == "failed" ? GoatL10n.sourceText("Dispatch failed") : GoatL10n.sourceText("Failed")
        case "interrupted": label = GoatL10n.sourceText("Interrupted")
        case "cancelled": label = GoatL10n.sourceText("Cancelled")
        case "rolled_back": label = GoatL10n.sourceText("Rolled back")
        default: label = GoatL10n.sourceText("Outcome unavailable")
        }
        return (label, task.lastRunError == run.status ? nil : task.lastRunError)
    }

    static func summary(task: GoatScheduledTask, timeZone: String?, now: Date) -> String {
        var parts = [schedule(task: task, timeZone: timeZone), run(task).label]
        if task.enabled, let value = task.nextRunAt { parts.append(nextRun(value, now: now)) }
        return parts.joined(separator: " · ")
    }

    /// RN EnvironmentTasks row subtitle (SettingsScheduledTasksRouteScreen.tsx:1334-1339).
    static func crudSummary(task: GoatScheduledTask, timeZone: String?, now: Date) -> String {
        var parts = [schedule(task: task, timeZone: timeZone), run(task).label]
        if !task.enabled {
            parts.append(GoatL10n.sourceText("Paused"))
        } else if let value = task.nextRunAt {
            parts.append(nextRun(value, now: now))
        }
        return parts.joined(separator: " · ")
    }

    static func repeatLabel(weekdays: [Int]) -> String {
        let selected = Set(weekdays)
        if selected.isEmpty { return GoatL10n.sourceText("Choose days") }
        if selected.count == 7 { return GoatL10n.sourceText("Every day") }
        if selected == Set([1, 2, 3, 4, 5]) { return GoatL10n.sourceText("Weekdays") }
        return weekdayItems.filter { selected.contains($0.index) }.map(\.shortLabel).joined(separator: ", ")
    }

    /// The phone's own formats, or those of the app's language when the person chose another one, so a weekday and the
    /// sentence around it are in one language.
    private static var formatLocale: Locale {
        let app = GoatL10n.activeLocale
        return Locale.current.language.languageCode == app.language.languageCode ? .current : app
    }

    static func formatTimeOfDay(_ time: String) -> String {
        let pieces = time.split(separator: ":").compactMap { Int($0) }
        guard pieces.count == 2 else { return time }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(secondsFromGMT: 0)!
        guard let date = calendar.date(from: DateComponents(year: 2000, month: 1, day: 1, hour: pieces[0], minute: pieces[1])) else {
            return time
        }
        let formatter = DateFormatter()
        formatter.locale = formatLocale
        formatter.timeZone = calendar.timeZone
        formatter.setLocalizedDateFormatFromTemplate("jm")
        return formatter.string(from: date)
    }

    static func timeZoneLabel(_ timeZone: String?, referenceDate: Date? = nil) -> String? {
        guard let timeZone else { return nil }
        if ["Etc/UTC", "UTC", "GMT"].contains(timeZone) { return "UTC" }
        guard let zone = TimeZone(identifier: timeZone) else { return nil }
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US")
        formatter.timeZone = zone
        formatter.dateFormat = referenceDate == nil ? "v" : "z"
        return formatter.string(from: referenceDate ?? Date())
    }

    /// "GitHub · pull request" (web settings.routines.schedule.appEvent).
    static func appEvent(_ event: GoatScheduledTaskAppEvent) -> String {
        let provider = event.provider == "github" ? "GitHub" : event.provider.prefix(1).uppercased() + event.provider.dropFirst()
        return [provider, event.eventType.replacingOccurrences(of: "_", with: " ")].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    static func schedule(task: GoatScheduledTask, timeZone: String?) -> String {
        if let event = task.appEvent { return appEvent(event) }
        switch task.schedule {
        case .webhook: return GoatL10n.sourceText("On webhook")
        case let .interval(milliseconds): return interval(milliseconds: milliseconds)
        case let .fixedTime(time, weekdays):
            let selected = Set(weekdays ?? [])
            let days = (selected.isEmpty || selected.count == 7) ? GoatL10n.sourceText("Every day") : repeatLabel(weekdays: Array(selected))
            let formatted = formatTimeOfDay(time)
            var output = GoatL10n.sourceText("\(days) at \(formatted)")
            // RN scheduleTimeZoneLabel (scheduledTaskTimeZone.ts:10-21): UTC names come first, then the zone name at
            // the next run; an unreadable run date or zone gives no label.
            if let timeZone, ["Etc/UTC", "UTC", "GMT"].contains(timeZone) {
                output += " UTC"
            } else if let timeZone, TimeZone(identifier: timeZone) != nil {
                let reference = task.nextRunAt.flatMap(parseDate)
                if task.nextRunAt == nil || reference != nil, let label = timeZoneLabel(timeZone, referenceDate: reference) {
                    output += " \(label)"
                }
            }
            return output
        }
    }

    private static func parseDate(_ string: String) -> Date? {
        let formatter = ISO8601DateFormatter()
        let normalized = string.range(of: #"(Z|[+-]\d{2}:?\d{2})$"#, options: [.regularExpression, .caseInsensitive]) == nil ? string + "Z" : string
        if let date = formatter.date(from: normalized) { return date }
        formatter.formatOptions.insert(.withFractionalSeconds)
        return formatter.date(from: normalized)
    }

    static func nextRun(_ value: String, now: Date) -> String {
        guard let next = parseDate(value) else { return GoatL10n.sourceText("Next run unavailable") }
        let remaining = next.timeIntervalSince(now)
        if remaining <= 0 { return GoatL10n.sourceText("Next run due") }
        let calendar = Calendar.current
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: now), to: calendar.startOfDay(for: next)).day ?? 0
        if days == 0 {
            if remaining < 60 { return GoatL10n.sourceText("Next run in less than a minute") }
            let isMinute = remaining < 3600
            let count = Int((remaining / (isMinute ? 60 : 3600)).rounded())
            if isMinute { return count == 1 ? GoatL10n.sourceText("Next run in 1 minute") : GoatL10n.sourceText("Next run in \(count) minutes") }
            return count == 1 ? GoatL10n.sourceText("Next run in 1 hour") : GoatL10n.sourceText("Next run in \(count) hours")
        }
        let timeFormatter = DateFormatter()
        timeFormatter.locale = formatLocale
        timeFormatter.dateStyle = .none
        timeFormatter.timeStyle = .short
        let time = timeFormatter.string(from: next)
        if days == 1 { return GoatL10n.sourceText("Next run tomorrow at \(time)") }
        let formatter = DateFormatter()
        formatter.locale = formatLocale
        if days <= 7 { formatter.setLocalizedDateFormatFromTemplate("EEEE"); return GoatL10n.sourceText("Next run next \(formatter.string(from: next)) at \(time)") }
        formatter.setLocalizedDateFormatFromTemplate(calendar.component(.year, from: now) == calendar.component(.year, from: next) ? "MMM d" : "MMM d y")
        return GoatL10n.sourceText("Next run \(formatter.string(from: next)) at \(time)")
    }
}
