import Foundation

extension LiveGoatCoreClient {
    static func decodeScheduledTask(_ object: [String: Any]) throws -> GoatScheduledTask {
        guard let id = object["scheduledTaskId"] as? String,
              let projectID = object["projectId"] as? String,
              let title = object["title"] as? String,
              let enabled = object["enabled"] as? Bool,
              let rawSchedule = object["schedule"] as? [String: Any],
              let type = rawSchedule["type"] as? String else {
            throw GoatCoreError.rpcFailure(message: "Invalid scheduled task response.")
        }
        let schedule: GoatScheduledTaskSchedule
        var appEvent: GoatScheduledTaskAppEvent?
        switch type {
        case "interval":
            guard let every = rawSchedule["everyMs"] as? Int else { throw GoatCoreError.rpcFailure(message: "Invalid interval schedule.") }
            schedule = .interval(everyMilliseconds: every)
        case "fixed_time":
            guard let time = rawSchedule["timeOfDay"] as? String else { throw GoatCoreError.rpcFailure(message: "Invalid fixed time schedule.") }
            schedule = .fixedTime(timeOfDay: time, weekdays: rawSchedule["weekdays"] as? [Int])
        case "webhook": schedule = .webhook
        case "app_event":
            schedule = .webhook
            appEvent = GoatScheduledTaskAppEvent(
                provider: rawSchedule["provider"] as? String ?? "", eventType: rawSchedule["eventType"] as? String ?? ""
            )
        default: throw GoatCoreError.rpcFailure(message: "Unsupported scheduled task schedule: \(type)")
        }
        let lastRun: GoatScheduledTaskRun? = (object["lastRun"] as? [String: Any]).flatMap {
            guard let status = $0["status"] as? String, let dispatch = $0["dispatchStatus"] as? String else { return nil }
            return GoatScheduledTaskRun(status: status, dispatchStatus: dispatch, threadID: ($0["threadId"] as? String)?.trimmedNonEmpty)
        }
        return GoatScheduledTask(
            id: id, projectID: projectID, title: title, prompt: object["prompt"] as? String ?? "",
            enabled: enabled, schedule: schedule,
            notificationPolicy: object["notificationPolicy"] as? String ?? GoatScheduledTaskNotificationPolicy.allRuns.rawValue,
            threadID: (object["boundThreadId"] as? String)?.trimmedNonEmpty,
            webhook: schedule == .webhook && appEvent == nil ? decodeWebhookDetails(object, schedule: rawSchedule) : nil,
            nextRunAt: object["nextRunAt"] as? String,
            lastRunStatus: object["lastRunStatus"] as? String ?? "never",
            lastRun: lastRun, lastRunError: object["lastRunError"] as? String,
            freshSession: object["freshSession"] as? Bool ?? false, appEvent: appEvent
        )
    }

    /// The host reports `webhookSignature` as "set" or "none" for every webhook task, and never sends a phone the path
    /// that carries the URL token (`scheduled_tasks/mod.rs` to_view, `edit.rs` strip_nonlocal_scheduled_task_fields).
    private static func decodeWebhookDetails(_ object: [String: Any], schedule: [String: Any]) -> GoatScheduledTaskWebhookDetails {
        let signed = schedule["signature"] is [String: Any] || object["webhookSignature"] as? String == "set"
        return GoatScheduledTaskWebhookDetails(
            path: (object["webhookPath"] as? String)?.trimmedNonEmpty,
            url: (object["webhookUrl"] as? String)?.trimmedNonEmpty,
            signatureConfigured: signed, hasSecret: signed
        )
    }

