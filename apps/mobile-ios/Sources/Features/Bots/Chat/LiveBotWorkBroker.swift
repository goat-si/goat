import Foundation

/// What the host last said about one bot's work on this connection: the ledger rows (`bot_work_changed`) and whether
/// it runs the stall watchdog (`host_status.botStallAlerts` / `botStallStop`).
public struct BotWorkLiveState: Sendable, Equatable {
    /// Nil until the host sends this bot's rows on this connection.
    public var rows: [BotWorkRowRecord]?
    public var stallAlerts: Bool
    /// The host stops a stalled worker only while that exact run and quiet stretch lasts. A host without it gets Open task.
    public var stallStop: Bool
    /// `host_status.poolBrain`; nil while the Pool is off.
    public var poolBrain: GoatBotPoolBrain?

    public init(
        rows: [BotWorkRowRecord]? = nil, stallAlerts: Bool = false, stallStop: Bool = false, poolBrain: GoatBotPoolBrain? = nil
    ) {
        self.poolBrain = poolBrain
        self.rows = rows
        self.stallAlerts = stallAlerts
        self.stallStop = stallStop
    }
}

/// Fans `bot_work_changed` out to the open bot chat. Rows and capabilities belong to one connection: a cards reset
/// drops the rows (`hostStore.ts:435`) and a lost socket drops both, then the host sends them again.
final class LiveBotWorkBroker: @unchecked Sendable {
    private struct Host {
        var rowsByBotID: [String: [BotWorkRowRecord]] = [:]
        var stallAlerts = false
        var stallStop = false
        var poolBrain: GoatBotPoolBrain?
        var executionMachineDefaults = false
        var turnEconomy = false
        var botTools = false
        var skillsDenylist = false
        var cacheKeepwarm = false
        var boards = false
        var remoteBoards = false
    }

    private struct Subscriber {
        let environmentID: String
        let botID: String
        let continuation: AsyncStream<BotWorkLiveState>.Continuation
    }

    private let lock = NSLock()
    private var hosts: [String: Host] = [:]
    private var subscribers: [UUID: Subscriber] = [:]

