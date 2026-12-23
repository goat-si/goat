import Foundation

public enum GoatScheduledTaskSchedule: Equatable, Sendable {
    case interval(everyMilliseconds: Int)
    case fixedTime(timeOfDay: String, weekdays: [Int]?)
    case webhook
}

public struct GoatScheduledTaskRun: Equatable, Sendable {
    public var status, dispatchStatus: String
    /// The thread the run worked in, on the routine's own computer.
    public var threadID: String?
    public init(status: String, dispatchStatus: String, threadID: String? = nil) {
        self.status = status; self.dispatchStatus = dispatchStatus; self.threadID = threadID
    }
}

/// Where a routine's runs go (RN ScheduledTaskThreadMode, packages/client-runtime scheduledTasksMethods.ts:326-330).
public enum GoatScheduledTaskThreadMode: String, CaseIterable, Equatable, Hashable, Sendable {
    case newThread = "new_thread", sameConversation = "continue", freshSession = "fresh_session"
}

/// The trigger of a routine an app event starts. It is set up on the computer.
public struct GoatScheduledTaskAppEvent: Equatable, Sendable {
    public var provider, eventType: String
    public init(provider: String, eventType: String) { self.provider = provider; self.eventType = eventType }
}

/// A bot of the computer, named by the chat its routines post into.
public struct GoatScheduledTaskBot: Identifiable, Equatable, Hashable, Sendable {
    public var threadID, name: String
    public var id: String { threadID }
    public init(threadID: String, name: String) { self.threadID = threadID; self.name = name }
}

/// A thread a new routine can continue.
public struct GoatScheduledTaskConversation: Identifiable, Equatable, Hashable, Sendable {
    public var id, title, projectID: String
    public init(id: String, title: String, projectID: String) { self.id = id; self.title = title; self.projectID = projectID }
}

public struct GoatScheduledTaskProject: Identifiable, Equatable, Hashable, Sendable {
    public var id, title: String
    public init(id: String, title: String) { self.id = id; self.title = title }
}

public struct GoatScheduledTaskWebhookDetails: Equatable, Sendable {
    public var path, url: String?
    public var signatureConfigured, hasSecret: Bool
    public init(path: String? = nil, url: String? = nil, signatureConfigured: Bool = false, hasSecret: Bool = false) {
        self.path = path; self.url = url; self.signatureConfigured = signatureConfigured; self.hasSecret = hasSecret
    }
}

public enum GoatScheduledTaskNotificationPolicy: String, CaseIterable, Equatable, Hashable, Sendable {
    case allRuns = "all_runs", failedRunsOnly = "failed_runs_only", importantUpdates = "important_updates"
}

public struct GoatScheduledTask: Identifiable, Equatable, Sendable {
    public var id, projectID, title, prompt, notificationPolicy, lastRunStatus: String
    public var enabled, goatBotRoutine: Bool
    /// Every run starts a new session in the routine's one thread.
    public var freshSession: Bool
    /// Set for a routine an app event starts. Its schedule reads as webhook, the other trigger a phone cannot edit.
    public var appEvent: GoatScheduledTaskAppEvent?
    public var schedule: GoatScheduledTaskSchedule
    public var threadID, nextRunAt, lastRunError: String?
    public var webhook: GoatScheduledTaskWebhookDetails?
    public var lastRun: GoatScheduledTaskRun?

    public init(
        id: String, projectID: String, title: String, prompt: String = "", enabled: Bool,
        schedule: GoatScheduledTaskSchedule, notificationPolicy: String = GoatScheduledTaskNotificationPolicy.allRuns.rawValue,
        threadID: String? = nil, goatBotRoutine: Bool = false, webhook: GoatScheduledTaskWebhookDetails? = nil,
        nextRunAt: String? = nil, lastRunStatus: String = "never", lastRun: GoatScheduledTaskRun? = nil, lastRunError: String? = nil,
        freshSession: Bool = false, appEvent: GoatScheduledTaskAppEvent? = nil
    ) {
        self.id = id; self.projectID = projectID; self.title = title; self.prompt = prompt; self.enabled = enabled
        self.schedule = schedule; self.notificationPolicy = notificationPolicy; self.threadID = threadID
        self.goatBotRoutine = goatBotRoutine; self.webhook = webhook; self.nextRunAt = nextRunAt
        self.lastRunStatus = lastRunStatus; self.lastRun = lastRun; self.lastRunError = lastRunError
        self.freshSession = freshSession; self.appEvent = appEvent
    }

    public var threadMode: GoatScheduledTaskThreadMode {
        freshSession ? .freshSession : (threadID == nil ? .newThread : .sameConversation)
    }

    /// The host starts only timed routines by hand. A webhook or app event routine needs its event (service.rs load_manual_task).
    public var canStartNow: Bool { appEvent == nil && schedule != .webhook }
}

