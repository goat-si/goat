import Foundation

// Fields from RN OperationalRoutinesSection.tsx:40-114, SettingsScheduledTasksRouteScreen.tsx:580-1405,
// hostRoutineCrud.ts:21-143, and packages/client-runtime/src/goat2/scheduledTasksMethods.ts:655-813.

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

public struct GoatScheduledTaskProject: Identifiable, Equatable, Hashable, Sendable {
    public var id: String
    public var title: String
    public init(id: String, title: String) {
        self.id = id
        self.title = title
    }
}

public struct GoatScheduledTaskWebhookDetails: Equatable, Sendable {
    public var path: String?
    public var url: String?
    public var signatureConfigured: Bool
    public var hasSecret: Bool

    public init(path: String? = nil, url: String? = nil, signatureConfigured: Bool = false, hasSecret: Bool = false) {
        self.path = path
        self.url = url
        self.signatureConfigured = signatureConfigured
        self.hasSecret = hasSecret
    }
}

public enum GoatScheduledTaskNotificationPolicy: String, CaseIterable, Equatable, Hashable, Sendable {
    case allRuns = "all_runs"
    case failedRunsOnly = "failed_runs_only"
    case importantUpdates = "important_updates"
}

public struct GoatScheduledTask: Identifiable, Equatable, Sendable {
    public var id: String
    public var projectID: String
    public var title: String
    public var prompt: String
    public var enabled: Bool
    public var schedule: GoatScheduledTaskSchedule
    public var notificationPolicy: String
    public var threadID: String?
    public var goatBotRoutine: Bool
    public var webhook: GoatScheduledTaskWebhookDetails?
    public var nextRunAt: String?
    public var lastRunStatus: String
    public var lastRun: GoatScheduledTaskRun?
    public var lastRunError: String?

    public init(
        id: String,
        projectID: String,
        title: String,
        prompt: String = "",
        enabled: Bool,
        schedule: GoatScheduledTaskSchedule,
        notificationPolicy: String = GoatScheduledTaskNotificationPolicy.allRuns.rawValue,
        threadID: String? = nil,
        goatBotRoutine: Bool = false,
        webhook: GoatScheduledTaskWebhookDetails? = nil,
        nextRunAt: String? = nil,
        lastRunStatus: String = "never",
        lastRun: GoatScheduledTaskRun? = nil,
        lastRunError: String? = nil
    ) {
        self.id = id
        self.projectID = projectID
        self.title = title
        self.prompt = prompt
        self.enabled = enabled
        self.schedule = schedule
        self.notificationPolicy = notificationPolicy
        self.threadID = threadID
        self.goatBotRoutine = goatBotRoutine
        self.webhook = webhook
        self.nextRunAt = nextRunAt
        self.lastRunStatus = lastRunStatus
        self.lastRun = lastRun
        self.lastRunError = lastRunError
    }
}

public struct GoatScheduledTasksResult: Equatable, Sendable {
    public var tasks: [GoatScheduledTask]
    public var projects: [GoatScheduledTaskProject]
    public var timeZone: String?
    public var canToggle: Bool
    public var canRunNow: Bool
    /// `host_status.mobileRoutineCrud` (RN hostRoutineCrud.ts:21-42). Nil or false keeps the operational view.
    public var mobileRoutineCrud: Bool?
    /// Owner phone holding `settings:write` + `orchestration:operate` (RN SettingsScheduledTasksRouteScreen.tsx:224-231,1226-1229).
    public var canWrite: Bool

    public init(
        tasks: [GoatScheduledTask],
        projects: [GoatScheduledTaskProject] = [],
        timeZone: String?,
        canToggle: Bool,
        canRunNow: Bool,
        mobileRoutineCrud: Bool? = nil,
        canWrite: Bool = false
    ) {
        self.tasks = tasks
        self.projects = projects
        self.timeZone = timeZone
        self.canToggle = canToggle
        self.canRunNow = canRunNow
        self.mobileRoutineCrud = mobileRoutineCrud
        self.canWrite = canWrite
    }
}

/// Payload for `create_scheduled_task` (RN scheduledTasksMethods.ts:716-726).
public struct GoatScheduledTaskCreateInput: Equatable, Sendable {
    public var projectID: String
    public var title: String
    public var prompt: String
    public var schedule: GoatScheduledTaskSchedule
    public var enabled: Bool
    public var notificationPolicy: String?
    public var boundThreadID: String?

