import Foundation

// The fields read by OperationalRoutinesSection.tsx:40-114 and 147-205, from
// packages/contracts/src/scheduledTask.ts:196-202,218-238 and ScheduledTask.
public enum GoatScheduledTaskSchedule: Equatable, Sendable {
    case interval(everyMilliseconds: Int)
    case fixedTime(timeOfDay: String, weekdays: [Int]?)
    case webhook
}

public struct GoatScheduledTaskRun: Equatable, Sendable {
    public var status: String
    public var dispatchStatus: String
    public init(status: String, dispatchStatus: String) {
        self.status = status
        self.dispatchStatus = dispatchStatus
    }
}

public struct GoatScheduledTask: Identifiable, Equatable, Sendable {
    public var id: String
    public var projectID: String
    public var title: String
    public var enabled: Bool
    public var schedule: GoatScheduledTaskSchedule
    public var nextRunAt: String?
    public var lastRunStatus: String
    public var lastRun: GoatScheduledTaskRun?
    public var lastRunError: String?

    public init(id: String, projectID: String, title: String, enabled: Bool, schedule: GoatScheduledTaskSchedule,
                nextRunAt: String? = nil, lastRunStatus: String = "never", lastRun: GoatScheduledTaskRun? = nil,
                lastRunError: String? = nil) {
        self.id = id
        self.projectID = projectID
        self.title = title
        self.enabled = enabled
        self.schedule = schedule
        self.nextRunAt = nextRunAt
        self.lastRunStatus = lastRunStatus
        self.lastRun = lastRun
        self.lastRunError = lastRunError
    }
}

public struct GoatScheduledTasksResult: Equatable, Sendable {
    public var tasks: [GoatScheduledTask]
    public var timeZone: String?
    public var canToggle: Bool
    public var canRunNow: Bool
    public init(tasks: [GoatScheduledTask], timeZone: String?, canToggle: Bool, canRunNow: Bool) {
        self.tasks = tasks
        self.timeZone = timeZone
        self.canToggle = canToggle
        self.canRunNow = canRunNow
    }
}
