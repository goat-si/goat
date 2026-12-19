import Foundation

extension LiveGoatCoreClient {
    func routine(_ row: [String: Any], environmentID: String) throws -> GoatBotRoutine {
        let task = try Self.decodeScheduledTask(row)
        let schedule: GoatBotRoutineSchedule
        switch task.schedule {
        case .interval(let ms): schedule = .interval(everySeconds: ms / 1000)
        case let .fixedTime(time, days): schedule = .daily(weekdays: days ?? [], timeOfDay: time)
        case .webhook: schedule = .webhook
        }
        let grant = frames.botSettings.snapshot(for: environmentID)
        let canOperate = grant.isOwner && grant.scopes?.contains("orchestration:operate") == true
        let last = row["lastRun"] as? [String: Any]
        return GoatBotRoutine(id: task.id, title: task.title, prompt: row["prompt"] as? String ?? "",
            schedule: schedule, enabled: task.enabled, nextRunAt: task.nextRunAt.flatMap(Self.routineDate),
            lastRun: task.lastRun.map { run in
                GoatBotRoutineLastRun(at: (row["lastRunAt"] as? String).flatMap(Self.routineDate),
                    status: run.status, dispatchFailed: run.dispatchStatus == "failed", error: task.lastRunError,
                    firingID: last?["firingId"] as? String)
            },
            workTrigger: row["routineMode"] as? String == "work",
            recentRunsIncomplete: row["recentRunsIncomplete"] as? Bool ?? false,
            canOperate: canOperate, canRunNow: canOperate, canManageTrigger: grant.canManageRoutines)
    }

    private static func routineDate(_ value: String) -> Date? {
        (try? Date(value, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true))) ??
        (try? Date(value, strategy: .iso8601))
    }

    public func goatBotLoadHome(botID: String) async throws -> GoatBotHomeSnapshot {
        let target = try confirmedBot(botID)
        let env = target.environmentId
        let rows = try await routineRows(env)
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
        guard try confirmedBot(botID) == target else { throw CancellationError() }
        let grant = frames.botSettings.snapshot(for: env)
        return GoatBotHomeSnapshot(botID: botID,
            machineLabel: botSettingsDisplayName(for: env, record: botSettingsMachineSnapshot().records[env]),
            routines: try rows.map { try routine($0, environmentID: env) }, channels: channels,
            routineAccess: GoatBotRoutineAccess(crud: grant.mobileRoutineCrud, canWrite: grant.canManageAccount,
                                                botThreadID: target.threadId))
    }

    public func goatBotSetRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine {
        let env = try confirmedBot(botID).environmentId
        let result = try await changeEnabled(env, id: routineID, enabled: enabled)
        return try routine(result, environmentID: env)
    }

    public func goatBotRunRoutineNow(botID: String, routineID: String) async throws {
        try await runScheduledTaskNow(environmentID: confirmedBot(botID).environmentId, taskID: routineID)
    }

    public func goatBotDeleteRoutine(botID: String, routineID: String) async throws {
        try await deleteRoutine(environmentID: confirmedBot(botID).environmentId, id: routineID)
    }

    public func goatBotUpsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws {
        let target = try confirmedBot(botID, thread: botThreadID)
        let env = target.environmentId
        guard frames.botSettings.snapshot(for: env).canManageRoutines else {
            throw GoatCoreError.rpcFailure(message: GoatBotRoutineCrudCopy.settingsWriteRequired)
        }
        let rows = try await routineRows(env)
        guard try confirmedBot(botID, thread: botThreadID) == target else { throw CancellationError() }
        // GOAT 2 assigns task IDs. Recognize both the RN deterministic ID and the host-created preset.
        let matches = rows.filter {
            $0["scheduledTaskId"] as? String == GoatBotCheckIn.routineID(botThreadID: botThreadID) ||
                ($0["boundThreadId"] as? String == botThreadID && $0["prompt"] as? String == GoatBotCheckIn.prompt)
        }
        guard matches.count <= 1 else { throw GoatCoreError.rpcFailure(message: "Choose a check-in on the computer.") }
        let baseline = try matches.first.map { row -> MobileRoutineEdit in
            let task = try Self.decodeScheduledTask(row)
            guard task.projectID == target.projectId, row["boundThreadId"] as? String == botThreadID else {
                throw GoatCoreError.rpcFailure(message: "The check-in belongs to a different thread.")
            }
            return MobileRoutineEdit(id: task.id, project: task.projectID, thread: botThreadID,
                title: task.title, prompt: row["prompt"] as? String ?? "", schedule: task.schedule,
                enabled: task.enabled, notification: row["notificationPolicy"] as? String)
        }
        let edit = MobileRoutineEdit(id: baseline?.id, project: target.projectId, thread: botThreadID,
            title: baseline?.title ?? GoatBotCheckIn.title, prompt: baseline?.prompt ?? GoatBotCheckIn.prompt,
            schedule: .fixedTime(timeOfDay: timeOfDay, weekdays: GoatBotCheckIn.normalized(weekdays)),
            enabled: true, notification: "important_updates")
        _ = try await saveRoutine(environmentID: env, input: edit, baseline: baseline)
    }
}
