import Foundation

/// In-memory stateful scheduled tasks backing for `PreviewGoatCoreClient` (CRUD enabled with `mobileRoutineCrud == true`
/// and `canWrite == true` so Preview demonstrates create, edit, delete, and signed webhook secret rotation).
final class PreviewScheduledTasksBacking: @unchecked Sendable {
    private let lock = NSLock()
    private var nextID = 1
    private var rotationCount = 0
    private let projects: [GoatScheduledTaskProject] = [
        GoatScheduledTaskProject(id: "project", title: "GOAT 2"),
        GoatScheduledTaskProject(id: "docs", title: "Docs"),
    ]
    private var tasks: [GoatScheduledTask] = [
        GoatScheduledTask(
            id: "interval",
            projectID: "project",
            title: "Check changes",
            prompt: "Summarize new commits and flag failing checks.",
            enabled: true,
            schedule: .interval(everyMilliseconds: 3_600_000)
        ),
        GoatScheduledTask(
            id: "daily",
            projectID: "project",
            title: "Daily review",
            prompt: "Review open pull requests and list blockers.",
            enabled: true,
            schedule: .fixedTime(timeOfDay: "09:00", weekdays: nil)
        ),
        GoatScheduledTask(
            id: "hook",
            projectID: "project",
            title: "Webhook",
            prompt: "Triage incoming delivery {{body}}.",
            enabled: true,
            schedule: .webhook,
            webhook: GoatScheduledTaskWebhookDetails(
                path: nil,
                url: "https://preview.goat.local/webhooks/hook",
                signatureConfigured: true,
                hasSecret: true
            )
        ),
        GoatScheduledTask(
            id: "paused",
            projectID: "project",
            title: "Paused task",
            prompt: "Check overnight build logs.",
            enabled: false,
            schedule: .interval(everyMilliseconds: 86_400_000),
            lastRunStatus: "failed",
            lastRunError: "Connection failed"
        ),
    ]

    func load() -> GoatScheduledTasksResult {
        lock.withLock {
            GoatScheduledTasksResult(
                tasks: tasks,
                projects: projects,
                timeZone: "America/Los_Angeles",
                canToggle: true,
                canRunNow: true,
                mobileRoutineCrud: true,
                canWrite: true
            )
        }
    }

    func setEnabled(taskID: String, enabled: Bool) {
        lock.withLock {
            guard let index = tasks.firstIndex(where: { $0.id == taskID }) else { return }
            tasks[index].enabled = enabled
        }
    }

    func create(_ input: GoatScheduledTaskCreateInput) -> GoatScheduledTask {
        lock.withLock {
            let task = GoatScheduledTask(
                id: "preview-task-\(nextID)",
                projectID: input.projectID,
                title: input.title,
                prompt: input.prompt,
                enabled: input.enabled,
                schedule: input.schedule,
                notificationPolicy: input.notificationPolicy ?? GoatScheduledTaskNotificationPolicy.allRuns.rawValue,
                threadID: input.boundThreadID
            )
            nextID += 1
            tasks.append(task)
            return task
        }
    }

    func update(_ input: GoatScheduledTaskUpdateInput) throws -> GoatScheduledTask {
        try lock.withLock {
            guard let index = tasks.firstIndex(where: { $0.id == input.id }) else {
                throw GoatCoreError.rpcFailure(message: "Scheduled task not found.")
            }
            if let title = input.title { tasks[index].title = title }
            if let prompt = input.prompt { tasks[index].prompt = prompt }
            if let schedule = input.schedule { tasks[index].schedule = schedule }
            if let enabled = input.enabled { tasks[index].enabled = enabled }
            if let policy = input.notificationPolicy { tasks[index].notificationPolicy = policy }
            return tasks[index]
        }
    }

    func delete(taskID: String) {
        lock.withLock {
            tasks.removeAll { $0.id == taskID }
        }
    }

    func rotateWebhookSecret(taskID: String) throws -> GoatScheduledTaskWebhookRotationResult {
        try lock.withLock {
            guard let index = tasks.firstIndex(where: { $0.id == taskID }) else {
                throw GoatCoreError.rpcFailure(message: "Scheduled task not found.")
            }
            rotationCount += 1
            return GoatScheduledTaskWebhookRotationResult(
                task: tasks[index],
                webhookSecretOnce: "whsec_preview_rotated_\(rotationCount)",
                secretAlreadyRevealed: false
            )
        }
    }
}

public extension PreviewGoatCoreClient {
    func loadScheduledTasks(environmentID: String) async throws -> GoatScheduledTasksResult {
        scheduledTasks.load()
    }
    func setScheduledTaskEnabled(environmentID: String, taskID: String, enabled: Bool) async throws {
        scheduledTasks.setEnabled(taskID: taskID, enabled: enabled)
    }
    func runScheduledTaskNow(environmentID: String, taskID: String) async throws {}
    func readHostRoutineCrud(environmentID: String) async throws -> Bool? { true }
    func createScheduledTask(environmentID: String, input: GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask {
        scheduledTasks.create(input)
    }
    func updateScheduledTask(environmentID: String, input: GoatScheduledTaskUpdateInput) async throws -> GoatScheduledTask {
        try scheduledTasks.update(input)
    }
    func deleteScheduledTask(environmentID: String, taskID: String) async throws {
        scheduledTasks.delete(taskID: taskID)
    }
    func rotateScheduledTaskWebhookSecret(environmentID: String, taskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        try scheduledTasks.rotateWebhookSecret(taskID: taskID)
    }
}
