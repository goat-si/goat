import Foundation

extension LiveGoatCoreClient {
    private static func normalizedRoutineRunStatus(_ raw: String) -> String {
        let lower = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return lower == "succeeded" ? "completed" : lower
    }

    private static func decodeRoutineRunOrigin(_ raw: String?) -> GoatBotRunOrigin? {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "schedule", "scheduled": return .schedule
        case "manual", "run_now": return .manual
        case "event", "webhook": return .event
        default: return nil
        }
    }

    private static func decodeRecentRuns(_ rawRuns: [[String: Any]]) -> [GoatBotRoutineRun] {
        rawRuns.compactMap { entry in
            let firingID = ((entry["firingId"] as? String)
                ?? (entry["runId"] as? String)
                ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !firingID.isEmpty else { return nil }
            let rawStatus = (entry["status"] as? String) ?? ""
            let status = normalizedRoutineRunStatus(rawStatus)
            let dispatchFailed = ((entry["dispatchStatus"] as? String)?.lowercased() == "failed")
            let quiet = (entry["notificationSuppressed"] as? Bool) ?? (entry["quiet"] as? Bool) ?? false
            let origin = decodeRoutineRunOrigin(entry["origin"] as? String)
            let requestedAt = ((entry["requestedAt"] as? String)
                ?? (entry["startedAt"] as? String)
                ?? (entry["dispatchedAt"] as? String))
                .flatMap(Self.routineDate) ?? Date(timeIntervalSince1970: 0)
            let completedAt = ((entry["completedAt"] as? String)
                ?? (entry["finishedAt"] as? String))
                .flatMap(Self.routineDate)
            let replyText = ((entry["replyText"] as? String)
                ?? (entry["error"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let nonEmptyReply = (replyText?.isEmpty == false) ? replyText : nil
            return GoatBotRoutineRun(
                firingID: firingID,
                status: status,
                quiet: quiet,
                dispatchFailed: dispatchFailed,
                origin: origin,
                requestedAt: requestedAt,
                completedAt: completedAt,
                replyText: nonEmptyReply
            )
        }
    }

    func routine(_ row: [String: Any], environmentID: String) throws -> GoatBotRoutine {
        let task = try Self.decodeScheduledTask(row)
        let schedule: GoatBotRoutineSchedule
        switch task.schedule {
        case .interval(let ms): schedule = .interval(everySeconds: ms / 1000)
        case let .fixedTime(time, days): schedule = .daily(weekdays: days ?? [], timeOfDay: time)
        case .webhook: schedule = .webhook
        }
        let grant = frames.botSettings.snapshot(for: environmentID)
        let canOperate = grant.scopes?.contains("orchestration:operate") == true
        let last = row["lastRun"] as? [String: Any]
        let recentRuns = Self.decodeRecentRuns(row["recentRuns"] as? [[String: Any]] ?? [])
        return GoatBotRoutine(id: task.id, title: task.title, prompt: row["prompt"] as? String ?? "",
            schedule: schedule, enabled: task.enabled, nextRunAt: task.nextRunAt.flatMap(Self.routineDate),
            lastRun: task.lastRun.map { run in
                GoatBotRoutineLastRun(at: (row["lastRunAt"] as? String).flatMap(Self.routineDate),
                    status: Self.normalizedRoutineRunStatus(run.status),
                    dispatchFailed: run.dispatchStatus == "failed", error: task.lastRunError,
                    firingID: last?["firingId"] as? String)
            },
            workTrigger: row["routineMode"] as? String == "work",
            recentRuns: recentRuns,
            recentRunsIncomplete: row["recentRunsIncomplete"] as? Bool ?? false,
            canOperate: canOperate, canRunNow: canOperate, canManageTrigger: grant.canManageRoutines)
    }

    private static func routineDate(_ value: String) -> Date? {
        (try? Date(value, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true))) ??
        (try? Date(value, strategy: .iso8601))
    }

    private func remoteRoutinePairingMessage(for target: ConfirmedBotTarget) -> String {
        let state = botSettingsMachineSnapshot()
        let home = resolveBotSettingsHomeState()
        let label = botSettingsMachineLabel(for: target.botEnvironmentID, home: home, state: state)
        return "Pair directly with \(label) to manage routines on that computer."
    }

    public func goatBotLoadHome(botID: String) async throws -> GoatBotHomeSnapshot {
        let target = try confirmedBotTarget(botID, thread: nil)
        let env = target.transportEnvironmentID
        let state = botSettingsMachineSnapshot()
        let home = resolveBotSettingsHomeState()
        let machineLabel = botSettingsMachineLabel(for: target.botEnvironmentID, home: home, state: state)

        let channels: GoatBotChannelsState
        do {
            switch try await loadBotSettingsChannels() {
            case .available(_, let items):
                channels = .ready(items.compactMap { item in
                    guard let kind = GoatBotChannelKind(rawValue: item.platform.rawValue) else { return nil }
                    return GoatBotChannelConnection(id: item.id, kind: kind, isConnected: item.status == "connected")
                })
            case .legacySlack: channels = .legacySlack(.desktopOnly)
            case .offline: channels = .offline
            case .noComputer: channels = .noComputer
            }
        } catch is CancellationError { throw CancellationError() }
        catch { channels = .unreadable }

        // Scheduled task frames (`list_scheduled_tasks` / `update_scheduled_task` / `run_scheduled_task` /
        // `delete_scheduled_task` / `create_scheduled_task`) are 1-hop frames without a `machine` field.
        // Never query or mutate routines on the secondary transport host for a remote Pool Hub bot (`S1-P1-4`).
        if target.remoteMachine != nil {
            let confirmedAfter = try confirmedBotTarget(botID, thread: nil)
            guard confirmedAfter.asSettingsRef == target.asSettingsRef else { throw CancellationError() }
            return GoatBotHomeSnapshot(
                botID: botID,
                machineLabel: machineLabel,
                routines: [],
                channels: channels,
                routineAccess: .readOnly
            )
        }

        let rows = try await routineRows(env)
        _ = frames.botSettings.sessionStore.ingestRoutinesJSON(
            environmentID: env,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["tasks": rows])
        )
        // RN botRoutines.ts:38-40: only include routines bound to this bot's session thread.
        let matchingRows = rows.filter { row in
            guard let bound = (row["boundThreadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !bound.isEmpty else {
                return false
            }
            return bound == target.sessionThreadID || bound == target.threadID
        }
        let confirmedAfter = try confirmedBotTarget(botID, thread: nil)
        guard confirmedAfter.asSettingsRef == target.asSettingsRef else { throw CancellationError() }
        let grant = frames.botSettings.snapshot(for: env)
        return GoatBotHomeSnapshot(botID: botID,
            machineLabel: machineLabel,
            routines: try matchingRows.map { try routine($0, environmentID: env) }, channels: channels,
            routineAccess: GoatBotRoutineAccess(crud: grant.mobileRoutineCrud, canWrite: grant.canManageAccount,
                                                botThreadID: target.sessionThreadID))
    }

    public func goatBotSetRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine {
        let target = try confirmedBotTarget(botID, thread: nil)
        guard target.remoteMachine == nil else {
            throw GoatCoreError.rpcFailure(message: remoteRoutinePairingMessage(for: target))
        }
        let env = target.transportEnvironmentID
        let result = try await changeEnabled(env, id: routineID, enabled: enabled)
        return try routine(result, environmentID: env)
    }

    public func goatBotRunRoutineNow(botID: String, routineID: String) async throws {
        let target = try confirmedBotTarget(botID, thread: nil)
        guard target.remoteMachine == nil else {
            throw GoatCoreError.rpcFailure(message: remoteRoutinePairingMessage(for: target))
        }
        try await runScheduledTaskNow(environmentID: target.transportEnvironmentID, taskID: routineID)
    }

    public func goatBotDeleteRoutine(botID: String, routineID: String) async throws {
        let target = try confirmedBotTarget(botID, thread: nil)
        guard target.remoteMachine == nil else {
            throw GoatCoreError.rpcFailure(message: remoteRoutinePairingMessage(for: target))
        }
        try await deleteRoutine(environmentID: target.transportEnvironmentID, id: routineID)
    }

    public func goatBotUpsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws {
        let target = try confirmedBotTarget(botID, thread: botThreadID)
        guard target.remoteMachine == nil else {
            throw GoatCoreError.rpcFailure(message: remoteRoutinePairingMessage(for: target))
        }
        let env = target.transportEnvironmentID
        guard frames.botSettings.snapshot(for: env).canManageRoutines else {
            throw GoatCoreError.rpcFailure(message: GoatBotRoutineCrudCopy.settingsWriteRequired)
        }
        let rows = try await routineRows(env)
        let confirmedAfter = try confirmedBotTarget(botID, thread: botThreadID)
        guard confirmedAfter.asSettingsRef == target.asSettingsRef else { throw CancellationError() }
        // GOAT 2 assigns task IDs. Recognize both the RN deterministic ID and the host-created preset.
        let matches = rows.filter {
            $0["scheduledTaskId"] as? String == GoatBotCheckIn.routineID(botThreadID: botThreadID) ||
                ($0["boundThreadId"] as? String == botThreadID && $0["prompt"] as? String == GoatBotCheckIn.prompt)
        }
        guard matches.count <= 1 else { throw GoatCoreError.rpcFailure(message: "Choose a check-in on the computer.") }
        let baseline = try matches.first.map { row -> MobileRoutineEdit in
            let task = try Self.decodeScheduledTask(row)
            guard task.projectID == target.projectID, row["boundThreadId"] as? String == botThreadID else {
                throw GoatCoreError.rpcFailure(message: "The check-in belongs to a different thread.")
            }
            return MobileRoutineEdit(id: task.id, project: task.projectID, thread: botThreadID,
                title: task.title, prompt: row["prompt"] as? String ?? "", schedule: task.schedule,
                enabled: task.enabled, notification: row["notificationPolicy"] as? String)
        }
        let edit = MobileRoutineEdit(id: baseline?.id, project: target.projectID, thread: botThreadID,
            title: baseline?.title ?? GoatBotCheckIn.title, prompt: baseline?.prompt ?? GoatBotCheckIn.prompt,
            schedule: .fixedTime(timeOfDay: timeOfDay, weekdays: GoatBotCheckIn.normalized(weekdays)),
            enabled: true, notification: "important_updates")
        _ = try await saveRoutine(environmentID: env, input: edit, baseline: baseline)
    }
}