    private func taskCommand(_ env: String, _ method: String, _ input: [String: Any]) async throws -> (root: [String: Any], raw: String) {
        _ = try requireConnectedBotSettingsEnvironment(env)
        let socket = try requireAttachedSocket(for: env)
        let grant = frames.botSettings.snapshot(for: env)
        switch method {
        case "list_scheduled_tasks": break
        case "run_scheduled_task" where input.count == 1,
             "update_scheduled_task" where Set(input.keys) == ["scheduledTaskId", "enabled"]:
            guard grant.scopes?.contains("orchestration:operate") == true else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Permission required to operate routines."))
            }
        default:
            guard grant.canManageRoutines else {
                throw GoatCoreError.rpcFailure(message: GoatBotRoutineCrudCopy.settingsWriteRequired)
            }
        }
        try Task.checkCancellation()
        let raw = try await performCanonicalRPC(
            environmentID: env, method: method,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(input),
            clientRequestID: UUID().uuidString
        )
        guard try requireAttachedSocket(for: env) == socket,
              let raw,
              let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Could not confirm the routine on this computer."))
        }
        return (root, raw)
    }

    /// Routines a phone can edit. Bot pages edit the rows they show, so event routines stay out of them.
    func routineRows(_ env: String) async throws -> [[String: Any]] {
        try await allRoutineRows(env).filter { Self.scheduleType($0) != "app_event" }
    }

    private static func scheduleType(_ row: [String: Any]) -> String? {
        (row["schedule"] as? [String: Any])?["type"] as? String
    }

    /// Every routine with a trigger this app knows. One it does not know must not hide the others.
    private func allRoutineRows(_ env: String) async throws -> [[String: Any]] {
        let (root, raw) = try await taskCommand(env, "list_scheduled_tasks", [:])
        _ = try? RustSettingsSuiteStore.shared.hydrateSectionJSON(environmentID: env, section: .scheduledTasks, payloadJSON: raw)
        guard let rows = root["scheduledTasks"] as? [[String: Any]] else {
            throw GoatCoreError.rpcFailure(message: "Invalid scheduled task list response.")
        }
        return rows.filter { ["interval", "fixed_time", "webhook", "app_event"].contains(Self.scheduleType($0)) }
    }

    public func loadScheduledTasks(environmentID: String) async throws -> GoatScheduledTasksResult {
        let rows = try await allRoutineRows(environmentID)
        let grant = frames.botSettings.snapshot(for: environmentID)
        let allowed = grant.scopes?.contains("orchestration:operate") == true
        let projects = frames.catalog.liveProjects(environmentID: environmentID).map {
            GoatScheduledTaskProject(id: $0.id, title: $0.title)
        }
        return GoatScheduledTasksResult(
            tasks: try rows.map(Self.decodeScheduledTask), projects: projects,
            timeZone: grant.timeZone, canToggle: allowed, canRunNow: allowed,
            mobileRoutineCrud: grant.mobileRoutineCrud, canWrite: grant.canManageAccount,
            bots: routineBots(environmentID), conversations: routineConversations(environmentID)
        )
    }

    /// The computer's bots, the main one first, each named by the chat its routines post into.
    private func routineBots(_ environmentID: String) -> [GoatScheduledTaskBot] {
        frames.botSettings.snapshot(for: environmentID).botsByID.values
            .compactMap(LiveGoatCoreClientProjections.parseJSONObject)
            .compactMap { row -> (isMain: Bool, bot: GoatScheduledTaskBot)? in
                guard (row["archivedAt"] as? String)?.trimmedNonEmpty == nil,
                      let thread = (row["sessionThreadId"] as? String)?.trimmedNonEmpty else { return nil }
                let name = (row["name"] as? String)?.trimmedNonEmpty ?? row["botId"] as? String ?? thread
                return (LiveGoatCoreClientProjections.isMainBotProfile(row), GoatScheduledTaskBot(threadID: thread, name: name))
            }
            .sorted {
                if $0.isMain != $1.isMain { return $0.isMain }
                let order = $0.bot.name.localizedStandardCompare($1.bot.name)
                return order == .orderedSame ? $0.bot.threadID < $1.bot.threadID : order == .orderedAscending
            }
            .map(\.bot)
    }

    /// The computer's own top-level threads, newest first.
    private func routineConversations(_ environmentID: String) -> [GoatScheduledTaskConversation] {
        frames.liveThreads()
            .filter {
                $0.machineID == environmentID && !$0.projectID.isEmpty && !$0.isArchived && $0.isOwnedAgent
                    && $0.botSession != true && $0.lineageParentThreadID == nil && $0.sideChatOfThreadID == nil
            }
            .sorted { ($0.updatedAt ?? .distantPast) > ($1.updatedAt ?? .distantPast) }
            .map { GoatScheduledTaskConversation(id: Self.unwrapWireThreadID($0.id), title: $0.title, projectID: $0.projectID) }
    }

    public func readHostRoutineCrud(environmentID: String) async throws -> Bool? {
        _ = try requireConnectedBotSettingsEnvironment(environmentID)
        return frames.botSettings.snapshot(for: environmentID).mobileRoutineCrud
    }

    func changeEnabled(_ env: String, id: String, enabled: Bool) async throws -> [String: Any] {
        let (root, _) = try await taskCommand(env, "update_scheduled_task", ["scheduledTaskId": id, "enabled": enabled])
        guard let row = root["scheduledTask"] as? [String: Any], row["scheduledTaskId"] as? String == id,
              row["enabled"] as? Bool == enabled else { throw Self.unconfirmed }
        return row
    }

    public func setScheduledTaskEnabled(environmentID: String, taskID: String, enabled: Bool) async throws {
        _ = try await changeEnabled(environmentID, id: taskID, enabled: enabled)
    }

    public func runScheduledTaskNow(environmentID: String, taskID: String) async throws {
        let (result, _) = try await taskCommand(environmentID, "run_scheduled_task", ["scheduledTaskId": taskID])
        guard result["scheduledTaskRun"] is [String: Any] else { throw Self.unconfirmed }
    }

    private static var unconfirmed: GoatCoreError {
        .rpcFailure(message: GoatL10n.sourceText("The computer did not confirm the routine change."))
    }

    func saveRoutine(environmentID: String, input: MobileRoutineEdit, baseline: MobileRoutineEdit?) async throws -> GoatScheduledTask {
        let fields = try input.fields(changedFrom: baseline)
        if let baseline, fields.count == 1 {
            guard let current = try await routineRows(environmentID).first(where: { $0["scheduledTaskId"] as? String == baseline.id }) else {
                throw Self.unconfirmed
            }
            return try Self.decodeScheduledTask(current)
        }
        let (result, raw) = try await taskCommand(environmentID, baseline == nil ? "create_scheduled_task" : "update_scheduled_task", fields)
        _ = try? RustSettingsSuiteStore.shared.hydrateSectionJSON(environmentID: environmentID, section: .scheduledTasks, payloadJSON: raw)
        guard let row = result["scheduledTask"] as? [String: Any],
              baseline == nil || row["scheduledTaskId"] as? String == baseline?.id else { throw Self.unconfirmed }
        return try Self.decodeScheduledTask(row)
    }

    public func createScheduledTask(environmentID: String, input: GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask {
        let edit = MobileRoutineEdit(
            id: nil, project: input.projectID, thread: input.boundThreadID,
            title: input.title, prompt: input.prompt, schedule: input.schedule,
            enabled: input.enabled, notification: input.notificationPolicy, freshSession: input.freshSession
        )
        return try await saveRoutine(environmentID: environmentID, input: edit, baseline: nil)
    }

    public func updateScheduledTask(environmentID: String, input: GoatScheduledTaskUpdateInput) async throws -> GoatScheduledTask {
        guard let row = try await routineRows(environmentID).first(where: { $0["scheduledTaskId"] as? String == input.id }) else {
            throw Self.unconfirmed
        }
        let task = try Self.decodeScheduledTask(row)
        let baseline = MobileRoutineEdit(
            id: task.id, project: task.projectID, thread: task.threadID,
            title: task.title, prompt: task.prompt, schedule: task.schedule,
            enabled: task.enabled, notification: task.notificationPolicy, freshSession: task.freshSession
        )
        var edit = baseline
        if let title = input.title { edit.title = title }
        if let prompt = input.prompt { edit.prompt = prompt }
        if let schedule = input.schedule { edit.schedule = schedule }
        if let enabled = input.enabled { edit.enabled = enabled }
        if let notificationPolicy = input.notificationPolicy { edit.notification = notificationPolicy }
        if let freshSession = input.freshSession { edit.freshSession = freshSession }
        return try await saveRoutine(environmentID: environmentID, input: edit, baseline: baseline)
    }

    func deleteRoutine(environmentID: String, id: String) async throws {
        let (result, _) = try await taskCommand(environmentID, "delete_scheduled_task", ["scheduledTaskId": id])
        guard result["scheduledTaskDeleted"] as? Bool == true else { throw Self.unconfirmed }
    }

    /// Only the signing secret is available to owner phones. Never persist a one-time reply.
    func rotateWebhookSecret(environmentID: String, id: String) async throws -> String? {
        let rotated = try await rotateScheduledTaskWebhookSecret(environmentID: environmentID, taskID: id)
        return rotated.secretAlreadyRevealed ? nil : rotated.webhookSecretOnce
    }

    public func rotateScheduledTaskWebhookSecret(environmentID: String, taskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        let reqID = UUID().uuidString
        _ = try? RustSettingsSuiteStore.shared.buildRotateWebhookToken(reqID: reqID, clientRequestID: reqID, scheduledTaskID: taskID)
        let (result, raw) = try await taskCommand(environmentID, "rotate_scheduled_task_webhook_token", ["scheduledTaskId": taskID])
        // Rust `SettingsSuiteStoreHandle` strips `webhookSecretOnce` recursively before storing rotation metadata.
        _ = try? RustSettingsSuiteStore.shared.hydrateSectionJSON(environmentID: environmentID, section: .webhooks, payloadJSON: raw)
        guard let rotation = result["scheduledTaskWebhookRotation"] as? [String: Any],
              let task = rotation["task"] as? [String: Any],
              task["scheduledTaskId"] as? String == taskID else { throw Self.unconfirmed }
        let decoded = try Self.decodeScheduledTask(task)
        let alreadyRevealed = rotation["secretAlreadyRevealed"] as? Bool ?? false
        let secret = alreadyRevealed ? nil : rotation["webhookSecretOnce"] as? String
        guard alreadyRevealed || (secret?.isEmpty == false) else { throw Self.unconfirmed }
        return GoatScheduledTaskWebhookRotationResult(task: decoded, webhookSecretOnce: secret, secretAlreadyRevealed: alreadyRevealed)
    }

    public func deleteScheduledTask(environmentID: String, taskID: String) async throws {
        try await deleteRoutine(environmentID: environmentID, id: taskID)
    }
}