    public init(
        projectID: String,
        title: String,
        prompt: String,
        schedule: GoatScheduledTaskSchedule,
        enabled: Bool,
        notificationPolicy: String? = nil,
        boundThreadID: String? = nil
    ) {
        self.projectID = projectID
        self.title = title
        self.prompt = prompt
        self.schedule = schedule
        self.enabled = enabled
        self.notificationPolicy = notificationPolicy
        self.boundThreadID = boundThreadID
    }
}

/// Partial-diff payload for `update_scheduled_task` (RN scheduledTasksMethods.ts:655-678,727-732).
/// Omitted fields preserve the host's stored values so a stale editor or redacted team-routine prompt never overwrites them.
public struct GoatScheduledTaskUpdateInput: Equatable, Sendable {
    /// Placeholder sent to phones for inline team routines (RN scheduledTasksMethods.ts:648). Never sent back on update.
    public static let teamRoutineRedactedPrompt = "[team routine definition available on desktop]"

    public var id: String
    public var title: String?
    public var prompt: String?
    public var schedule: GoatScheduledTaskSchedule?
    public var enabled: Bool?
    public var notificationPolicy: String?

    public init(
        id: String,
        title: String? = nil,
        prompt: String? = nil,
        schedule: GoatScheduledTaskSchedule? = nil,
        enabled: Bool? = nil,
        notificationPolicy: String? = nil
    ) {
        self.id = id
        self.title = title
        self.prompt = prompt
        self.schedule = schedule
        self.enabled = enabled
        self.notificationPolicy = notificationPolicy
    }

    public var hasChanges: Bool {
        title != nil || prompt != nil || schedule != nil || enabled != nil || notificationPolicy != nil
    }

    /// Computes changed fields against the baseline task snapshot (RN changedUpdateFields, scheduledTasksMethods.ts:655-678).
    public static func changedFields(
        from baseline: GoatScheduledTask,
        title: String,
        prompt: String,
        schedule: GoatScheduledTaskSchedule,
        enabled: Bool,
        notificationPolicy: String?
    ) -> GoatScheduledTaskUpdateInput {
        let sameSchedule = normalize(baseline.schedule) == normalize(schedule)
        let promptChanged = prompt != Self.teamRoutineRedactedPrompt && prompt != baseline.prompt
        let policyChanged = notificationPolicy != nil && notificationPolicy != baseline.notificationPolicy
        return GoatScheduledTaskUpdateInput(
            id: baseline.id,
            title: title == baseline.title ? nil : title,
            prompt: promptChanged ? prompt : nil,
            schedule: sameSchedule ? nil : schedule,
            enabled: enabled == baseline.enabled ? nil : enabled,
            notificationPolicy: policyChanged ? notificationPolicy : nil
        )
    }

    private static func normalize(_ schedule: GoatScheduledTaskSchedule) -> GoatScheduledTaskSchedule {
        switch schedule {
        case .interval, .webhook:
            return schedule
        case let .fixedTime(timeOfDay, weekdays):
            guard let weekdays else { return .fixedTime(timeOfDay: timeOfDay, weekdays: nil) }
            let sorted = Array(Set(weekdays)).sorted()
            return .fixedTime(timeOfDay: timeOfDay, weekdays: sorted.count == 7 || sorted.isEmpty ? nil : sorted)
        }
    }
}

/// Reply for `rotate_scheduled_task_webhook_token` (RN scheduledTasksMethods.ts:785-813).
/// `webhookSecretOnce` is ephemeral view state only and is redacted from string descriptions.
public struct GoatScheduledTaskWebhookRotationResult: Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public var task: GoatScheduledTask
    public var webhookSecretOnce: String?
    public var secretAlreadyRevealed: Bool

    public init(task: GoatScheduledTask, webhookSecretOnce: String? = nil, secretAlreadyRevealed: Bool) {
        self.task = task
        self.webhookSecretOnce = webhookSecretOnce
        self.secretAlreadyRevealed = secretAlreadyRevealed
    }

    public var description: String {
        "GoatScheduledTaskWebhookRotationResult(taskID: \(task.id), hasSecretOnce: \(webhookSecretOnce != nil), secretAlreadyRevealed: \(secretAlreadyRevealed))"
    }

    public var debugDescription: String { description }
}
