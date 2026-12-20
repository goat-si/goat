import Foundation
import CoreFoundation

/// Complete Pool Owner snapshot parsed from `HostFrame::HostStatus.poolOwner` (`crates/goat2-contracts/src/pool_owner.rs`).
/// Preserves exact decimal counter strings for `ExpectedPoolOwner` on `send_input` and `update_bot`.
struct LiveBotPoolOwner: Equatable, Sendable {
    let clusterID: String
    let nodeID: String
    let generation: String
    let rosterRevision: String
    let roster: [String: String]
    let poolMainNodeID: String?
    let poolMainBotID: String?

    var isRemoteHub: Bool { poolMainNodeID != nil }

    var wireExpectedPoolOwner: [String: Any] {
        [
            "clusterId": clusterID,
            "nodeId": nodeID,
            "generation": generation,
            "rosterRevision": rosterRevision,
        ]
    }

    func contains(botID: String) -> Bool {
        roster.values.contains(botID)
    }

    static func parse(from hostStatusRoot: [String: Any]) -> LiveBotPoolOwner? {
        guard let ownerObj = hostStatusRoot["poolOwner"] as? [String: Any],
              let phase = (ownerObj["phase"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
              phase == "ready",
              let clusterID = LiveGoatCoreClientBotSettingsStore.nonEmpty(ownerObj["clusterId"]),
              let nodeID = LiveGoatCoreClientBotSettingsStore.nonEmpty(ownerObj["nodeId"]),
              let generation = parsePositiveCounterString(ownerObj["generation"]),
              let rosterRevision = parsePositiveCounterString(ownerObj["rosterRevision"]) else {
            return nil
        }
        if let vNum = ownerObj["v"] as? NSNumber, vNum.intValue != 1 { return nil }
        let roster = (ownerObj["roster"] as? [String: String]) ?? [:]
        let mainObj = hostStatusRoot["poolMain"] as? [String: Any]
        let poolMainNodeID = LiveGoatCoreClientBotSettingsStore.nonEmpty(mainObj?["nodeId"])
        let poolMainBotID = LiveGoatCoreClientBotSettingsStore.nonEmpty(mainObj?["botId"])
        if let poolMainNodeID, poolMainNodeID != nodeID {
            return nil
        }
        return LiveBotPoolOwner(
            clusterID: clusterID,
            nodeID: nodeID,
            generation: generation,
            rosterRevision: rosterRevision,
            roster: roster,
            poolMainNodeID: poolMainNodeID,
            poolMainBotID: poolMainBotID
        )
    }

    private static func parsePositiveCounterString(_ raw: Any?) -> String? {
        if let str = raw as? String {
            let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
            guard let val = UInt64(trimmed), val > 0, String(val) == trimmed else { return nil }
            return trimmed
        }
        if let num = raw as? NSNumber, CFGetTypeID(num) != CFBooleanGetTypeID() {
            let val = num.uint64Value
            return val > 0 ? String(val) : nil
        }
        return nil
    }
}

/// Logical-clock home claim matching `packages/contracts/src/settings.ts` (`GoatBotHomeClaim`).
struct GoatBotHomeClaim: Equatable, Sendable {
    let environmentID: String
    let claimedAt: Int64
    let claimID: String

    static func compare(_ lhs: GoatBotHomeClaim, _ rhs: GoatBotHomeClaim) -> Int {
        if lhs.claimedAt != rhs.claimedAt {
            return lhs.claimedAt < rhs.claimedAt ? -1 : 1
        }
        if lhs.claimID == rhs.claimID { return 0 }
        return lhs.claimID < rhs.claimID ? -1 : 1
    }

    static func makeNext(
        environmentID: String,
        nowMs: Int64,
        observedMax: GoatBotHomeClaim?,
        randomID: () -> String = { UUID().uuidString }
    ) -> GoatBotHomeClaim {
        let floor = max(0, nowMs)
        let logical = observedMax.map { $0.claimedAt < Int64.max ? $0.claimedAt + 1 : Int64.max } ?? 0
        return GoatBotHomeClaim(
            environmentID: environmentID,
            claimedAt: max(floor, logical),
            claimID: randomID()
        )
    }

    var wireObject: [String: Any] {
        [
            "environmentId": environmentID,
            "claimedAt": claimedAt,
            "claimId": claimID,
        ]
    }
}

/// Per-environment host capabilities, granted phone scopes, live `subscribe_cards` bot profiles
/// (`bot_changed` / `bot_removed` / `cards_reset` / `cards_caught_up`), and `settings` /
/// `proactive_changed` state cached for `LiveGoatCoreClient`'s `GoatCoreBotSettingsCalling`.
final class LiveGoatCoreClientBotSettingsStore: @unchecked Sendable {
    struct EnvironmentSnapshot: Sendable {
        var phoneHelloReceived = false
        var scopes: Set<String>?
        var hostStatusReceived = false
        var mobileRoutineCrud = false
        var timeZone: String?
        var isOwner = false
        var phones: [SettingsMeshDevice]?
        var canManageAccount: Bool {
            isOwner && scopes?.isSuperset(of: ["settings:write", "orchestration:operate"]) == true
        }
        var canManageRoutines: Bool { mobileRoutineCrud && canManageAccount }
        var settingsReceived = false
        var botChannels = false
        var slackChannel = false
        var botModelPolicy = false
        var helloBotModelPolicy = false
        var hostMemory = false
        var goatBotHomeCapability = false
        var channelLedgerSupported = false
        var poolBrainSupported = false
        var poolBrainPrimarySetNodeID: String?
        var poolBrainPrimaryNodeID: String?
        var poolBrainAnsweringNodeID: String?
        /// Complete `host_status.poolOwner` (+ optional `poolMain`) for Pool-managed `send_input` & `update_bot`.
        var poolOwner: LiveBotPoolOwner?
        /// Cached remote Pool Hub bot profiles indexed by `(hubNodeID -> botID -> JSON)` when relaying via a secondary.
        var remoteHubBotsByNodeID: [String: [String: String]] = [:]
        /// Uploaded wire attachment JSON cached per `clientKey` so retries reuse identical attachment IDs.
        var uploadedBotAttachmentsByClientKey: [String: String] = [:]
        var goatBotHomeClaim: GoatBotHomeClaim?
        var settingsReadIssuePresent = false
        var goatBotAlerts: SettingsBotAlertChoice = .needsYou
        var proactiveSettings: SettingsBotProactiveSettings?
        var proactiveDiscordConfigured: Bool?
        var fleetHomeNodeID: String?
        var modelChoices: [SettingsBotModelChoice] = []
        /// Host notification & thread server settings parsed from `HostFrame::Settings`.
        var hostNotificationSettings: HostNotificationSettings?
        var threadServerSettings: SettingsThreadServerSettings?
        /// Host OS/platform hint (`phone_hello` / `host_status`) and default execution machine setting.
        var hostPlatformIsMac = true
        var defaultExecutionMachineSetting: String?
        /// Live fleet peers parsed from `HostFrame::Fleet` / `fleet_summary` / `fleet_delta`.
        var fleetPeers: [LiveHubFleetNodeRecord] = []
        var fleetReceived = false
        /// Live `BotProfile` JSON objects streamed over `subscribe_cards` (`bot_changed` / `bot_removed`).
        var botsByID: [String: String] = [:]
        var botsSnapshotReady = false

        var supportsBotModelPolicy: Bool {
            botModelPolicy || helloBotModelPolicy
        }

        /// True only when the host explicitly advertises `goatBotHome` capability or `host_status.poolBrain`.
        var supportsHome: Bool {
            goatBotHomeCapability || poolBrainSupported
        }

        var supportsBot: Bool {
            channelLedgerSupported || poolBrainSupported
        }

        func canWriteSettings(connected: Bool) -> Bool {
            guard connected, phoneHelloReceived, !settingsReadIssuePresent else { return false }
            guard let scopes else { return true }
            return scopes.contains("settings:write")
        }

        func canOperate(connected: Bool) -> Bool {
            guard connected, phoneHelloReceived else { return false }
            guard let scopes else { return true }
            return scopes.contains("orchestration:operate")
        }
    }

    private let lock = NSLock()
    let terminalOutput = LiveTerminalOutputBroker()
    let terminalSessions = LiveTerminalSessionStore()
    var onTerminalStateChanged: (@Sendable (_ environmentID: String, _ terminalID: String, _ status: TerminalStatus, _ exitCode: Int?) -> Void)?
    let boardEvents = LiveBoardEventBroker()
    let gitProgress = LiveGitProgressBroker()
    let runtimeStore = LiveThreadRuntimeStore()
    private var byEnv: [String: EnvironmentSnapshot] = [:]
    private var observedMaxHomeClaim: GoatBotHomeClaim?
    private var hostStatusWaitersByEnv: [String: [UUID: CheckedContinuation<Bool, Never>]] = [:]
    private var settingsWaitersByEnv: [String: [UUID: CheckedContinuation<Bool, Never>]] = [:]
    private var botsSnapshotWaitersByEnv: [String: [UUID: CheckedContinuation<Bool, Never>]] = [:]
    private var phoneWaiters: [String: [UUID: CheckedContinuation<Bool, Never>]] = [:]
    private var waiterTimeoutTasks: [UUID: Task<Void, Never>] = [:]

    func clearEnvironment(_ environmentID: String) {
        let (waiters, tasks): ([CheckedContinuation<Bool, Never>], [Task<Void, Never>]) = lock.withLock {
            _ = byEnv.removeValue(forKey: environmentID)
            let hs = hostStatusWaitersByEnv.removeValue(forKey: environmentID) ?? [:]
            let st = settingsWaitersByEnv.removeValue(forKey: environmentID) ?? [:]
            let bs = botsSnapshotWaitersByEnv.removeValue(forKey: environmentID) ?? [:]
            let phones = phoneWaiters.removeValue(forKey: environmentID) ?? [:]
            var cancelledTasks: [Task<Void, Never>] = []
            for id in hs.keys { if let t = waiterTimeoutTasks.removeValue(forKey: id) { cancelledTasks.append(t) } }
            for id in st.keys { if let t = waiterTimeoutTasks.removeValue(forKey: id) { cancelledTasks.append(t) } }
            for id in bs.keys { if let t = waiterTimeoutTasks.removeValue(forKey: id) { cancelledTasks.append(t) } }
            for id in phones.keys { if let t = waiterTimeoutTasks.removeValue(forKey: id) { cancelledTasks.append(t) } }
            return (Array(hs.values) + Array(st.values) + Array(bs.values) + Array(phones.values), cancelledTasks)
        }
        terminalOutput.clearEnvironment(environmentID)
        boardEvents.clearEnvironment(environmentID)
        gitProgress.clearEnvironment(environmentID)
        runtimeStore.clearEnvironment(environmentID)
        LiveLoopbackAssetServer.shared.clearEnvironment(environmentID)
        LiveReviewCommentDraftStore.shared.clearEnvironment(environmentID)
        for task in tasks { task.cancel() }
        for waiter in waiters { waiter.resume(returning: false) }
    }

    func cancelHostStatusWaiters(for environmentID: String) {
        // The transport calls this on active socket loss. Never reuse an old grant or bot session.
        clearEnvironment(environmentID)
    }

    func cancelAllHostStatusWaiters() {
        let (waiters, tasks, envIDs): ([CheckedContinuation<Bool, Never>], [Task<Void, Never>], [String]) = lock.withLock {
            let envs = Array(byEnv.keys)
            let hs = hostStatusWaitersByEnv.values.flatMap(\.values)
            let st = settingsWaitersByEnv.values.flatMap(\.values)
            let bs = botsSnapshotWaitersByEnv.values.flatMap(\.values)
            let allTasks = Array(waiterTimeoutTasks.values)
            hostStatusWaitersByEnv.removeAll()
            settingsWaitersByEnv.removeAll()
            botsSnapshotWaitersByEnv.removeAll()
            waiterTimeoutTasks.removeAll()
            let phones = phoneWaiters.values.flatMap(\.values)
            phoneWaiters.removeAll()
            return (hs + st + bs + phones, allTasks, envs)
        }
        terminalOutput.finishAll()
        terminalSessions.clearAll()
        for envID in envIDs {
            boardEvents.clearEnvironment(envID)
            gitProgress.clearEnvironment(envID)
            runtimeStore.clearEnvironment(envID)
            LiveLoopbackAssetServer.shared.clearEnvironment(envID)
            LiveReviewCommentDraftStore.shared.clearEnvironment(envID)
        }
        for task in tasks { task.cancel() }
        for waiter in waiters { waiter.resume(returning: false) }
    }

    /// Awaits `settings` for `environmentID` up to `timeoutNanoseconds`.
    func waitForSettings(
        environmentID: String,
        timeoutNanoseconds: UInt64,
        isStillConnected: @escaping @Sendable () -> Bool = { true }
    ) async -> Bool {
        await waitForCondition(
            environmentID: environmentID,
            timeoutNanoseconds: timeoutNanoseconds,
            isStillConnected: isStillConnected,
            isReady: { byEnv[$0]?.settingsReceived == true },
            storeWaiter: { env, id, cont in
                var waiters = settingsWaitersByEnv[env] ?? [:]
                waiters[id] = cont
                settingsWaitersByEnv[env] = waiters
            },
            removeWaiter: { [weak self] env, id in
                guard let self, var waiters = self.settingsWaitersByEnv[env], let cont = waiters.removeValue(forKey: id) else {
                    return nil
                }
                if waiters.isEmpty { self.settingsWaitersByEnv.removeValue(forKey: env) }
                else { self.settingsWaitersByEnv[env] = waiters }
                return cont
            }
        )
    }

    /// Awaits `host_status` for `environmentID` up to `timeoutNanoseconds`.
    func waitForHostStatus(
        environmentID: String,
        timeoutNanoseconds: UInt64,
        isStillConnected: @escaping @Sendable () -> Bool = { true }
    ) async -> Bool {
        await waitForCondition(
            environmentID: environmentID,
            timeoutNanoseconds: timeoutNanoseconds,
            isStillConnected: isStillConnected,
            isReady: { byEnv[$0]?.hostStatusReceived == true },
            storeWaiter: { env, id, cont in
                var waiters = hostStatusWaitersByEnv[env] ?? [:]
                waiters[id] = cont
                hostStatusWaitersByEnv[env] = waiters
            },
            removeWaiter: { [weak self] env, id in
                guard let self, var waiters = self.hostStatusWaitersByEnv[env], let cont = waiters.removeValue(forKey: id) else {
                    return nil
                }
                if waiters.isEmpty { self.hostStatusWaitersByEnv.removeValue(forKey: env) }
                else { self.hostStatusWaitersByEnv[env] = waiters }
                return cont
            }
        )
    }

    func waitForPhones(
        environmentID: String,
        timeoutNanoseconds: UInt64,
        isStillConnected: @escaping @Sendable () -> Bool = { true }
    ) async -> Bool {
        await waitForCondition(
            environmentID: environmentID,
            timeoutNanoseconds: timeoutNanoseconds,
            isStillConnected: isStillConnected,
            isReady: { byEnv[$0]?.phones != nil },
            storeWaiter: { env, id, cont in
                var waiters = phoneWaiters[env] ?? [:]
                waiters[id] = cont
                phoneWaiters[env] = waiters
            },
            removeWaiter: { [weak self] env, id in
                guard let self, var waiters = self.phoneWaiters[env], let cont = waiters.removeValue(forKey: id) else {
                    return nil
                }
                if waiters.isEmpty { self.phoneWaiters.removeValue(forKey: env) }
                else { self.phoneWaiters[env] = waiters }
                return cont
            }
        )
    }

    /// Awaits `cards_caught_up` (or first `bot_changed`) for `environmentID` up to `timeoutNanoseconds`.
    func waitForBotsSnapshot(
        environmentID: String,
        timeoutNanoseconds: UInt64,
        isStillConnected: @escaping @Sendable () -> Bool = { true }
    ) async -> Bool {
        await waitForCondition(
            environmentID: environmentID,
            timeoutNanoseconds: timeoutNanoseconds,
            isStillConnected: isStillConnected,
            isReady: {
                guard let snap = byEnv[$0] else { return false }
                return snap.botsSnapshotReady || !snap.botsByID.isEmpty
            },
            storeWaiter: { env, id, cont in
                var waiters = botsSnapshotWaitersByEnv[env] ?? [:]
                waiters[id] = cont
                botsSnapshotWaitersByEnv[env] = waiters
            },
            removeWaiter: { [weak self] env, id in
                guard let self, var waiters = self.botsSnapshotWaitersByEnv[env], let cont = waiters.removeValue(forKey: id) else {
                    return nil
                }
                if waiters.isEmpty { self.botsSnapshotWaitersByEnv.removeValue(forKey: env) }
                else { self.botsSnapshotWaitersByEnv[env] = waiters }
                return cont
            }
        )
    }

    private func waitForCondition(
        environmentID: String,
        timeoutNanoseconds: UInt64,
        isStillConnected: @escaping @Sendable () -> Bool,
        isReady: (String) -> Bool,
        storeWaiter: (String, UUID, CheckedContinuation<Bool, Never>) -> Void,
        removeWaiter: @escaping @Sendable (String, UUID) -> CheckedContinuation<Bool, Never>?
    ) async -> Bool {
        if lock.withLock({ isReady(environmentID) }) {
            return true
        }
        guard timeoutNanoseconds > 0, isStillConnected() else { return false }

        let waiterID = UUID()
        let finish: @Sendable (Bool) -> Void = { [weak self] result in
            guard let self else { return }
            let (cont, task): (CheckedContinuation<Bool, Never>?, Task<Void, Never>?) = self.lock.withLock {
                let removed = removeWaiter(environmentID, waiterID)
                let timer = self.waiterTimeoutTasks.removeValue(forKey: waiterID)
                return (removed, timer)
            }
            task?.cancel()
            cont?.resume(returning: result)
        }

        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                let immediate: Bool? = lock.withLock {
                    if isReady(environmentID) { return true }
                    if !isStillConnected() || Task.isCancelled { return false }
                    storeWaiter(environmentID, waiterID, continuation)
                    waiterTimeoutTasks[waiterID] = Task<Void, Never> {
                        do {
                            try await Task.sleep(nanoseconds: timeoutNanoseconds)
                        } catch {
                            return
                        }
                        finish(false)
                    }
                    return nil
                }
                if let immediate {
                    continuation.resume(returning: immediate)
                }
            }
        } onCancel: {
            finish(false)
        }
    }