public struct GoatScheduledTasksResult: Equatable, Sendable {
    public var tasks: [GoatScheduledTask]
    public var projects: [GoatScheduledTaskProject]
    public var bots: [GoatScheduledTaskBot]
    public var conversations: [GoatScheduledTaskConversation]
    public var timeZone: String?
    public var canToggle, canRunNow, canWrite: Bool
    public var mobileRoutineCrud: Bool?

    public init(
        tasks: [GoatScheduledTask], projects: [GoatScheduledTaskProject] = [], timeZone: String?,
        canToggle: Bool, canRunNow: Bool, mobileRoutineCrud: Bool? = nil, canWrite: Bool = false,
        bots: [GoatScheduledTaskBot] = [], conversations: [GoatScheduledTaskConversation] = []
    ) {
        self.tasks = tasks; self.projects = projects; self.timeZone = timeZone; self.canToggle = canToggle
        self.canRunNow = canRunNow; self.mobileRoutineCrud = mobileRoutineCrud; self.canWrite = canWrite
        self.bots = bots; self.conversations = conversations
    }
}

public struct GoatScheduledTaskCreateInput: Equatable, Sendable {
    public var projectID, title, prompt: String
    public var schedule: GoatScheduledTaskSchedule
    public var enabled: Bool
    public var notificationPolicy, boundThreadID: String?
    public var freshSession: Bool

    public init(
        projectID: String, title: String, prompt: String, schedule: GoatScheduledTaskSchedule,
        enabled: Bool, notificationPolicy: String? = nil, boundThreadID: String? = nil, freshSession: Bool = false
    ) {
        self.projectID = projectID; self.title = title; self.prompt = prompt; self.schedule = schedule
        self.enabled = enabled; self.notificationPolicy = notificationPolicy; self.boundThreadID = boundThreadID
        self.freshSession = freshSession
    }
}

public struct GoatScheduledTaskUpdateInput: Equatable, Sendable {
    public static let teamRoutineRedactedPrompt = "[team routine definition available on desktop]"
    public var id: String
    public var title, prompt, notificationPolicy: String?
    public var schedule: GoatScheduledTaskSchedule?
    public var enabled, freshSession: Bool?

    public init(id: String, title: String? = nil, prompt: String? = nil, schedule: GoatScheduledTaskSchedule? = nil, enabled: Bool? = nil, notificationPolicy: String? = nil, freshSession: Bool? = nil) {
        self.id = id; self.title = title; self.prompt = prompt; self.schedule = schedule; self.enabled = enabled; self.notificationPolicy = notificationPolicy
        self.freshSession = freshSession
    }

    public var hasChanges: Bool { title != nil || prompt != nil || schedule != nil || enabled != nil || notificationPolicy != nil || freshSession != nil }

    public static func changedFields(
        from baseline: GoatScheduledTask, title: String, prompt: String,
        schedule: GoatScheduledTaskSchedule, enabled: Bool, notificationPolicy: String?, freshSession: Bool? = nil
    ) -> GoatScheduledTaskUpdateInput {
        GoatScheduledTaskUpdateInput(
            id: baseline.id,
            title: title == baseline.title ? nil : title,
            prompt: (prompt != Self.teamRoutineRedactedPrompt && prompt != baseline.prompt) ? prompt : nil,
            schedule: normalize(baseline.schedule) == normalize(schedule) ? nil : schedule,
            enabled: enabled == baseline.enabled ? nil : enabled,
            notificationPolicy: (notificationPolicy != nil && notificationPolicy != baseline.notificationPolicy) ? notificationPolicy : nil,
            freshSession: freshSession == baseline.freshSession ? nil : freshSession
        )
    }

    private static func normalize(_ schedule: GoatScheduledTaskSchedule) -> GoatScheduledTaskSchedule {
        guard case let .fixedTime(timeOfDay, weekdays) = schedule, let weekdays else { return schedule }
        let sorted = Array(Set(weekdays)).sorted()
        return .fixedTime(timeOfDay: timeOfDay, weekdays: (sorted.count == 7 || sorted.isEmpty) ? nil : sorted)
    }
}

/// Reply for `rotate_scheduled_task_webhook_token`. Ephemeral `webhookSecretOnce` is redacted from string descriptions.
public struct GoatScheduledTaskWebhookRotationResult: Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public var task: GoatScheduledTask
    public var webhookSecretOnce: String?
    public var secretAlreadyRevealed: Bool

    public init(task: GoatScheduledTask, webhookSecretOnce: String? = nil, secretAlreadyRevealed: Bool) {
        self.task = task; self.webhookSecretOnce = webhookSecretOnce; self.secretAlreadyRevealed = secretAlreadyRevealed
    }

    public var description: String {
        "GoatScheduledTaskWebhookRotationResult(taskID: \(task.id), hasSecretOnce: \(webhookSecretOnce != nil), secretAlreadyRevealed: \(secretAlreadyRevealed))"
    }
    public var debugDescription: String { description }
}
