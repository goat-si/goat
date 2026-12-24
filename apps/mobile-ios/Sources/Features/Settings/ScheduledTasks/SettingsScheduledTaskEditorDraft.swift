import Foundation

public enum SettingsScheduledTaskScheduleMode: String, CaseIterable, Equatable, Hashable, Sendable {
    case fixedTime = "fixed_time"
    case interval = "interval"
    case webhook = "webhook"

    public var label: String {
        switch self {
        case .fixedTime: GoatL10n.sourceText("At a time")
        case .interval: GoatL10n.sourceText("Interval")
        case .webhook: GoatL10n.sourceText("On webhook")
        }
    }
}

public enum SettingsScheduledTaskLeaveGuardAlert: Equatable {
    case saving
    case discardChanges

    public var title: String {
        switch self {
        case .saving: GoatL10n.sourceText("Saving task")
        case .discardChanges: GoatL10n.sourceText("Discard changes?")
        }
    }

    public var message: String {
        switch self {
        case .saving: GoatL10n.sourceText("Wait for the task to finish saving before leaving.")
        case .discardChanges: GoatL10n.sourceText("Your unsaved changes will be lost.")
        }
    }
}

public struct SettingsScheduledTaskEditorDraft: Equatable {
    public var environmentID: String
    public var title: String
    public var prompt: String
    public var projectID: String?
    public var scheduleMode: SettingsScheduledTaskScheduleMode
    public var timeOfDay: String
    public var weekdays: [Int]
    public var intervalMinutes: String
    public var notificationPolicy: String
    public var threadMode = GoatScheduledTaskThreadMode.newThread
    /// The bot whose chat gets every run. Only a new routine can choose one.
    public var botThreadID: String?
    /// The thread a new routine continues.
    public var conversationID: String?
    public var enabled: Bool

    public static func create(environmentID: String, projectID: String?) -> Self {
        Self(
            environmentID: environmentID,
            title: "",
            prompt: "",
            projectID: projectID,
            scheduleMode: .fixedTime,
            timeOfDay: "09:00",
            weekdays: [1, 2, 3, 4, 5],
            intervalMinutes: "15",
            notificationPolicy: GoatScheduledTaskNotificationPolicy.allRuns.rawValue,
            enabled: true
        )
    }

    public static func edit(environmentID: String, task: GoatScheduledTask) -> Self {
        let mode: SettingsScheduledTaskScheduleMode
        var timeOfDay = "09:00"
        var weekdays = [1, 2, 3, 4, 5]
        var intervalMinutes = "15"
        switch task.schedule {
        case let .fixedTime(time, days):
            mode = .fixedTime
            timeOfDay = time
            weekdays = (days?.isEmpty == false) ? Array(Set(days ?? [])).sorted() : [0, 1, 2, 3, 4, 5, 6]
        case let .interval(ms):
            mode = .interval
            let minutes = Double(ms) / 60_000.0
            if minutes.rounded() == minutes, let whole = Int(exactly: minutes) {
                intervalMinutes = String(whole)
            } else {
                intervalMinutes = String(minutes)
            }
        case .webhook:
            mode = .webhook
        }
        return Self(
            environmentID: environmentID,
            title: task.title,
            prompt: task.prompt,
            projectID: task.projectID,
            scheduleMode: mode,
            timeOfDay: timeOfDay,
            weekdays: weekdays,
            intervalMinutes: intervalMinutes,
            notificationPolicy: task.notificationPolicy,
            threadMode: task.threadMode,
            enabled: task.enabled
        )
    }

    public func normalizedForDiff() -> Self {
        var copy = self
        copy.weekdays = Array(Set(weekdays)).sorted()
        return copy
    }

    public func scheduleMatches(_ other: Self) -> Bool {
        let lhs = normalizedForDiff()
        let rhs = other.normalizedForDiff()
        return lhs.scheduleMode == rhs.scheduleMode
            && lhs.timeOfDay == rhs.timeOfDay
            && lhs.weekdays == rhs.weekdays
            && lhs.intervalMinutes == rhs.intervalMinutes
    }

    /// Upper bound matching JS `Number.MAX_SAFE_INTEGER` (2^53 - 1) used by RN `scheduledTaskDraft.ts:176`,
    /// clamped to `Int.max` so Double-to-Int conversion can never trap on huge finite intervals.
    public static let maxSafeIntervalMilliseconds: Int = min(Int.max, 9_007_199_254_740_991)

    public static func parseIntervalMinutes(_ value: String) -> Double {
        let cleaned = value.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: ",", with: ".")
        return Double(cleaned) ?? .nan
    }

    /// RN `scheduleFromDraft` (scheduledTaskDraft.ts:127-191).
    public func buildSchedule() -> GoatScheduledTaskSchedule? {
        switch scheduleMode {
        case .webhook:
            return .webhook
        case .interval:
            let minutes = Self.parseIntervalMinutes(intervalMinutes)
            guard minutes.isFinite, minutes >= 1 else { return nil }
            let rawMs = (minutes * 60_000.0).rounded()
            guard rawMs.isFinite,
                  rawMs >= 60_000,
                  rawMs <= Double(Self.maxSafeIntervalMilliseconds),
                  let everyMs = Int(exactly: rawMs),
                  everyMs >= 60_000,
                  everyMs <= Self.maxSafeIntervalMilliseconds else {
                return nil
            }
            return .interval(everyMilliseconds: everyMs)
        case .fixedTime:
            let sortedDays = Array(Set(weekdays)).sorted()
            guard !sortedDays.isEmpty,
                  sortedDays.allSatisfy({ (0...6).contains($0) }),
                  timeOfDay.range(of: #"^([01]?\d|2[0-3]):[0-5]\d$"#, options: .regularExpression) != nil else {
                return nil
            }
            return .fixedTime(timeOfDay: timeOfDay, weekdays: sortedDays.count == 7 ? nil : sortedDays)
        }
    }
}