    func snapshot(for environmentID: String) -> EnvironmentSnapshot {
        lock.withLock { byEnv[environmentID] ?? EnvironmentSnapshot() }
    }

    private func drainWaitersLocked(
        from map: inout [String: [UUID: CheckedContinuation<Bool, Never>]],
        environmentID: String
    ) -> ([CheckedContinuation<Bool, Never>], [Task<Void, Never>]) {
        guard let removed = map.removeValue(forKey: environmentID) else { return ([], []) }
        var tasks: [Task<Void, Never>] = []
        for id in removed.keys {
            if let t = waiterTimeoutTasks.removeValue(forKey: id) { tasks.append(t) }
        }
        return (Array(removed.values), tasks)
    }

    func upsertBotProfileObject(environmentID: String, botObject: [String: Any]) {
        guard let botID = Self.nonEmpty(botObject["botId"]) else { return }
        let json = LiveGoatCoreClientProjections.encodeJSON(botObject)
        let (waiters, tasks): ([CheckedContinuation<Bool, Never>], [Task<Void, Never>]) = lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            entry.botsByID[botID] = json
            byEnv[environmentID] = entry
            return drainWaitersLocked(from: &botsSnapshotWaitersByEnv, environmentID: environmentID)
        }
        for task in tasks { task.cancel() }
        for waiter in waiters { waiter.resume(returning: true) }
    }

    func replaceRemoteHubBotProfiles(
        transportEnvironmentID: String,
        hubNodeID: String,
        botObjects: [[String: Any]]
    ) {
        var mapped: [String: String] = [:]
        mapped.reserveCapacity(botObjects.count)
        for botObj in botObjects {
            guard let botID = Self.nonEmpty(botObj["botId"]) else { continue }
            mapped[botID] = LiveGoatCoreClientProjections.encodeJSON(botObj)
        }
        lock.withLock {
            var entry = byEnv[transportEnvironmentID] ?? EnvironmentSnapshot()
            entry.remoteHubBotsByNodeID[hubNodeID] = mapped
            byEnv[transportEnvironmentID] = entry
        }
    }

    func cachedUploadedBotAttachments(environmentID: String, clientKey: String) -> [[String: Any]]? {
        guard let raw = lock.withLock({ byEnv[environmentID]?.uploadedBotAttachmentsByClientKey[clientKey] }) else {
            return nil
        }
        return LiveGoatCoreClientProjections.parseJSONArray(raw)
    }

    func saveUploadedBotAttachments(environmentID: String, clientKey: String, attachments: [[String: Any]]) {
        guard JSONSerialization.isValidJSONObject(attachments),
              let data = try? JSONSerialization.data(withJSONObject: attachments, options: [.sortedKeys]),
              let encoded = String(data: data, encoding: .utf8) else {
            return
        }
        lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            if entry.uploadedBotAttachmentsByClientKey.count >= 64 {
                entry.uploadedBotAttachmentsByClientKey.removeAll()
            }
            entry.uploadedBotAttachmentsByClientKey[clientKey] = encoded
            byEnv[environmentID] = entry
        }
    }

    func clearUploadedBotAttachments(environmentID: String, clientKey: String) {
        lock.withLock {
            _ = byEnv[environmentID]?.uploadedBotAttachmentsByClientKey.removeValue(forKey: clientKey)
        }
    }

    func upsertRemoteHubBotProfile(
        transportEnvironmentID: String,
        hubNodeID: String,
        botObject: [String: Any]
    ) {
        guard let botID = Self.nonEmpty(botObject["botId"]) else { return }
        let json = LiveGoatCoreClientProjections.encodeJSON(botObject)
        lock.withLock {
            var entry = byEnv[transportEnvironmentID] ?? EnvironmentSnapshot()
            var hubMap = entry.remoteHubBotsByNodeID[hubNodeID] ?? [:]
            hubMap[botID] = json
            entry.remoteHubBotsByNodeID[hubNodeID] = hubMap
            byEnv[transportEnvironmentID] = entry
        }
    }

    func currentObservedMaxHomeClaim() -> GoatBotHomeClaim? {
        lock.withLock { observedMaxHomeClaim }
    }

    func recordObservedHomeClaim(_ claim: GoatBotHomeClaim) {
        lock.withLock {
            if let existing = observedMaxHomeClaim {
                if GoatBotHomeClaim.compare(claim, existing) > 0 {
                    observedMaxHomeClaim = claim
                }
            } else {
                observedMaxHomeClaim = claim
            }
        }
    }

    func updateHostReportedGoatBotHomeClaim(environmentID: String, claim: GoatBotHomeClaim?) {
        lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            entry.settingsReceived = true
            entry.goatBotHomeClaim = claim
            byEnv[environmentID] = entry
            if let claim {
                if let existing = observedMaxHomeClaim {
                    if GoatBotHomeClaim.compare(claim, existing) > 0 {
                        observedMaxHomeClaim = claim
                    }
                } else {
                    observedMaxHomeClaim = claim
                }
            }
        }
    }

    func updateHostReportedPoolPrimary(environmentIDs: [String], primarySet: String?) {
        lock.withLock {
            for envID in environmentIDs {
                var entry = byEnv[envID] ?? EnvironmentSnapshot()
                entry.poolBrainPrimarySetNodeID = primarySet
                if let primarySet {
                    entry.poolBrainPrimaryNodeID = primarySet
                }
                byEnv[envID] = entry
            }
        }
    }

    func updateLocalAlerts(environmentID: String, choice: SettingsBotAlertChoice) {
        lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            entry.goatBotAlerts = choice
            byEnv[environmentID] = entry
        }
    }

    func updateLocalProactiveSettings(environmentID: String, settings: SettingsBotProactiveSettings) {
        lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            entry.proactiveSettings = settings
            byEnv[environmentID] = entry
        }
    }

    func updateLocalProactiveDiscordToken(environmentID: String, configured: Bool) {
        lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            entry.proactiveDiscordConfigured = configured
            byEnv[environmentID] = entry
        }
    }

    func updateLocalHostNotificationSettings(environmentID: String, settings: HostNotificationSettings) {
        lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            entry.hostNotificationSettings = settings
            byEnv[environmentID] = entry
        }
    }

    func updateLocalThreadServerSettings(environmentID: String, settings: SettingsThreadServerSettings) {
        lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            entry.threadServerSettings = settings
            byEnv[environmentID] = entry
        }
    }

    static func parseHostNotificationSettings(_ obj: [String: Any]) -> HostNotificationSettings {
        let mode = (obj["turnCompleteMode"] as? String).flatMap(TurnCompleteNotificationMode.init(rawValue:)) ?? .unfocused
        let phoneOnly = (obj["phoneOnlyWhenAway"] as? Bool) ?? true
        let awayAfter = (obj["awayAfterSecs"] as? Int) ?? 60
        let heldEscalation = (obj["heldEscalationSecs"] as? Int) ?? 30
        let muteExempt = (obj["muteExemptNeedsYou"] as? Bool) ?? true
        let agentScope = (obj["agentScope"] as? String).flatMap(AgentNotificationScope.init(rawValue:))
        let quietHours: HostQuietHours? = (obj["quietHours"] as? [String: Any]).map { q in
            HostQuietHours(
                enabled: (q["enabled"] as? Bool) ?? false,
                start: (q["start"] as? String) ?? "22:00",
                end: (q["end"] as? String) ?? "08:00",
                timezone: (q["timezone"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            )
        }
        return HostNotificationSettings(
            quietHours: quietHours,
            turnCompleteMode: mode,
            phoneOnlyWhenAway: phoneOnly,
            awayAfterSecs: awayAfter,
            heldEscalationSecs: heldEscalation,
            muteExemptNeedsYou: muteExempt,
            agentScope: agentScope
        )
    }

    static func parseThreadServerSettings(_ obj: [String: Any], canWrite: Bool) -> SettingsThreadServerSettings {
        let autoResume = (obj["autoResumeLimitedThreads"] as? Bool) ?? false
        let snoozeLimited = (obj["snoozeLimitedThreads"] as? Bool) ?? false
        let autoSettleOnMerge = (obj["sidebarAutoSettleOnMerge"] as? Bool) ?? true
        let afterDays = (obj["sidebarAutoSettleAfterDays"] as? Int)
            ?? (obj["autoSettleAfterDays"] as? Int)
        return SettingsThreadServerSettings(
            autoResumeLimitedThreads: autoResume,
            snoozeLimitedThreads: snoozeLimited,
            autoSettleOnMerge: autoSettleOnMerge,
            autoSettleAfterDays: afterDays,
            canWrite: canWrite
        )
    }

    /// Parses a single `FleetMachine` (`HostFrame::Fleet`) or `FleetMachineSummary` (`HostFrame::FleetSummary` / `HostFrame::FleetDelta`).
    private static func parseFleetMachineRow(_ row: [String: Any], homeID: String?) -> LiveHubFleetNodeRecord? {
        // `HostFrame::Fleet` wraps `MachineStatus` in `row["status"]` with `status.machine.{nodeId, name}`.
        // `HostFrame::FleetSummary` / `FleetDelta` carries `row["machine"].{nodeId, name}` directly.
        let statusObj = row["status"] as? [String: Any]
        let machineObj = (statusObj?["machine"] as? [String: Any]) ?? (row["machine"] as? [String: Any])
        guard let id = nonEmpty(machineObj?["nodeId"])
            ?? nonEmpty(row["nodeId"])
            ?? nonEmpty(row["id"]) else {
            return nil
        }
        if (statusObj?["hidden"] as? Bool) == true || (row["hidden"] as? Bool) == true {
            return nil
        }
        let name = nonEmpty(machineObj?["name"])
            ?? nonEmpty(row["name"])
            ?? nonEmpty(row["label"])
            ?? id
        let state = (nonEmpty(statusObj?["state"])
            ?? nonEmpty(row["state"])
            ?? nonEmpty(row["status"])
            ?? "").lowercased()
        let online = (row["online"] as? Bool)
            ?? (row["connected"] as? Bool)
            ?? (state == "online" || state == "connected")
        let isLocalHostEntry = statusObj != nil && nonEmpty(row["penNodeId"]) == nil && statusObj?["link"] == nil
        let isHub = (row["isHub"] as? Bool) ?? (id == homeID) || isLocalHostEntry
        let linkObj = statusObj?["link"] as? [String: Any]
        let pathObj = row["path"] as? [String: Any]
        let transport = nonEmpty(linkObj?["kind"])
            ?? nonEmpty(pathObj?["kind"])
            ?? nonEmpty(row["transport"])
            ?? nonEmpty(row["routeKind"])
        let routes = (row["routes"] as? [String]).flatMap { $0.isEmpty ? nil : $0.joined(separator: ", ") }
            ?? nonEmpty(pathObj?["detail"])
        let lastSeen = nonEmpty(statusObj?["lastSeenAt"])
            ?? nonEmpty(row["lastSeenAt"])
            ?? nonEmpty(row["lastSeenText"])
        let badges = (row["classes"] as? [String]) ?? (row["classBadges"] as? [String]) ?? []
        let facts = (row["facts"] as? [String]) ?? []
        let missing = (row["missingClis"] as? [String]) ?? (row["missingCLIs"] as? [String]) ?? []
        let enabledFlag = (statusObj?["enabled"] as? Bool) ?? (row["enabled"] as? Bool)
        let childOptIn = (row["childOptIn"] as? Bool) ?? enabledFlag
        let removable = (row["removable"] as? Bool) ?? !isHub
        return LiveHubFleetNodeRecord(
            nodeID: id,
            name: name,
            isOnline: online,
            isHub: isHub,
            transportSummary: transport,
            routesSummary: routes,
            lastSeenText: lastSeen,
            classBadges: badges,
            facts: facts,
            missingCLIs: missing,
            childOptIn: childOptIn,
            removable: removable
        )
    }

    private static func parseFleetPeers(from root: [String: Any], existing: [LiveHubFleetNodeRecord]) -> [LiveHubFleetNodeRecord]? {
        let snapshotObj = (root["snapshot"] as? [String: Any]) ?? root
        let homeID = nonEmpty(root["homeNodeId"]) ?? nonEmpty((snapshotObj["home"] as? [String: Any])?["nodeId"])

        // Incremental `HostFrame::FleetDelta`: apply `updated` and `removed` to existing peers.
        if (root["type"] as? String) == "fleet_delta" || root["updated"] != nil || root["removed"] != nil {
            var map: [String: LiveHubFleetNodeRecord] = Dictionary(uniqueKeysWithValues: existing.map { ($0.nodeID, $0) })
            if let removed = root["removed"] as? [String] {
                for id in removed { map.removeValue(forKey: id) }
            }
            if let updated = root["updated"] as? [[String: Any]] {
                for row in updated {
                    if let parsed = parseFleetMachineRow(row, homeID: homeID) {
                        map[parsed.nodeID] = parsed
                    }
                }
            }
            return map.values.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
        }

        let rawMachines = (snapshotObj["machines"] as? [[String: Any]])
            ?? (snapshotObj["nodes"] as? [[String: Any]])
            ?? (snapshotObj["peers"] as? [[String: Any]])
        guard let rawMachines else { return nil }
        return rawMachines.compactMap { parseFleetMachineRow($0, homeID: homeID) }
    }

    @discardableResult
    func handleFrame(_ frameType: String, root: [String: Any], environmentID: String) -> Bool {
        switch frameType {
        case "phone_hello":
            let hasScopesKey = root.keys.contains("scopes")
            let parsedScopes: Set<String>? = hasScopesKey
                ? ((root["scopes"] as? [String]).map(Set.init) ?? Set<String>())
                : nil
            let helloObj = root["hello"] as? [String: Any]
            let parsedCaps = Self.parseHelloCapabilities(helloObj?["capabilities"] ?? root["capabilities"])
            lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.phoneHelloReceived = true
                entry.isOwner = root["trustLevel"] as? String == "owner"
                entry.scopes = parsedScopes
                entry.hostMemory = parsedCaps.hostMemory
                entry.helloBotModelPolicy = parsedCaps.botModelPolicy
                entry.goatBotHomeCapability = parsedCaps.goatBotHome
                entry.channelLedgerSupported = parsedCaps.channelLedger
                if let platform = (root["platform"] as? String)?.lowercased() ?? (helloObj?["platform"] as? String)?.lowercased() {
                    entry.hostPlatformIsMac = platform.contains("darwin") || platform.contains("mac")
                }
                byEnv[environmentID] = entry
            }
            return false

        case "phones":
            guard let rows = root["phones"] as? [[String: Any]] else { return false }
            let phones: [SettingsMeshDevice] = rows.compactMap { row in
                guard let id = Self.nonEmpty(row["id"]), let name = Self.nonEmpty(row["name"]) else { return nil }
                return SettingsMeshDevice(id: "phone:" + id, name: name, kind: .phone,
                    platform: row["platform"] as? String, connected: row["connected"] as? Bool == true)
            }
            let (waiters, timers) = lock.withLock {
                byEnv[environmentID, default: EnvironmentSnapshot()].phones = phones
                return drainWaitersLocked(from: &phoneWaiters, environmentID: environmentID)
            }
            for timer in timers { timer.cancel() }
            for waiter in waiters { waiter.resume(returning: true) }
            return true
        case "host_status":
            let routineCapability = root["mobileRoutineCrud"] as? NSNumber
            let mobileRoutineCrud = routineCapability.map {
                CFGetTypeID($0) == CFBooleanGetTypeID() && $0.boolValue
            } ?? false
            let botChannels = (root["botChannels"] as? Bool) ?? false
            let slackChannel = (root["slackChannel"] as? Bool) ?? false
            let botModelPolicy = (root["botModelPolicy"] as? Bool) ?? false
            let poolObj = root["poolBrain"] as? [String: Any]
            let poolBrainSupported = poolObj != nil
            let poolBrainPrimarySetNodeID = Self.parseNodeID(poolObj?["primarySet"])
            let poolBrainPrimaryNodeID = Self.parseNodeID(poolObj?["primary"])
            let poolBrainAnsweringNodeID = Self.parseNodeID(poolObj?["answering"])
            let parsedPoolOwner = LiveBotPoolOwner.parse(from: root)
            let (waiters, tasks): ([CheckedContinuation<Bool, Never>], [Task<Void, Never>]) = lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.hostStatusReceived = true
                entry.mobileRoutineCrud = mobileRoutineCrud
                entry.timeZone = root["timeZone"] as? String
                entry.botChannels = botChannels
                entry.slackChannel = slackChannel
                entry.botModelPolicy = botModelPolicy
                entry.poolBrainSupported = poolBrainSupported
                entry.poolBrainPrimarySetNodeID = poolBrainPrimarySetNodeID
                entry.poolBrainPrimaryNodeID = poolBrainPrimaryNodeID
                entry.poolBrainAnsweringNodeID = poolBrainAnsweringNodeID
                entry.poolOwner = parsedPoolOwner
                byEnv[environmentID] = entry
                return drainWaitersLocked(from: &hostStatusWaitersByEnv, environmentID: environmentID)
            }
            for task in tasks { task.cancel() }
            for waiter in waiters { waiter.resume(returning: true) }
            return true

        case "cards_reset":
            runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
            if let machine = root["machine"], !(machine is NSNull) { return false }
            lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.botsByID.removeAll()
                entry.botsSnapshotReady = false
                byEnv[environmentID] = entry
            }
            return false

        case "projects", "card_changed", "cards_changed", "card_removed",
             "thread_reset", "thread_event", "thread_event_batch", "thread_pull_request":
            runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
            return false

        case "bot_changed":
            guard let botObj = root["bot"] as? [String: Any],
                  let botID = Self.nonEmpty(botObj["botId"]) ?? Self.nonEmpty(botObj["id"]) else { return false }
            let encoded = LiveGoatCoreClientProjections.encodeJSON(botObj)
            let (waiters, tasks): ([CheckedContinuation<Bool, Never>], [Task<Void, Never>]) = lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.botsByID[botID] = encoded
                byEnv[environmentID] = entry
                return drainWaitersLocked(from: &botsSnapshotWaitersByEnv, environmentID: environmentID)
            }
            for task in tasks { task.cancel() }
            for waiter in waiters { waiter.resume(returning: true) }
            return true

        case "bot_removed":
            guard let botID = Self.nonEmpty(root["botId"]) else { return false }
            lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.botsByID.removeValue(forKey: botID)
                byEnv[environmentID] = entry
            }
            return true

        case "cards_caught_up":
            let (waiters, tasks): ([CheckedContinuation<Bool, Never>], [Task<Void, Never>]) = lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.botsSnapshotReady = true
                byEnv[environmentID] = entry
                return drainWaitersLocked(from: &botsSnapshotWaitersByEnv, environmentID: environmentID)
            }
            for task in tasks { task.cancel() }
            for waiter in waiters { waiter.resume(returning: true) }
            return false

        case "settings":
            if let machine = root["machine"], !(machine is NSNull) { return false }
            let settingsObj = root["settings"] as? [String: Any]
            let hasReadIssue = root["settingsReadIssue"].map { !($0 is NSNull) } ?? false
            let parsedAlerts = (settingsObj?["goatBotAlerts"] as? String).flatMap(SettingsBotAlertChoice.init(rawValue:))
            let parsedProactive = (settingsObj?["proactiveBot"] as? [String: Any]).map(Self.parseProactiveSettings)
            let parsedHomeClaim = Self.parseGoatBotHomeClaim(settingsObj?["goatBotHome"])
            let parsedNotifications = (settingsObj?["notifications"] as? [String: Any]).map(Self.parseHostNotificationSettings)
            let parsedDefaultExec = Self.nonEmpty(settingsObj?["defaultExecutionMachine"])
            let (waiters, tasks): ([CheckedContinuation<Bool, Never>], [Task<Void, Never>]) = lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.settingsReceived = true
                entry.settingsReadIssuePresent = hasReadIssue
                if let parsedAlerts { entry.goatBotAlerts = parsedAlerts }
                if let parsedProactive { entry.proactiveSettings = parsedProactive }
                if let parsedNotifications { entry.hostNotificationSettings = parsedNotifications }
                if let settingsObj {
                    entry.threadServerSettings = Self.parseThreadServerSettings(
                        settingsObj,
                        canWrite: entry.canWriteSettings(connected: true)
                    )
                    entry.defaultExecutionMachineSetting = parsedDefaultExec
                }
                if settingsObj != nil { entry.goatBotHomeClaim = parsedHomeClaim }
                if let parsedHomeClaim {
                    if let existing = observedMaxHomeClaim {
                        if GoatBotHomeClaim.compare(parsedHomeClaim, existing) > 0 { observedMaxHomeClaim = parsedHomeClaim }
                    } else {
                        observedMaxHomeClaim = parsedHomeClaim
                    }
                }
                byEnv[environmentID] = entry
                return drainWaitersLocked(from: &settingsWaitersByEnv, environmentID: environmentID)
            }
            for task in tasks { task.cancel() }
            for waiter in waiters { waiter.resume(returning: true) }
            return true

        case "proactive_changed":
            let statusObj = root["status"] as? [String: Any]
            let discordConfigured = statusObj?["discordTokenConfigured"] as? Bool
            lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                if let discordConfigured { entry.proactiveDiscordConfigured = discordConfigured }
                byEnv[environmentID] = entry
            }
            return true

        case "fleet", "fleet_summary", "fleet_delta":
            let snapshotObj = (root["snapshot"] as? [String: Any]) ?? root
            let homeObj = snapshotObj["home"] as? [String: Any]
            let hasExplicitHomeKey = root.keys.contains("homeNodeId")
            let homeNodeID = Self.nonEmpty(root["homeNodeId"]) ?? Self.nonEmpty(homeObj?["nodeId"])
            lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.fleetReceived = true
                if let homeNodeID {
                    entry.fleetHomeNodeID = homeNodeID
                } else if hasExplicitHomeKey {
                    entry.fleetHomeNodeID = nil
                }
                if let parsedPeers = Self.parseFleetPeers(from: root, existing: entry.fleetPeers) {
                    entry.fleetPeers = parsedPeers
                }
                byEnv[environmentID] = entry
            }
            return false

        case "terminal_output":
            if let termID = Self.nonEmpty(root["terminalId"]) ?? Self.nonEmpty(root["id"]) {
                let subID = Self.nonEmpty(root["subId"])
                let reset = (root["reset"] as? Bool) ?? false
                let gap = (root["gap"] as? Bool) ?? false
                let cursor: TerminalCursor? = (root["cursor"] as? [String: Any]).flatMap { c in
                    guard let epoch = LiveGoatCoreClientProjections.uint64Value(c["epoch"]),
                          let position = LiveGoatCoreClientProjections.uint64Value(c["position"]) else {
                        return nil
                    }
                    return TerminalCursor(epoch: epoch, byteOffset: position)
                }
                let data: Data
                if let b64 = root["dataBase64"] as? String, let decoded = Data(base64Encoded: b64) {
                    data = decoded
                } else if let text = (root["data"] as? String) ?? (root["chunk"] as? String) {
                    data = Data(text.utf8)
                } else {
                    data = Data()
                }
                let remoteNodeID = terminalOutput.remoteNodeID(forSubID: subID)
                if let cursor {
                    _ = terminalSessions.updateCursor(
                        transportEnvironmentID: environmentID,
                        remoteNodeID: remoteNodeID,
                        rawTerminalID: termID,
                        cursor: cursor
                    )
                }
                terminalOutput.publishOutput(
                    subID: subID,
                    environmentID: environmentID,
                    sessionID: termID,
                    data: data,
                    reset: reset,
                    gap: gap,
                    cursor: cursor
                )
                // A `reset: true` replay after `signaled` / `core_disconnected` recovers a `.reconnecting`
                // session back to `.running` (never reviving an already `.exited` session).
                if reset,
                   let existing = terminalSessions.lookupByWire(
                       transportEnvironmentID: environmentID,
                       remoteNodeID: remoteNodeID,
                       rawTerminalID: termID
                   ),
                   existing.item.status == .reconnecting {
                    let updated = terminalSessions.updateStatus(
                        transportEnvironmentID: environmentID,
                        remoteNodeID: remoteNodeID,
                        rawTerminalID: termID,
                        status: .running,
                        exitCode: nil
                    )
                    terminalOutput.publishLifecycle(
                        subID: subID,
                        environmentID: environmentID,
                        sessionID: termID,
                        event: .statusChanged(status: .running, exitCode: nil)
                    )
                    onTerminalStateChanged?(environmentID, updated?.item.sessionID ?? termID, .running, nil)
                }
            }
            return false

        case "terminal_exited":
            if let termID = Self.nonEmpty(root["terminalId"]) ?? Self.nonEmpty(root["id"]) {
                let subID = Self.nonEmpty(root["subId"])
                let reason = (root["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? "exited"
                let exitCode = (root["exitCode"] as? NSNumber).map {
                    CFGetTypeID($0) == CFBooleanGetTypeID() ? nil : $0.intValue
                } ?? nil
                let remoteNodeID = terminalOutput.remoteNodeID(forSubID: subID)
                // Per `crates/goat2-contracts/src/subscribe/host_frame_vcs_runtime.rs:156-168` & `terminal.rs:50-60`:
                // `signaled` and `core_disconnected` keep the subscription open while herdr-core starts a new
                // shell or reattaches (`terminal_output` with `reset: true`). Do NOT finish the stream or mark `.exited`.
                if reason == "signaled" || reason == "core_disconnected" {
                    terminalOutput.forgetCursor(
                        environmentID: environmentID,
                        remoteNodeID: remoteNodeID,
                        rawTerminalID: termID
                    )
                    let updated = terminalSessions.updateStatus(
                        transportEnvironmentID: environmentID,
                        remoteNodeID: remoteNodeID,
                        rawTerminalID: termID,
                        status: .reconnecting,
                        exitCode: nil
                    )
                    terminalOutput.publishLifecycle(
                        subID: subID,
                        environmentID: environmentID,
                        sessionID: termID,
                        event: .statusChanged(status: .reconnecting, exitCode: nil)
                    )
                    onTerminalStateChanged?(environmentID, updated?.item.sessionID ?? termID, .reconnecting, nil)
                } else {
                    let updated = terminalSessions.updateStatus(
                        transportEnvironmentID: environmentID,
                        remoteNodeID: remoteNodeID,
                        rawTerminalID: termID,
                        status: .exited,
                        exitCode: exitCode
                    )
                    terminalOutput.publishLifecycle(
                        subID: subID,
                        environmentID: environmentID,
                        sessionID: termID,
                        event: .exited(reason: reason, exitCode: exitCode)
                    )
                    terminalOutput.finishSession(subID: subID, environmentID: environmentID, sessionID: termID)
                    onTerminalStateChanged?(environmentID, updated?.item.sessionID ?? termID, .exited, exitCode)
                }
            }
            return false

        case "terminal_resized":
            if let termID = Self.nonEmpty(root["terminalId"]) ?? Self.nonEmpty(root["id"]),
               let cols = (root["cols"] as? NSNumber).map({ CFGetTypeID($0) == CFBooleanGetTypeID() ? nil : $0.intValue }) ?? nil,
               let rows = (root["rows"] as? NSNumber).map({ CFGetTypeID($0) == CFBooleanGetTypeID() ? nil : $0.intValue }) ?? nil,
               cols > 0, rows > 0 {
                let subID = Self.nonEmpty(root["subId"])
                let leads = root["leads"] as? Bool
                let remoteNodeID = terminalOutput.remoteNodeID(forSubID: subID)
                _ = terminalSessions.updateDimensions(
                    transportEnvironmentID: environmentID,
                    remoteNodeID: remoteNodeID,
                    rawTerminalID: termID,
                    cols: cols,
                    rows: rows
                )
                terminalOutput.publishLifecycle(
                    subID: subID,
                    environmentID: environmentID,
                    sessionID: termID,
                    event: .resized(cols: cols, rows: rows, leads: leads)
                )
            }
            return false

        case "terminal_resume":
            if let termID = Self.nonEmpty(root["terminalId"]) ?? Self.nonEmpty(root["id"]) {
                let subID = Self.nonEmpty(root["subId"])
                let resumed = (root["resumed"] as? Bool) ?? false
                let remoteNodeID = terminalOutput.remoteNodeID(forSubID: subID)
                if let cursorObj = root["cursor"] as? [String: Any],
                   let epoch = LiveGoatCoreClientProjections.uint64Value(cursorObj["epoch"]),
                   let position = LiveGoatCoreClientProjections.uint64Value(cursorObj["position"]) {
                    let cursor = TerminalCursor(epoch: epoch, byteOffset: position)
                    terminalOutput.recordCursor(
                        environmentID: environmentID,
                        remoteNodeID: remoteNodeID,
                        rawTerminalID: termID,
                        cursor: cursor
                    )
                    _ = terminalSessions.updateCursor(
                        transportEnvironmentID: environmentID,
                        remoteNodeID: remoteNodeID,
                        rawTerminalID: termID,
                        cursor: cursor
                    )
                    if let existing = terminalSessions.lookupByWire(
                        transportEnvironmentID: environmentID,
                        remoteNodeID: remoteNodeID,
                        rawTerminalID: termID
                    ), existing.item.status == .reconnecting {
                        let updated = terminalSessions.updateStatus(
                            transportEnvironmentID: environmentID,
                            remoteNodeID: remoteNodeID,
                            rawTerminalID: termID,
                            status: .running,
                            exitCode: nil
                        )
                        onTerminalStateChanged?(environmentID, updated?.item.sessionID ?? termID, .running, nil)
                    }
                    terminalOutput.publishLifecycle(
                        subID: subID,
                        environmentID: environmentID,
                        sessionID: termID,
                        event: .resumed(cursor: cursor, resumed: resumed)
                    )
                }
            }
            return false

        case "terminal_status":
            if let termID = Self.nonEmpty(root["terminalId"]) ?? Self.nonEmpty(root["id"]) {
                let subID = Self.nonEmpty(root["subId"])
                let rawStatus = (root["status"] as? String)?.lowercased()
                let live = root["live"] as? Bool
                let status: TerminalStatus
                switch rawStatus {
                case "error": status = .error
                case "exited": status = .exited
                case "starting": status = .starting
                case "running": status = .running
                default:
                    status = (live == false) ? .exited : .running
                }
                let exitCode = (root["exitCode"] as? NSNumber).map {
                    CFGetTypeID($0) == CFBooleanGetTypeID() ? nil : $0.intValue
                } ?? nil
                let remoteNodeID = terminalOutput.remoteNodeID(forSubID: subID)
                if status == .exited {
                    terminalOutput.forgetCursor(
                        environmentID: environmentID,
                        remoteNodeID: remoteNodeID,
                        rawTerminalID: termID
                    )
                }
                let updated = terminalSessions.updateStatus(
                    transportEnvironmentID: environmentID,
                    remoteNodeID: remoteNodeID,
                    rawTerminalID: termID,
                    status: status,
                    exitCode: exitCode
                )
                terminalOutput.publishLifecycle(
                    subID: subID,
                    environmentID: environmentID,
                    sessionID: termID,
                    event: .statusChanged(status: status, exitCode: exitCode)
                )
                onTerminalStateChanged?(environmentID, updated?.item.sessionID ?? termID, status, exitCode)
            }
            return false

        case "error":
            if let subID = Self.nonEmpty(root["subId"]) {
                let errorObj = root["error"] as? [String: Any]
                let message = Self.nonEmpty(errorObj?["message"])
                    ?? Self.nonEmpty(root["message"])
                    ?? Self.nonEmpty(errorObj?["reason"])
                    ?? "Terminal subscription failed."
                terminalOutput.failSubscription(subID: subID, environmentID: environmentID, message: message)
            }
            return false

        case "board_update":
            boardEvents.recordBoardUpdate(environmentID: environmentID, root: root)
            return false

        case "git_action_progress":
            gitProgress.publish(environmentID: environmentID, root: root)
            return false

        case "providers":
            guard let providers = root["providers"] as? [[String: Any]] else { return false }
            let targetEnv = Self.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
            let choices = Self.parseBotModelChoices(from: providers)
            lock.withLock {
                var entry = byEnv[targetEnv] ?? EnvironmentSnapshot()
                entry.modelChoices = choices
                byEnv[targetEnv] = entry
            }
            return false

        default:
            return false
        }
    }
}