    /// The current state first, then every change until the consumer stops.
    func subscribe(environmentID: String, botID: String) -> AsyncStream<BotWorkLiveState> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let id = UUID()
            continuation.onTermination = { [weak self] _ in StreamEnd.handle { [weak self] in self?.unsubscribe(id) } }
            lock.withLock {
                subscribers[id] = Subscriber(environmentID: environmentID, botID: botID, continuation: continuation)
                continuation.yield(stateLocked(environmentID: environmentID, botID: botID))
            }
        }
    }

    /// Always false: the dock follows its own stream, so a ledger change never reloads the workspace.
    func handleWorkChanged(_ root: [String: Any], environmentID: String) -> Bool {
        guard let botID = LiveGoatCoreClientBotSettingsStore.nonEmpty(root["botId"]),
              let rows = root["rows"] as? [[String: Any]] else { return false }
        update(environmentID) { $0.rowsByBotID[botID] = rows.compactMap(BotWorkRowRecord.init(wire:)) }
        return false
    }

    func handleHostStatus(_ root: [String: Any], environmentID: String) {
        update(environmentID) {
            $0.stallAlerts = (root["botStallAlerts"] as? Bool) ?? false
            $0.stallStop = (root["botStallStop"] as? Bool) ?? false
            $0.poolBrain = GoatBotPoolBrain(wire: root["poolBrain"], isAutomaticHub: root["poolOwner"] is [String: Any])
            $0.executionMachineDefaults = (root["executionMachineDefaults"] as? Bool) ?? false
            $0.turnEconomy = (root["botTurnEconomy"] as? Bool) ?? false
            $0.botTools = (root["botTools"] as? Bool) ?? false
            $0.skillsDenylist = (root["botSkillsDenylist"] as? Bool) ?? false
            $0.cacheKeepwarm = (root["botCacheKeepwarm"] as? Bool) ?? false
            $0.boards = (root["boardWs"] as? Bool) ?? false
            $0.remoteBoards = (root["remoteBoard"] as? Bool) ?? false
        }
    }

    func poolBrain(environmentID: String) -> GoatBotPoolBrain? { lock.withLock { hosts[environmentID]?.poolBrain } }

    /// Whether the host keeps a default work machine per bot.
    func keepsWorkMachines(environmentID: String) -> Bool { lock.withLock { hosts[environmentID]?.executionMachineDefaults ?? false } }

    /// Whether the host keeps a bot's fast replies (`host_status.botTurnEconomy`). An older one drops the setting.
    func keepsFastReplies(environmentID: String) -> Bool { lock.withLock { hosts[environmentID]?.turnEconomy ?? false } }

    func keepsBotTools(environmentID: String) -> Bool { lock.withLock { hosts[environmentID]?.botTools ?? false } }
    func keepsSkillDenylist(environmentID: String) -> Bool { lock.withLock { hosts[environmentID]?.skillsDenylist ?? false } }
    func keepsCacheWarm(environmentID: String) -> Bool { lock.withLock { hosts[environmentID]?.cacheKeepwarm ?? false } }

    /// Whether the host has boards, and for a bot on a further computer whether it passes board calls on.
    func offersBoards(environmentID: String, isRelayed: Bool) -> Bool {
        lock.withLock { hosts[environmentID].map { $0.boards && (!isRelayed || $0.remoteBoards) } ?? false }
    }

    func resetRows(environmentID: String) { update(environmentID) { $0.rowsByBotID = [:] } }

    func removeBot(_ botID: String, environmentID: String) { update(environmentID) { $0.rowsByBotID[botID] = nil } }

    func clearEnvironment(_ environmentID: String) { update(environmentID) { $0 = Host() } }

    private func update(_ environmentID: String, _ change: (inout Host) -> Void) {
        // Yielding under the lock keeps two frames' states in order.
        lock.withLock {
            var host = hosts[environmentID] ?? Host()
            change(&host)
            hosts[environmentID] = host
            for subscriber in subscribers.values where subscriber.environmentID == environmentID {
                subscriber.continuation.yield(stateLocked(environmentID: environmentID, botID: subscriber.botID))
            }
        }
    }

    private func stateLocked(environmentID: String, botID: String) -> BotWorkLiveState {
        guard let host = hosts[environmentID] else { return BotWorkLiveState() }
        return BotWorkLiveState(rows: host.rowsByBotID[botID], stallAlerts: host.stallAlerts, stallStop: host.stallStop, poolBrain: host.poolBrain)
    }

    private func unsubscribe(_ id: UUID) { _ = lock.withLock { subscribers.removeValue(forKey: id) } }
}

extension BotWorkRowRecord {
    /// One `BotWorkRow` as `list_bot_work` and `bot_work_changed` carry it.
    init?(wire row: [String: Any]) {
        let text = LiveGoatCoreClientBotSettingsStore.nonEmpty
        guard let workKey = text(row["workKey"]), let title = text(row["title"]) else { return nil }
        self.init(
            workKey: workKey,
            threadID: text(row["threadId"]),
            title: title,
            state: BotWorkStateKind(wireValue: (row["state"] as? String) ?? ""),
            since: (row["since"] as? String) ?? "",
            machine: text(row["machine"]),
            resumeAt: text(row["resumeAt"]),
            deliverables: (row["deliverables"] as? [String: Any]).map { counts in
                BotWorkDeliverablesRecord(
                    done: max(0, (counts["done"] as? NSNumber)?.intValue ?? 0),
                    total: max(0, (counts["total"] as? NSNumber)?.intValue ?? 0)
                )
            }
        )
    }
}

extension LiveGoatCoreClientBotSettingsStore.EnvironmentSnapshot {
    /// `cards_reset`: this machine's bots and their cards start over.
    mutating func resetBots() {
        botsByID.removeAll()
        knownBotThreadIDsByBotID.removeAll()
        knownBotThreadIDs.removeAll()
        forwardedSessionCardThreadIDs.removeAll()
        botsSnapshotReady = false
    }
}
