import Foundation
import CoreFoundation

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
        var botModelPolicy = false, quotedReply = false
        var botProposals = false
        var artifactsSupported = false
        var helloBotModelPolicy = false, helloQuotedReply = false
        var hostMemory = false
        var goatBotHomeCapability = false
        var channelLedgerSupported = false
        var poolBrainSupported = false
        var poolBrainPrimarySetNodeID: String?
        var poolBrainPrimaryNodeID: String?
        var poolBrainAnsweringNodeID: String?
        /// Complete `host_status.poolOwner` (+ optional `poolMain`) for Pool-managed `send_input` & `update_bot`.
        var poolOwner: LiveBotPoolOwner?
        /// Sticky per-connection flag set whenever `host_status` carries `poolOwner` or `poolMain`
        /// (even while `phase == "waiting"` / `"recovering"`), matching RN `mobilePoolOwner.ts:95` (`P1-1`).
        var poolMembershipObserved = false
        /// Cached remote Pool Hub bot profiles indexed by `(hubNodeID -> botID -> JSON)` when relaying via a secondary.
        var remoteHubBotsByNodeID: [String: [String: String]] = [:]
        /// Uploaded wire attachment JSON cached per `clientKey` so retries reuse identical attachment IDs.
        var uploadedBotAttachmentsByClientKey: [LiveGoatCoreClient.BotUploadKey: String] = [:]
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
        /// Thread IDs owned by each known bot (`sessionThreadId` + open `chatTabs`) for O(1) `sessionStore` card filtering.
        var knownBotThreadIDsByBotID: [String: Set<String>] = [:]
        var knownBotThreadIDs: Set<String> = []
        /// Thread IDs of bot-owned cards (including worker/child threads) forwarded to `sessionStore`,
        /// ensuring subsequent `card_removed` frames are always forwarded so `owned_asks` never leaks.
        var forwardedSessionCardThreadIDs: Set<String> = []
        var botsSnapshotReady = false

        mutating func rebuildKnownBotThreadIDs() {
            var all: Set<String> = []
            for ids in knownBotThreadIDsByBotID.values {
                all.formUnion(ids)
            }
            knownBotThreadIDs = all
        }

        var supportsBotModelPolicy: Bool {
            botModelPolicy || helloBotModelPolicy
        }
        var supportsQuotedReply: Bool { quotedReply || helloQuotedReply }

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
    private var _perfFallbackEncodeJSONCount = 0
    private var _perfSessionStoreIngestCount = 0
    var perfFallbackEncodeJSONCount: Int { lock.withLock { _perfFallbackEncodeJSONCount } }
    var perfSessionStoreIngestCount: Int { lock.withLock { _perfSessionStoreIngestCount } }
    func resetPerfCounters() {
        lock.withLock {
            _perfFallbackEncodeJSONCount = 0
            _perfSessionStoreIngestCount = 0
        }
    }
    let terminalOutput = LiveTerminalOutputBroker()
    let terminalSessions = LiveTerminalSessionStore()
    var onTerminalStateChanged: (@Sendable (_ environmentID: String, _ terminalID: String, _ status: TerminalStatus, _ exitCode: Int?) -> Void)?
    let boardEvents = LiveBoardEventBroker()
    let gitProgress = LiveGitProgressBroker()
    let botWork = LiveBotWorkBroker()
    let proactive = LiveProactiveFrameStore()
    let botTurns = LiveBotTurnCardStore()
    let botChats = LiveBotChatFeeds()
    let runtimeStore = LiveThreadRuntimeStore()
    let sessionStore = RustBotSessionStoreBridge()
    private var byEnv: [String: EnvironmentSnapshot] = [:]
    private var observedMaxHomeClaim: GoatBotHomeClaim?
    private var hostStatusWaitersByEnv: [String: [UUID: CheckedContinuation<Bool, Never>]] = [:]
    private var settingsWaitersByEnv: [String: [UUID: CheckedContinuation<Bool, Never>]] = [:]
    private var botsSnapshotWaitersByEnv: [String: [UUID: CheckedContinuation<Bool, Never>]] = [:]
    private var phoneWaiters: [String: [UUID: CheckedContinuation<Bool, Never>]] = [:]
    private var waiterTimeoutTasks: [UUID: Task<Void, Never>] = [:]

    func clearEnvironment(_ environmentID: String, keepsVisuals: Bool = false) {
        botTurns.clear(environmentID: environmentID)
        botChats.clear(environmentID: environmentID)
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
        botWork.clearEnvironment(environmentID)
        proactive.clearEnvironment(environmentID)
        runtimeStore.clearEnvironment(environmentID)
        sessionStore.setHostState(environmentID: environmentID, machineLabel: environmentID, isOnline: false)
        if !keepsVisuals { LiveLoopbackAssetServer.shared.clearEnvironment(environmentID) }
        LiveReviewCommentDraftStore.shared.clearEnvironment(environmentID)
        for task in tasks { task.cancel() }
        for waiter in waiters { waiter.resume(returning: false) }
    }

    func cancelHostStatusWaiters(for environmentID: String) {
        // The transport calls this on active socket loss. Never reuse an old grant or bot session.
        // The visuals on screen are already here, and every suspension of the app loses the socket. They stay until they expire.
        clearEnvironment(environmentID, keepsVisuals: true)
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
            botWork.clearEnvironment(envID)
            proactive.clearEnvironment(envID)
            runtimeStore.clearEnvironment(envID)
            sessionStore.setHostState(environmentID: envID, machineLabel: envID, isOnline: false)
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
                settingsWaitersByEnv[env, default: [:]][id] = cont
            },
            removeWaiter: { [weak self] env, id in
                guard let self, var waiters = self.settingsWaitersByEnv.removeValue(forKey: env) else {
                    return nil
                }
                let cont = waiters.removeValue(forKey: id)
                if !waiters.isEmpty { self.settingsWaitersByEnv[env] = waiters }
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
                hostStatusWaitersByEnv[env, default: [:]][id] = cont
            },
            removeWaiter: { [weak self] env, id in
                guard let self, var waiters = self.hostStatusWaitersByEnv.removeValue(forKey: env) else {
                    return nil
                }
                let cont = waiters.removeValue(forKey: id)
                if !waiters.isEmpty { self.hostStatusWaitersByEnv[env] = waiters }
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
                phoneWaiters[env, default: [:]][id] = cont
            },
            removeWaiter: { [weak self] env, id in
                guard let self, var waiters = self.phoneWaiters.removeValue(forKey: env) else {
                    return nil
                }
                let cont = waiters.removeValue(forKey: id)
                if !waiters.isEmpty { self.phoneWaiters[env] = waiters }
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
                botsSnapshotWaitersByEnv[env, default: [:]][id] = cont
            },
            removeWaiter: { [weak self] env, id in
                guard let self, var waiters = self.botsSnapshotWaitersByEnv.removeValue(forKey: env) else {
                    return nil
                }
                let cont = waiters.removeValue(forKey: id)
                if !waiters.isEmpty { self.botsSnapshotWaitersByEnv[env] = waiters }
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

    /// Mutates `byEnv[environmentID]` in place without triggering Swift dictionary CoW copies.
    private func mutateEnvLocked<T>(_ environmentID: String, _ body: (inout EnvironmentSnapshot) -> T) -> T {
        body(&byEnv[environmentID, default: EnvironmentSnapshot()])
    }

    func upsertBotProfileObject(environmentID: String, botObject: [String: Any]) {
        guard let botID = Self.nonEmpty(botObject["botId"]) else { return }
        let json = LiveGoatCoreClientProjections.encodeJSON(botObject)
        let ownedThreads = BotSessionCardFilter.extractOwnedThreadIDs(from: botObject)
        let (waiters, tasks): ([CheckedContinuation<Bool, Never>], [Task<Void, Never>]) = lock.withLock {
            mutateEnvLocked(environmentID) { entry in
                entry.botsByID[botID] = json
                entry.knownBotThreadIDsByBotID[botID] = ownedThreads
                entry.rebuildKnownBotThreadIDs()
            }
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
            mutateEnvLocked(transportEnvironmentID) { $0.remoteHubBotsByNodeID[hubNodeID] = mapped }
        }
    }

    func cachedUploadedBotAttachments(environmentID: String, clientKey: LiveGoatCoreClient.BotUploadKey) -> [[String: Any]]? {
        guard let raw = lock.withLock({ byEnv[environmentID]?.uploadedBotAttachmentsByClientKey[clientKey] }) else {
            return nil
        }
        return LiveGoatCoreClientProjections.parseJSONArray(raw)
    }

    func saveUploadedBotAttachments(environmentID: String, clientKey: LiveGoatCoreClient.BotUploadKey, attachments: [[String: Any]]) {
        guard JSONSerialization.isValidJSONObject(attachments),
              let data = try? JSONSerialization.data(withJSONObject: attachments, options: [.sortedKeys]),
              let encoded = String(data: data, encoding: .utf8) else {
            return
        }
        lock.withLock {
            mutateEnvLocked(environmentID) { entry in
                if entry.uploadedBotAttachmentsByClientKey.count >= 64 {
                    entry.uploadedBotAttachmentsByClientKey.removeAll()
                }
                entry.uploadedBotAttachmentsByClientKey[clientKey] = encoded
            }
        }
    }

    func clearUploadedBotAttachments(environmentID: String, clientKey: LiveGoatCoreClient.BotUploadKey) {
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
            mutateEnvLocked(transportEnvironmentID) { entry in
                entry.remoteHubBotsByNodeID[hubNodeID, default: [:]][botID] = json
            }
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
            mutateEnvLocked(environmentID) { entry in
                entry.settingsReceived = true
                entry.goatBotHomeClaim = claim
            }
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
                mutateEnvLocked(envID) { entry in
                    entry.poolBrainPrimarySetNodeID = primarySet
                    if let primarySet {
                        entry.poolBrainPrimaryNodeID = primarySet
                    }
                }
            }
        }
    }

    func updateLocalAlerts(environmentID: String, choice: SettingsBotAlertChoice) {
        lock.withLock { mutateEnvLocked(environmentID) { $0.goatBotAlerts = choice } }
    }

    func updateLocalProactiveSettings(environmentID: String, settings: SettingsBotProactiveSettings) {
        lock.withLock { mutateEnvLocked(environmentID) { $0.proactiveSettings = settings } }
    }

    func updateLocalProactiveDiscordToken(environmentID: String, configured: Bool) {
        lock.withLock { mutateEnvLocked(environmentID) { $0.proactiveDiscordConfigured = configured } }
    }

    func updateLocalHostNotificationSettings(environmentID: String, settings: HostNotificationSettings) {
        lock.withLock { mutateEnvLocked(environmentID) { $0.hostNotificationSettings = settings } }
    }

    func updateLocalThreadServerSettings(environmentID: String, settings: SettingsThreadServerSettings) {
        lock.withLock { mutateEnvLocked(environmentID) { $0.threadServerSettings = settings } }
    }

    func updateModelChoices(for environmentID: String, choices: [SettingsBotModelChoice]) {
        lock.withLock { mutateEnvLocked(environmentID) { $0.modelChoices = choices } }
    }

    private func resolvedFrameJSON(frameType: String, rawJSON: String?, root: [String: Any]) -> String {
        let rootType = root["type"] as? String
        if let rawJSON, !rawJSON.isEmpty, rootType == frameType {
            return rawJSON
        }
        if rootType != frameType {
            var normalized = root
            normalized["type"] = frameType
            return LiveGoatCoreClientProjections.encodeJSON(normalized)
        }
        lock.withLock { _perfFallbackEncodeJSONCount &+= 1 }
        return LiveGoatCoreClientProjections.encodeJSON(root)
    }

    private func ingestIntoSessionStore(environmentID: String, rawFrameJSON: String, nowMs: Int64) {
        lock.withLock { _perfSessionStoreIngestCount &+= 1 }
        _ = sessionStore.ingestHostFrameJSON(
            environmentID: environmentID,
            rawFrameJSON: rawFrameJSON,
            nowMs: nowMs
        )
    }

    @discardableResult
    func handleFrame(_ frameType: String, root: [String: Any], rawJSON: String? = nil, environmentID: String) -> Bool {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)
        switch frameType {
        case "phone_hello":
            let hasScopesKey = root.keys.contains("scopes")
            let parsedScopes: Set<String>? = hasScopesKey
                ? ((root["scopes"] as? [String]).map(Set.init) ?? Set<String>())
                : nil
            let helloObj = root["hello"] as? [String: Any]
            let parsedCaps = Self.parseHelloCapabilities(helloObj?["capabilities"] ?? root["capabilities"])
            let canOperate = parsedScopes?.contains("orchestration:operate") ?? true
            let canWrite = parsedScopes?.contains("settings:write") ?? false
            sessionStore.setHostState(
                environmentID: environmentID,
                machineLabel: environmentID,
                isOnline: true,
                canOperate: canOperate,
                canManageRoutines: canWrite
            )
            ingestIntoSessionStore(
                environmentID: environmentID,
                rawFrameJSON: resolvedFrameJSON(frameType: frameType, rawJSON: rawJSON, root: root),
                nowMs: nowMs
            )
            lock.withLock {
                mutateEnvLocked(environmentID) { entry in
                    entry.phoneHelloReceived = true
                    entry.isOwner = root["trustLevel"] as? String == "owner"
                    entry.scopes = parsedScopes
                    entry.hostMemory = parsedCaps.hostMemory
                    entry.helloBotModelPolicy = parsedCaps.botModelPolicy; entry.helloQuotedReply = parsedCaps.quotedReply
                    entry.goatBotHomeCapability = parsedCaps.goatBotHome
                    entry.channelLedgerSupported = parsedCaps.channelLedger
                    if let platform = (root["platform"] as? String)?.lowercased() ?? (helloObj?["platform"] as? String)?.lowercased() {
                        entry.hostPlatformIsMac = platform.contains("darwin") || platform.contains("mac")
                    }
                }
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
            let parsed = Self.parseHostStatus(root)
            botWork.handleHostStatus(root, environmentID: environmentID)
            let (waiters, tasks, changed): ([CheckedContinuation<Bool, Never>], [Task<Void, Never>], Bool) = lock.withLock {
                let didChange = mutateEnvLocked(environmentID) { entry -> Bool in
                    let nextPoolObserved = entry.poolMembershipObserved || parsed.poolPresent
                    let mut = !entry.hostStatusReceived || entry.mobileRoutineCrud != parsed.mobileRoutineCrud || entry.timeZone != parsed.timeZone
                        || entry.botChannels != parsed.botChannels || entry.slackChannel != parsed.slackChannel || entry.botModelPolicy != parsed.botModelPolicy || entry.quotedReply != parsed.quotedReply
                        || entry.botProposals != parsed.botProposals || entry.artifactsSupported != parsed.artifactsSupported
                        || entry.poolBrainSupported != parsed.poolBrainSupported || entry.poolBrainPrimarySetNodeID != parsed.poolBrainPrimarySetNodeID
                        || entry.poolBrainPrimaryNodeID != parsed.poolBrainPrimaryNodeID || entry.poolBrainAnsweringNodeID != parsed.poolBrainAnsweringNodeID
                        || entry.poolOwner != parsed.poolOwner || entry.poolMembershipObserved != nextPoolObserved
                    entry.hostStatusReceived = true; entry.mobileRoutineCrud = parsed.mobileRoutineCrud; entry.timeZone = parsed.timeZone
                    entry.botChannels = parsed.botChannels; entry.slackChannel = parsed.slackChannel; entry.botModelPolicy = parsed.botModelPolicy; entry.quotedReply = parsed.quotedReply
                    entry.botProposals = parsed.botProposals; entry.artifactsSupported = parsed.artifactsSupported
                    entry.poolBrainSupported = parsed.poolBrainSupported; entry.poolBrainPrimarySetNodeID = parsed.poolBrainPrimarySetNodeID
                    entry.poolBrainPrimaryNodeID = parsed.poolBrainPrimaryNodeID; entry.poolBrainAnsweringNodeID = parsed.poolBrainAnsweringNodeID
                    entry.poolOwner = parsed.poolOwner; entry.poolMembershipObserved = nextPoolObserved
                    return mut
                }
                let drained = drainWaitersLocked(from: &hostStatusWaitersByEnv, environmentID: environmentID)
                return (drained.0, drained.1, didChange)
            }
            for task in tasks { task.cancel() }
            for waiter in waiters { waiter.resume(returning: true) }
            return changed

        case "cards_reset":
            runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
            if let machine = root["machine"], !(machine is NSNull) { return false }
            ingestIntoSessionStore(
                environmentID: environmentID,
                rawFrameJSON: resolvedFrameJSON(frameType: frameType, rawJSON: rawJSON, root: root),
                nowMs: nowMs
            )
            lock.withLock { mutateEnvLocked(environmentID) { $0.resetBots() } }
            botWork.resetRows(environmentID: environmentID)
            return false

        case "projects", "card_changed", "cards_changed", "card_removed",
             "thread_reset", "thread_event", "thread_event_batch", "thread_pull_request":
            runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
            if frameType == "card_changed" || frameType == "cards_changed" || frameType == "card_removed" {
                let (knownThreads, forwardedThreads): (Set<String>, Set<String>) = lock.withLock {
                    guard let entry = byEnv[environmentID] else { return ([], []) }
                    return (entry.knownBotThreadIDs, entry.forwardedSessionCardThreadIDs)
                }
                if let filtered = BotSessionCardFilter.filterSessionFrame(
                    frameType: frameType,
                    root: root,
                    rawJSON: rawJSON,
                    knownBotThreadIDs: knownThreads,
                    forwardedSessionCardThreadIDs: forwardedThreads,
                    resolveFallbackJSON: {
                        resolvedFrameJSON(frameType: frameType, rawJSON: rawJSON, root: root)
                    }
                ) {
                    if !filtered.forwardedThreadIDs.isEmpty || filtered.removedThreadID != nil {
                        lock.withLock {
                            mutateEnvLocked(environmentID) { entry in
                                if !filtered.forwardedThreadIDs.isEmpty {
                                    entry.forwardedSessionCardThreadIDs.formUnion(filtered.forwardedThreadIDs)
                                }
                                if let removedID = filtered.removedThreadID {
                                    entry.forwardedSessionCardThreadIDs.remove(removedID)
                                }
                            }
                        }
                    }
                    ingestIntoSessionStore(
                        environmentID: environmentID,
                        rawFrameJSON: filtered.rawFrameJSON,
                        nowMs: nowMs
                    )
                }
            }
            return botTurns.handle(frameType, root: root, environmentID: environmentID)

        case "bot_changed":
            guard let botObj = root["bot"] as? [String: Any],
                  let botID = Self.nonEmpty(botObj["botId"]) ?? Self.nonEmpty(botObj["id"]) else { return false }
            let encoded = LiveGoatCoreClientProjections.encodeJSON(botObj)
            let ownedThreads = BotSessionCardFilter.extractOwnedThreadIDs(from: botObj)
            ingestIntoSessionStore(
                environmentID: environmentID,
                rawFrameJSON: resolvedFrameJSON(frameType: frameType, rawJSON: rawJSON, root: root),
                nowMs: nowMs
            )
            let (waiters, tasks): ([CheckedContinuation<Bool, Never>], [Task<Void, Never>]) = lock.withLock {
                mutateEnvLocked(environmentID) { entry in
                    entry.botsByID[botID] = encoded
                    entry.knownBotThreadIDsByBotID[botID] = ownedThreads
                    entry.rebuildKnownBotThreadIDs()
                }
                return drainWaitersLocked(from: &botsSnapshotWaitersByEnv, environmentID: environmentID)
            }
            for task in tasks { task.cancel() }
            for waiter in waiters { waiter.resume(returning: true) }
            return true

        case "bot_removed":
            guard let botID = Self.nonEmpty(root["botId"]) else { return false }
            ingestIntoSessionStore(
                environmentID: environmentID,
                rawFrameJSON: resolvedFrameJSON(frameType: frameType, rawJSON: rawJSON, root: root),
                nowMs: nowMs
            )
            lock.withLock {
                mutateEnvLocked(environmentID) { entry in
                    _ = entry.botsByID.removeValue(forKey: botID)
                    _ = entry.knownBotThreadIDsByBotID.removeValue(forKey: botID)
                    entry.rebuildKnownBotThreadIDs()
                }
            }
            botWork.removeBot(botID, environmentID: environmentID)
            return true

        case "bot_work_changed":
            return botWork.handleWorkChanged(root, environmentID: environmentID)

        case "cards_caught_up":
            ingestIntoSessionStore(
                environmentID: environmentID,
                rawFrameJSON: resolvedFrameJSON(frameType: frameType, rawJSON: rawJSON, root: root),
                nowMs: nowMs
            )
            let (waiters, tasks): ([CheckedContinuation<Bool, Never>], [Task<Void, Never>]) = lock.withLock {
                mutateEnvLocked(environmentID) { $0.botsSnapshotReady = true }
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
                mutateEnvLocked(environmentID) { entry in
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
                }
                if let parsedHomeClaim {
                    if let existing = observedMaxHomeClaim {
                        if GoatBotHomeClaim.compare(parsedHomeClaim, existing) > 0 { observedMaxHomeClaim = parsedHomeClaim }
                    } else {
                        observedMaxHomeClaim = parsedHomeClaim
                    }
                }
                return drainWaitersLocked(from: &settingsWaitersByEnv, environmentID: environmentID)
            }
            for task in tasks { task.cancel() }
            for waiter in waiters { waiter.resume(returning: true) }
            return true

        case "proactive_changed":
            return handleProactiveChangedFrame(root, environmentID: environmentID)

        case "fleet", "fleet_summary", "fleet_delta":
            let snapshotObj = (root["snapshot"] as? [String: Any]) ?? root
            let homeObj = snapshotObj["home"] as? [String: Any]
            let hasExplicitHomeKey = root.keys.contains("homeNodeId")
            let homeNodeID = Self.nonEmpty(root["homeNodeId"]) ?? Self.nonEmpty(homeObj?["nodeId"])
            lock.withLock {
                mutateEnvLocked(environmentID) { entry in
                    entry.fleetReceived = true
                    if let homeNodeID {
                        entry.fleetHomeNodeID = homeNodeID
                    } else if hasExplicitHomeKey {
                        entry.fleetHomeNodeID = nil
                    }
                    if let parsedPeers = Self.parseFleetPeers(from: root, existing: entry.fleetPeers) {
                        entry.fleetPeers = parsedPeers
                    }
                }
            }
            return false

        default:
            return handleStreamAndTerminalFrame(frameType, root: root, environmentID: environmentID)
        }
    }
}