struct MobileRoutineEdit: Sendable, Equatable {
    let id: String?
    let project: String
    let thread: String?
    var title: String
    var prompt: String
    var schedule: GoatScheduledTaskSchedule
    var enabled: Bool
    var notification: String?
    var freshSession = false

    func fields(changedFrom previous: Self?) throws -> [String: Any] {
        guard previous?.id == id, previous == nil || (previous?.project == project && previous?.thread == thread) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Open this routine on its original computer."))
        }
        var fields: [String: Any] = [:]
        if let id { fields["scheduledTaskId"] = id }
        else { fields["projectId"] = project; fields["boundThreadId"] = thread }
        if title != previous?.title { fields["title"] = title }
        if prompt != previous?.prompt && prompt != "[team routine definition available on desktop]" { fields["prompt"] = prompt }
        if enabled != previous?.enabled { fields["enabled"] = enabled }
        if let notification, notification != previous?.notification { fields["notificationPolicy"] = notification }
        if freshSession != (previous?.freshSession ?? false) { fields["freshSession"] = freshSession }
        if schedule != previous?.schedule {
            switch schedule {
            case let .interval(ms): fields["schedule"] = ["type": "interval", "everyMs": ms] as [String: Any]
            case let .fixedTime(time, days):
                var value: [String: Any] = ["type": "fixed_time", "timeOfDay": time]
                value["weekdays"] = days
                fields["schedule"] = value
            case .webhook: throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Set up webhooks on the desktop."))
            }
        }
        return fields
    }
}
