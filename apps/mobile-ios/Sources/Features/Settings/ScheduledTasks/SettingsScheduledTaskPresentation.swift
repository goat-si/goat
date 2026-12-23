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

    static let weekdayItems: [(index: Int, shortLabel: String, fullLabel: String)] = [
        (1, "Mon", "Monday"),
        (2, "Tue", "Tuesday"),
        (3, "Wed", "Wednesday"),
        (4, "Thu", "Thursday"),
        (5, "Fri", "Friday"),
        (6, "Sat", "Saturday"),
        (0, "Sun", "Sunday"),
    ]

    static func confirmation(title: String, machine: String) -> Confirmation {
        Confirmation(title: "Run routine on \(machine)?", message: "Start “\(title)” now on \(machine)?",
                     confirm: "Run on \(machine)", cancel: "Cancel")
    }

    static func interval(milliseconds: Int) -> String {
        let units: [(Int, String)] = [(604_800_000, "week"), (86_400_000, "day"), (3_600_000, "hour"),
                                      (60_000, "minute"), (1_000, "second"), (1, "millisecond")]
        var remaining = milliseconds
        var parts: [String] = []
        for (size, name) in units {
            let count = remaining / size
            if count == 0 { continue }
            if count == 1 && remaining == milliseconds && remaining == size { return "Every \(name)" }
            parts.append("\(count) \(name)\(count == 1 ? "" : "s")")
            remaining %= size
        }
        return "Every \(parts.joined(separator: " "))"
    }

    static func run(_ task: GoatScheduledTask) -> (label: String, error: String?) {
        guard let run = task.lastRun else {
            let label: String
            switch task.lastRunStatus {
            case "succeeded": label = "Dispatched (legacy)"
            case "never": label = "Not run"
            case "failed": label = "Failed"
            default: label = "Outcome unavailable"
            }
            return (label, task.lastRunError)
        }
        let label: String
        switch run.status {
        case "dispatching": label = "Dispatching"
        case "queued": label = "Queued"
        case "running": label = "Running"
        case "completed": label = "Completed"
        case "failed": label = run.dispatchStatus == "failed" ? "Dispatch failed" : "Failed"
        case "interrupted": label = "Interrupted"
        case "cancelled": label = "Cancelled"
        case "rolled_back": label = "Rolled back"
        default: label = "Outcome unavailable"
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
            parts.append("Paused")
        } else if let value = task.nextRunAt {
            parts.append(nextRun(value, now: now))
        }
        return parts.joined(separator: " · ")
    }

    static func repeatLabel(weekdays: [Int]) -> String {
        let selected = Set(weekdays)
        if selected.isEmpty { return "Choose days" }
        if selected.count == 7 { return "Every day" }
        if selected == Set([1, 2, 3, 4, 5]) { return "Weekdays" }
        return weekdayItems.filter { selected.contains($0.index) }.map(\.shortLabel).joined(separator: ", ")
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
        case .webhook: return "On webhook"
        case let .interval(milliseconds): return interval(milliseconds: milliseconds)
        case let .fixedTime(time, weekdays):
            let selected = Set(weekdays ?? [])
            let days = (selected.isEmpty || selected.count == 7) ? "Every day" : repeatLabel(weekdays: Array(selected))
            let formatted = formatTimeOfDay(time)
            var output = "\(days) at \(formatted)"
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
        guard let next = parseDate(value) else { return "Next run unavailable" }
        let remaining = next.timeIntervalSince(now)
        if remaining <= 0 { return "Next run due" }
        let calendar = Calendar.current
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: now), to: calendar.startOfDay(for: next)).day ?? 0
        if days == 0 {
            if remaining < 60 { return "Next run in less than a minute" }
            let isMinute = remaining < 3600
            let count = Int((remaining / (isMinute ? 60 : 3600)).rounded())
            let unit = isMinute ? "minute" : "hour"
            return "Next run in \(count) \(unit)\(count == 1 ? "" : "s")"
        }
        let time = DateFormatter.localizedString(from: next, dateStyle: .none, timeStyle: .short)
        if days == 1 { return "Next run tomorrow at \(time)" }
        let formatter = DateFormatter()
        if days <= 7 { formatter.setLocalizedDateFormatFromTemplate("EEEE"); return "Next run next \(formatter.string(from: next)) at \(time)" }
        formatter.setLocalizedDateFormatFromTemplate(calendar.component(.year, from: now) == calendar.component(.year, from: next) ? "MMM d" : "MMM d y")
        return "Next run \(formatter.string(from: next)) at \(time)"
    }
}
