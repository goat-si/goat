import Foundation

/// Host-authoritative metadata retained per `InboxDecisionItem.id` from `HostFrame::Inbox` so
/// Path 5 (`resolveDecision` / `answerDecision`) dispatches exact `ClientFrame::ResolveRequest`
/// payloads (`threadId`, `requestId`, `outcome`, `optionId`, `answers`).
struct InboxResolutionMeta: Sendable {
    let itemID: String
    let environmentID: String
    let threadID: String
    let requestID: String
    let source: String
    let requestKind: String
    let firstQuestionID: String?
    let options: [(id: String, label: String)]
    let remoteMachineNodeID: String?
    let remoteMachineName: String?
    let secretRequestKind: InboxSecretRequestKind?

    var remoteMachineWire: [String: Any]? {
        guard let nodeID = remoteMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines),
              !nodeID.isEmpty else {
            return nil
        }
        let name = remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines)
        return [
            "nodeId": nodeID,
            "name": (name?.isEmpty == false ? name! : nodeID),
        ]
    }
}

struct LiveProjectRecord: Sendable {
    let title: String?
    let workspaceRoot: String?
}

struct LiveThreadCardMetadata: Sendable, Equatable {
    let projectID: String?
    let workspaceRoot: String?
    let currentBranch: String?
    let sideChatOfThreadID: String?
    let latestAnswerExcerpt: String?
    let activeRunStartedAt: Date?
    let engine: LiveThreadEngineConfig?
}

/// Decodes real `goat2-contracts` `HostFrame` subscription frames (`phone_hello`, `projects`,
/// `cards_reset`, `card_changed`, `cards_changed`, `card_removed`, `cards_caught_up`, `inbox`,
/// `thread_reset`, `thread_event`, `thread_event_batch`, `error`) arriving over the live Pen
/// WebSocket and projects them into `LiveGoatCoreClient`.
final class LiveGoatCoreClientFrames: @unchecked Sendable {
    struct PendingInboxParts {
        let snapshotID: String
        var nextIndex: Int
        var items: [[String: Any]]
    }

    struct CardEntry: Equatable {
        let summary: ThreadSummary
        let updatedMs: Int64
        let appliedSeq: UInt64
        let activeRunID: String?
        let metadata: LiveThreadCardMetadata
        let isDirect: Bool
        let transportEnvironmentID: String
        let pinOrderKey: String?

        init(
            summary: ThreadSummary,
            updatedMs: Int64,
            appliedSeq: UInt64 = 0,
            activeRunID: String? = nil,
            metadata: LiveThreadCardMetadata,
            isDirect: Bool = true,
            transportEnvironmentID: String = "",
            pinOrderKey: String? = nil
        ) {
            self.summary = summary
            self.updatedMs = updatedMs
            self.appliedSeq = appliedSeq
            self.activeRunID = activeRunID
            self.metadata = metadata
            self.isDirect = isDirect
            self.transportEnvironmentID = transportEnvironmentID
            self.pinOrderKey = pinOrderKey
        }
    }

    struct TransportLifecycleEntry {
        let record: LiveThreadCardLifecycleRecord
        let isDirect: Bool
        let appliedSeq: UInt64
        let updatedMs: Int64
        let transportEnvironmentID: String
    }

    let lock = NSLock()
    let threadList = LiveThreadListCatalogStore()
    var cardsByEnv: [String: [String: CardEntry]] = [:] {
        didSet { invalidateLiveThreadsCacheLocked() }
    }
    var lifecyclesByTransportAndScoped: [String: [String: TransportLifecycleEntry]] = [:]
    /// Bounded (`<= LiveCardCursorStore.maxBaselineBytes`, 512 KiB) raw `ThreadCard` JSON map per
    /// transport for atomic cold-start cursor baselines (RN `shellMethod.ts:414` parity). Dropped
    /// immediately and latched in `baselineOverflowedEnvs` for large hosts so RAM stays flat.
    var baselineRawCardJSONByEnv: [String: [String: String]] = [:]
    var baselineRawCardBytesByEnv: [String: Int] = [:]
    var baselineOverflowedEnvs: Set<String> = []
    private var cardsRevision: UInt64 = 0
    private var _workspaceDataRevision: UInt64 = 0
    private var cachedAllLiveThreads: (revision: UInt64, threads: [ThreadSummary])?
    private var cachedLiveThreadsByEnv: [String: (revision: UInt64, threads: [ThreadSummary])] = [:]
    private var cachedLiveThreadsIndex: (
        revision: UInt64,
        byMachineAndRaw: [String: [String: ThreadSummary]],
        metadataByEnvAndRaw: [String: [String: LiveThreadCardMetadata]]
    )?
    var projectsByEnv: [String: [String: LiveProjectRecord]] = [:]
    var inboxByEnv: [String: [InboxDecisionItem]] = [:]
    var inboxMetaByID: [String: InboxResolutionMeta] = [:]
    private var threadRequestTargetsByID: [String: (environmentID: String, threadID: String)] = [:]
    private var threadRequestTargetOrder: [String] = []
    private static let maxThreadRequestTargets = 512
    var pendingInboxParts: [String: PendingInboxParts] = [:]
    var hostLabelsByEnv: [String: String] = [:]
    var phoneIDByEnv: [String: String] = [:]
    var phoneAlertsSupportedByEnv: [String: Bool] = [:]
    var pushCoalesceSupportedByEnv: [String: Bool] = [:]
    var cardsCaughtUpEnvs: Set<String> = []
    var bufferedPhoneAlerts: [(environmentID: String, socketID: String, event: HostPhoneAlertEvent)] = []
    var _onPhoneAlert: (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostPhoneAlertEvent) -> Void)?
    var bufferedTemporaryWebSessionAlerts: [(environmentID: String, alert: HostTemporaryWebSessionAlertEvent)] = []
    var _onTemporaryWebSessionAlert: (@Sendable (_ environmentID: String, _ alert: HostTemporaryWebSessionAlertEvent) -> Void)?
    static let maxBufferedPhoneAlerts = 64
    var _perfFallbackJSONParseCount: Int = 0
    var seenPhoneAlertKeys: Set<String> = []
    var seenPhoneAlertOrder: [String] = []
    var seenTempWebAlertKeys: Set<String> = []
    var seenTempWebAlertOrder: [String] = []
    static let maxAlertDedupEntries = 256
    let rpcSession = LiveHostRpcSessionCoordinator()
    let cardCursorStore: LiveCardCursorStore
    let fleetPages = LiveFleetCardPagesStore()
    let catalog = LiveHostCatalogStore()
    let botSettings = LiveGoatCoreClientBotSettingsStore()
    let memory = LiveMemoryStore()
    let providerAccountsStore = LiveProviderAccountsStore()
    let livePreview = LivePreviewRelayBroker()

    init(cardCursorStore: LiveCardCursorStore = .inMemory()) {
        self.cardCursorStore = cardCursorStore
    }

    func hasLiveCards(environmentID: String) -> Bool {
        lock.withLock { !(cardsByEnv[environmentID]?.isEmpty ?? true) }
    }

    /// Atomically restores a cold-start raw `ThreadCard` baseline (`<= 512 KiB`) through the exact
    /// same `upsertCards` + `botSettings` / `runtimeStore` pipeline as live frames so lifecycles,
    /// projects, fold lineage, pins, previews, and remote peer cards are 100% lossless.
    /// Returns `false` (leaving state untouched) if any persisted card fails to parse.
    @discardableResult
    func restoreAtomicCardBaseline(
        rawCardJSONs: [String],
        environmentID: String,
        machineNameLookup: (String) -> String
    ) -> Bool {
        guard !rawCardJSONs.isEmpty else { return false }
        var cardObjects: [[String: Any]] = []
        cardObjects.reserveCapacity(rawCardJSONs.count)
        for raw in rawCardJSONs {
            guard let obj = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
                return false
            }
            cardObjects.append(obj)
        }
        let batchRoot: [String: Any] = [
            "type": "cards_changed",
            "cards": cardObjects,
        ]
        _ = botSettings.handleFrame("cards_changed", root: batchRoot, rawJSON: nil, environmentID: environmentID)
        _ = upsertCards(cardObjects, environmentID: environmentID, machineNameLookup: machineNameLookup)
        return hasLiveCards(environmentID: environmentID)
    }

    var perfFallbackJSONParseCount: Int {
        lock.withLock { _perfFallbackJSONParseCount }
    }

    func resetPerfCounters() {
        lock.withLock { _perfFallbackJSONParseCount = 0 }
    }

    private func invalidateLiveThreadsCacheLocked() {
        cardsRevision &+= 1
        cachedAllLiveThreads = nil
        cachedLiveThreadsByEnv.removeAll(keepingCapacity: true)
        cachedLiveThreadsIndex = nil
    }

    var workspaceDataRevision: UInt64 {
        lock.withLock { _workspaceDataRevision }
    }

    var cardsRevisionSnapshot: UInt64 {
        lock.withLock { cardsRevision }
    }

    func bumpWorkspaceDataRevision() {
        lock.withLock { _workspaceDataRevision &+= 1 }
    }

    var onPhoneHello: (@Sendable (_ environmentID: String, _ socketID: String) -> Void)?
    var onPushCapabilityAdvertised: (@Sendable (_ environmentID: String, _ socketID: String) -> Void)?
    var onFleetPageOneShotCompleted: (@Sendable (_ environmentID: String, _ socketID: String, _ subID: String) -> Void)?
    var onInboundActivity: (@Sendable (_ environmentID: String) -> Void)?
    var onWorkspaceChanged: (@Sendable () -> Void)?
    /// Coalesced burst workspace change callback for high-frequency `card_changed`/`cards_changed`/`card_removed`
    /// frames; falls back to `onWorkspaceChanged` when unset.
    var onWorkspaceChangedBurst: (@Sendable () -> Void)?
    /// Short-window urgent coalesced callback for `bot_changed`, `cards_caught_up`, and `inbox` updates.
    var onWorkspaceChangedUrgent: (@Sendable () -> Void)?
    /// Fired when `fleet`, `fleet_delta`, or `cards_caught_up` changes offline/cached summary freshness.
    var onOfflineSummaryInvalidated: (@Sendable () -> Void)?
    /// Optional predicate gating per-card `.goatLiveThreadDidChange` emission so initial multi-host
    /// card bursts do not post thousands of notifications for unopened threads.
    var shouldNotifyCardThreadChanged: (@Sendable (_ environmentID: String, _ rawThreadID: String) -> Bool)?
    var onThreadChanged: (@Sendable (_ environmentID: String, _ rawThreadID: String) -> Void)?
    var onCardsCaughtUp: (@Sendable (_ environmentID: String) -> Void)?
    var onHostStatusPoolOwnerUpdated: (@Sendable (_ environmentID: String, _ owner: LivePoolOwnerRecord?) -> Void)?
    var onProvidersUpdated: (@Sendable (_ targetEnvironmentID: String) -> Void)?
    var onPushTargetUpdated: (@Sendable (_ environmentID: String, _ target: HostPushTarget) -> Void)?
    var onNotificationDismissed: (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostNotificationDismissEvent) -> Void)?
    var onPhoneAlert: (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostPhoneAlertEvent) -> Void)? {
        get { lock.withLock { _onPhoneAlert } }
        set {
            let drained: [(environmentID: String, socketID: String, event: HostPhoneAlertEvent)] = lock.withLock {
                _onPhoneAlert = newValue
                guard newValue != nil else { return [] }
                let out = bufferedPhoneAlerts
                bufferedPhoneAlerts.removeAll()
                return out
            }
            if let handler = newValue {
                for item in drained {
                    handler(item.environmentID, item.socketID, item.event)
                }
            }
        }
    }
    var onTemporaryWebSessionAlert: (@Sendable (_ environmentID: String, _ alert: HostTemporaryWebSessionAlertEvent) -> Void)? {
        get { lock.withLock { _onTemporaryWebSessionAlert } }
        set {
            let drained: [(environmentID: String, alert: HostTemporaryWebSessionAlertEvent)] = lock.withLock {
                _onTemporaryWebSessionAlert = newValue
                guard newValue != nil else { return [] }
                let out = bufferedTemporaryWebSessionAlerts
                bufferedTemporaryWebSessionAlerts.removeAll()
                return out
            }
            if let handler = newValue {
                for item in drained {
                    handler(item.environmentID, item.alert)
                }
            }
        }
    }

    func caughtUpCardEnvironments() -> Set<String> {
        lock.withLock { cardsCaughtUpEnvs }
    }

    func supportsPhoneAlerts(for environmentID: String) -> Bool {
        lock.withLock { phoneAlertsSupportedByEnv[environmentID] ?? false }
    }

    func supportsPushCoalescing(for environmentID: String) -> Bool {
        lock.withLock { pushCoalesceSupportedByEnv[environmentID] ?? false }
    }

    static func buildPongReplyIfPing(root: [String: Any]) -> String? {
        guard (root["type"] as? String) == "ping" else { return nil }
        let at = (root["at"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? currentRFC3339UTC()
        return LiveGoatCoreClientProjections.encodeJSON(["type": "pong", "at": at])
    }

    static func buildPongReplyIfPing(_ rawJSON: String) -> String? {
        guard rawJSON.contains("\"ping\""),
              let obj = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else {
            return nil
        }
        return buildPongReplyIfPing(root: obj)
    }

    func phoneID(for environmentID: String) -> String? {
        lock.withLock { phoneIDByEnv[environmentID] }
    }

    func inboxResolutionMeta(for itemID: String) -> InboxResolutionMeta? {
        lock.withLock { inboxMetaByID[itemID] }
    }

    func recordThreadRequestTarget(requestID: String, environmentID: String, threadID: String) {
        let req = requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        let tid = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !req.isEmpty, !tid.isEmpty else { return }
        lock.withLock {
            if threadRequestTargetsByID[req] == nil {
                threadRequestTargetOrder.append(req)
                if threadRequestTargetOrder.count > Self.maxThreadRequestTargets {
                    let evicted = threadRequestTargetOrder.removeFirst()
                    threadRequestTargetsByID.removeValue(forKey: evicted)
                }
            }
            threadRequestTargetsByID[req] = (environmentID: environmentID, threadID: tid)
        }
    }

    func threadRequestTarget(for requestID: String) -> (environmentID: String, threadID: String)? {
        lock.withLock { threadRequestTargetsByID[requestID] }
    }

    func liveCardMetadataByRawID(environmentID: String) -> [String: LiveThreadCardMetadata] {
        lock.withLock {
            var out: [String: LiveThreadCardMetadata] = [:]
            for (scopedID, entry) in cardsByEnv[environmentID] ?? [:] {
                out[HostScopedThreadID.rawThreadID(from: scopedID)] = entry.metadata
            }
            return out
        }
    }

    private var parsedBotProfilesByEnv: [String: [String: (rawJSON: String, parsed: ParsedBotProfile?)]] = [:]
    private var parsedBotBundlesByKey: [String: (rawJSON: String, parsed: [ParsedBotProfile])] = [:]

    /// Deterministic card precedence for relayed-vs-direct & multi-hub deduplication:
    /// direct paired host ALWAYS beats relayed copy; among relayed copies prefer higher appliedSeq,
    /// then newer updatedMs, then lexicographically smallest transport environment ID.
    static func shouldPreferCard(_ lhs: CardEntry, over rhs: CardEntry) -> Bool {
        if lhs.isDirect != rhs.isDirect { return lhs.isDirect }
        if lhs.appliedSeq != rhs.appliedSeq { return lhs.appliedSeq > rhs.appliedSeq }
        if lhs.updatedMs != rhs.updatedMs { return lhs.updatedMs > rhs.updatedMs }
        return lhs.transportEnvironmentID < rhs.transportEnvironmentID
    }

    private static func shouldPreferLifecycle(
        _ lhs: TransportLifecycleEntry,
        over rhs: TransportLifecycleEntry
    ) -> Bool {
        if lhs.isDirect != rhs.isDirect { return lhs.isDirect }
        if lhs.appliedSeq != rhs.appliedSeq { return lhs.appliedSeq > rhs.appliedSeq }
        if lhs.updatedMs != rhs.updatedMs { return lhs.updatedMs > rhs.updatedMs }
        return lhs.transportEnvironmentID < rhs.transportEnvironmentID
    }

    private static func sortCardEntries(_ entries: [CardEntry]) -> [ThreadSummary] {
        entries.sorted { lhs, rhs in
            if lhs.summary.isPinned != rhs.summary.isPinned {
                return lhs.summary.isPinned
            }
            if lhs.summary.isPinned {
                switch (lhs.pinOrderKey, rhs.pinOrderKey) {
                case let (lKey?, rKey?) where lKey != rKey:
                    return lKey < rKey
                case (_?, nil):
                    return true
                case (nil, _?):
                    return false
                default:
                    break
                }
            }
            return lhs.updatedMs > rhs.updatedMs
        }.map(\.summary)
    }

    func allPinOrderKeysByScopedID() -> [String: String] {
        lock.withLock {
            var bestByScoped: [String: CardEntry] = [:]
            for envCards in cardsByEnv.values {
                for (scopedID, entry) in envCards where entry.pinOrderKey != nil {
                    if let current = bestByScoped[scopedID] {
                        if Self.shouldPreferCard(entry, over: current) { bestByScoped[scopedID] = entry }
                    } else {
                        bestByScoped[scopedID] = entry
                    }
                }
            }
            return bestByScoped.compactMapValues(\.pinOrderKey)
        }
    }

    func pinOrderKey(forScopedID scopedID: String) -> String? {
        lock.withLock {
            var best: CardEntry?
            for envCards in cardsByEnv.values {
                guard let entry = envCards[scopedID] else { continue }
                if let current = best {
                    if Self.shouldPreferCard(entry, over: current) { best = entry }
                } else {
                    best = entry
                }
            }
            return best?.pinOrderKey
        }
    }

    /// Returns pinned threads with their `pinOrderKey`s in display order for an owning machine.
    func pinnedEntriesInOrder(forMachineID machineID: String) -> [(scopedID: String, pinOrderKey: String?)] {
        lock.withLock {
            var deduped: [String: CardEntry] = [:]
            for envCards in cardsByEnv.values {
                for (scopedID, entry) in envCards where entry.summary.isPinned && !entry.summary.isArchived {
                    let owner = entry.summary.machineID.isEmpty ? entry.transportEnvironmentID : entry.summary.machineID
                    guard owner == machineID else { continue }
                    if let existing = deduped[scopedID] {
                        if Self.shouldPreferCard(entry, over: existing) { deduped[scopedID] = entry }
                    } else {
                        deduped[scopedID] = entry
                    }
                }
            }
            let sorted = deduped.sorted { lhs, rhs in
                switch (lhs.value.pinOrderKey, rhs.value.pinOrderKey) {
                case let (lKey?, rKey?) where lKey != rKey:
                    return lKey < rKey
                case (_?, nil):
                    return true
                case (nil, _?):
                    return false
                default:
                    break
                }
                if lhs.value.updatedMs != rhs.value.updatedMs {
                    return lhs.value.updatedMs > rhs.value.updatedMs
                }
                return lhs.key < rhs.key
            }
            return sorted.map { ($0.key, $0.value.pinOrderKey) }
        }
    }

    /// Seeds a provisional relayed lifecycle record (e.g., right after `startFleetThread` or federated FTS search)
    /// without overwriting an existing direct lifecycle record for the same scoped thread ID.
    func seedProvisionalLifecycle(_ record: LiveThreadCardLifecycleRecord, forScopedID scopedID: String) {
        let entry = TransportLifecycleEntry(
            record: record,
            isDirect: record.remoteMachineNodeID == nil,
            appliedSeq: record.appliedSeq,
            updatedMs: record.updatedAtMs,
            transportEnvironmentID: record.transportEnvironmentID
        )
        let winner = lock.withLock { () -> LiveThreadCardLifecycleRecord? in
            if lifecyclesByTransportAndScoped[record.transportEnvironmentID]?[scopedID] == nil {
                lifecyclesByTransportAndScoped[record.transportEnvironmentID, default: [:]][scopedID] = entry
            }
            return winningLifecycleLocked(forScopedID: scopedID)?.record
        }
        if let winner {
            threadList.recordLifecycle(winner, forScopedID: scopedID)
        }
    }

    func winningLifecycleLocked(forScopedID scopedID: String) -> TransportLifecycleEntry? {
        // Fast O(1) path: direct paired transport always beats every relayed copy (`shouldPreferLifecycle`).
        if let parsed = HostScopedThreadID.parse(scopedID),
           let direct = lifecyclesByTransportAndScoped[parsed.environmentID]?[scopedID],
           direct.isDirect {
            return direct
        }
        var best: TransportLifecycleEntry?
        for byScoped in lifecyclesByTransportAndScoped.values {
            guard let candidate = byScoped[scopedID] else { continue }
            if let current = best {
                if Self.shouldPreferLifecycle(candidate, over: current) {
                    best = candidate
                }
            } else {
                best = candidate
            }
        }
        return best
    }

    func liveThreads(environmentID: String? = nil) -> [ThreadSummary] {
        lock.withLock {
            if let environmentID {
                if let cached = cachedLiveThreadsByEnv[environmentID], cached.revision == cardsRevision {
                    return cached.threads
                }
                var deduped: [String: CardEntry] = [:]
                for entry in (cardsByEnv[environmentID] ?? [:]).values {
                    let canonicalKey = entry.summary.id
                    if let existing = deduped[canonicalKey] {
                        if Self.shouldPreferCard(entry, over: existing) { deduped[canonicalKey] = entry }
                    } else {
                        deduped[canonicalKey] = entry
                    }
                }
                let sorted = Self.sortCardEntries(Array(deduped.values))
                cachedLiveThreadsByEnv[environmentID] = (revision: cardsRevision, threads: sorted)
                return sorted
            }
            if let cached = cachedAllLiveThreads, cached.revision == cardsRevision {
                return cached.threads
            }
            var deduped: [String: CardEntry] = [:]
            for envCards in cardsByEnv.values {
                for entry in envCards.values {
                    let canonicalKey = entry.summary.id
                    if let existing = deduped[canonicalKey] {
                        if Self.shouldPreferCard(entry, over: existing) {
                            deduped[canonicalKey] = entry
                        }
                    } else {
                        deduped[canonicalKey] = entry
                    }
                }
            }
            let sorted = Self.sortCardEntries(Array(deduped.values))
            cachedAllLiveThreads = (revision: cardsRevision, threads: sorted)
            return sorted
        }
    }

    /// Single-pass O(N) cached index of live threads and card metadata grouped by environment + raw thread ID,
    /// applying direct-beats-relayed deduplication and eliminating per-machine O(M×N) rescans inside `projectWorkspaceBots`.
    func liveThreadsIndexForBots() -> (
        byMachineAndRaw: [String: [String: ThreadSummary]],
        metadataByEnvAndRaw: [String: [String: LiveThreadCardMetadata]]
    ) {
        lock.withLock {
            if let cached = cachedLiveThreadsIndex, cached.revision == cardsRevision {
                return (cached.byMachineAndRaw, cached.metadataByEnvAndRaw)
            }
            var byMachine: [String: [String: ThreadSummary]] = [:]
            var bestEntryByMachine: [String: [String: CardEntry]] = [:]
            var metaByEnv: [String: [String: LiveThreadCardMetadata]] = [:]
            for (envID, envCards) in cardsByEnv {
                var envMeta: [String: LiveThreadCardMetadata] = [:]
                envMeta.reserveCapacity(envCards.count)
                for (scopedID, entry) in envCards {
                    let raw = HostScopedThreadID.rawThreadID(from: scopedID)
                    envMeta[raw] = entry.metadata
                    let machineKey = entry.summary.machineID.isEmpty ? envID : entry.summary.machineID
                    if let prev = bestEntryByMachine[machineKey]?[raw] {
                        if Self.shouldPreferCard(entry, over: prev) {
                            byMachine[machineKey, default: [:]][raw] = entry.summary
                            bestEntryByMachine[machineKey, default: [:]][raw] = entry
                        }
                    } else {
                        byMachine[machineKey, default: [:]][raw] = entry.summary
                        bestEntryByMachine[machineKey, default: [:]][raw] = entry
                    }
                    if machineKey != envID {
                        if let prev = bestEntryByMachine[envID]?[raw] {
                            if Self.shouldPreferCard(entry, over: prev) {
                                byMachine[envID, default: [:]][raw] = entry.summary
                                bestEntryByMachine[envID, default: [:]][raw] = entry
                            }
                        } else {
                            byMachine[envID, default: [:]][raw] = entry.summary
                            bestEntryByMachine[envID, default: [:]][raw] = entry
                        }
                    }
                }
                metaByEnv[envID] = envMeta
            }
            cachedLiveThreadsIndex = (revision: cardsRevision, byMachineAndRaw: byMachine, metadataByEnvAndRaw: metaByEnv)
            return (byMachine, metaByEnv)
        }
    }

    /// Incrementally caches `ParsedBotProfile` per `(envID, botID, rawJSON)` so unchanged bot profiles are
    /// never re-parsed via `JSONSerialization` on subsequent workspace snapshots (0 parses on card updates).
    func parsedBotProfiles(environmentID: String, botsByID: [String: String]) -> [ParsedBotProfile] {
        guard !botsByID.isEmpty else { return [] }
        let existing = lock.withLock { parsedBotProfilesByEnv[environmentID] ?? [:] }
        var nextCache: [String: (rawJSON: String, parsed: ParsedBotProfile?)] = [:]
        nextCache.reserveCapacity(botsByID.count)
        var profiles: [ParsedBotProfile] = []
        profiles.reserveCapacity(botsByID.count)
        for (botID, rawJSON) in botsByID {
            if let hit = existing[botID], hit.rawJSON == rawJSON {
                nextCache[botID] = hit
                if let parsed = hit.parsed { profiles.append(parsed) }
            } else {
                let parsed = LiveGoatCoreClientProjections.parseBotProfile(json: rawJSON)
                nextCache[botID] = (rawJSON: rawJSON, parsed: parsed)
                if let parsed { profiles.append(parsed) }
            }
        }
        lock.withLock {
            parsedBotProfilesByEnv[environmentID] = nextCache
        }
        return LiveGoatCoreClientProjections.sortParsedBotProfiles(profiles)
    }

    /// Incrementally caches parsed `list_bots` JSON bundles keyed by `(bundleKey, rawJSON)`.
    func parsedBotBundle(bundleKey: String, rawJSON: String) -> [ParsedBotProfile] {
        if let hit = lock.withLock({ parsedBotBundlesByKey[bundleKey] }), hit.rawJSON == rawJSON {
            return hit.parsed
        }
        let parsed = LiveGoatCoreClientProjections.parseBotProfiles(json: rawJSON)
        lock.withLock {
            parsedBotBundlesByKey[bundleKey] = (rawJSON: rawJSON, parsed: parsed)
        }
        return parsed
    }

    /// Targeted O(K) lookup of live thread summaries and metadata ONLY for the requested
    /// `(environmentID -> rawThreadIDs)` set (typically 5–30 bot session / open-tab / ask threads),
    /// avoiding O(2 × 9,630) dictionary allocations on every card update in `projectWorkspaceBots`.
    func liveThreadsAndMetadataForBots(
        rawIDsByEnv: [String: Set<String>]
    ) -> (
        byMachineAndRaw: [String: [String: ThreadSummary]],
        metadataByEnvAndRaw: [String: [String: LiveThreadCardMetadata]]
    ) {
        guard rawIDsByEnv.values.contains(where: { !$0.isEmpty }) else { return ([:], [:]) }
        return lock.withLock {
            var byMachine: [String: [String: ThreadSummary]] = [:]
            var bestEntryByMachine: [String: [String: CardEntry]] = [:]
            var metaByEnv: [String: [String: LiveThreadCardMetadata]] = [:]

            for (targetEnv, rawIDs) in rawIDsByEnv {
                for raw in rawIDs {
                    let scopedTarget = HostScopedThreadID.format(environmentID: targetEnv, threadID: raw)
                    // Fast path: direct entry under targetEnv transport.
                    if let entry = cardsByEnv[targetEnv]?[scopedTarget] {
                        metaByEnv[targetEnv, default: [:]][raw] = entry.metadata
                        byMachine[targetEnv, default: [:]][raw] = entry.summary
                        bestEntryByMachine[targetEnv, default: [:]][raw] = entry
                        continue
                    }
                    // Fallback: check relayed copies across transports (O(transports), typically 1–2).
                    for (transportEnv, envCards) in cardsByEnv {
                        let candidate = envCards[scopedTarget]
                            ?? envCards[HostScopedThreadID.format(environmentID: transportEnv, threadID: raw)]
                        guard let entry = candidate else { continue }
                        let owner = entry.summary.machineID.isEmpty ? transportEnv : entry.summary.machineID
                        guard owner == targetEnv || transportEnv == targetEnv else { continue }
                        if let prev = bestEntryByMachine[targetEnv]?[raw] {
                            if Self.shouldPreferCard(entry, over: prev) {
                                byMachine[targetEnv, default: [:]][raw] = entry.summary
                                bestEntryByMachine[targetEnv, default: [:]][raw] = entry
                                metaByEnv[targetEnv, default: [:]][raw] = entry.metadata
                            }
                        } else {
                            byMachine[targetEnv, default: [:]][raw] = entry.summary
                            bestEntryByMachine[targetEnv, default: [:]][raw] = entry
                            metaByEnv[targetEnv, default: [:]][raw] = entry.metadata
                        }
                    }
                }
            }
            return (byMachine, metaByEnv)
        }
    }

    /// Releases derived projection & bot-parse caches under memory pressure without dropping
    /// authoritative live cards (`cardsByEnv`), returning `(evictedEntries, estimatedBytes)`.
    func trimDerivedCaches() -> (evictedEntries: UInt64, estimatedBytes: UInt64) {
        lock.withLock {
            var entries: UInt64 = 0
            var bytes: UInt64 = 0
            if let all = cachedAllLiveThreads {
                let count = UInt64(all.threads.count)
                entries &+= count
                bytes &+= count &* 1_024
                cachedAllLiveThreads = nil
            }
            for cached in cachedLiveThreadsByEnv.values {
                let count = UInt64(cached.threads.count)
                entries &+= count
                bytes &+= count &* 1_024
            }
            cachedLiveThreadsByEnv.removeAll()
            if let index = cachedLiveThreadsIndex {
                let threadRefs = index.byMachineAndRaw.values.reduce(UInt64(0)) { $0 &+ UInt64($1.count) }
                let metaRefs = index.metadataByEnvAndRaw.values.reduce(UInt64(0)) { $0 &+ UInt64($1.count) }
                entries &+= threadRefs &+ metaRefs
                bytes &+= (threadRefs &* 1_024) &+ (metaRefs &* 384)
                cachedLiveThreadsIndex = nil
            }
            for envMap in parsedBotProfilesByEnv.values {
                entries &+= UInt64(envMap.count)
                for item in envMap.values {
                    bytes &+= UInt64(item.rawJSON.utf8.count) &+ 512
                }
            }
            parsedBotProfilesByEnv.removeAll()
            for bundle in parsedBotBundlesByKey.values {
                entries &+= UInt64(max(1, bundle.parsed.count))
                bytes &+= UInt64(bundle.rawJSON.utf8.count) &+ UInt64(bundle.parsed.count) &* 512
            }
            parsedBotBundlesByKey.removeAll()
            return (entries, bytes)
        }
    }

    func clearParsedBotCaches(forEnvironment environmentID: String? = nil) {
        lock.withLock {
            if let environmentID {
                parsedBotProfilesByEnv.removeValue(forKey: environmentID)
                parsedBotBundlesByKey.removeValue(forKey: "env:\(environmentID)")
                parsedBotBundlesByKey.removeValue(forKey: "hub:\(environmentID)")
            } else {
                parsedBotProfilesByEnv.removeAll()
                parsedBotBundlesByKey.removeAll()
            }
        }
    }

    func liveInboxItems(environmentID: String? = nil) -> [InboxDecisionItem] {
        lock.withLock {
            if let environmentID {
                return inboxByEnv[environmentID] ?? []
            }
            // Deduplicate by item ID with direct-paired-host beats hub-relayed precedence
            // (matching `liveThreads()` when both a direct host and a hub relay emit the same open item).
            var chosenByID: [String: (item: InboxDecisionItem, isDirect: Bool, transportEnv: String)] = [:]
            var order: [String] = []
            for transportEnv in inboxByEnv.keys.sorted() {
                for item in inboxByEnv[transportEnv] ?? [] {
                    let isDirect = (item.machineID == transportEnv)
                    if let existing = chosenByID[item.id] {
                        if isDirect && !existing.isDirect {
                            chosenByID[item.id] = (item, isDirect, transportEnv)
                        }
                    } else {
                        order.append(item.id)
                        chosenByID[item.id] = (item, isDirect, transportEnv)
                    }
                }
            }
            return order.compactMap { chosenByID[$0]?.item }
        }
    }

    func hostLabel(for environmentID: String) -> String? {
        lock.withLock { hostLabelsByEnv[environmentID] }
    }

    func clearEnvironment(_ environmentID: String) {
        let survivingLifecycles: [(scopedID: String, record: LiveThreadCardLifecycleRecord)] = lock.withLock {
            let removedKeys = Array((lifecyclesByTransportAndScoped.removeValue(forKey: environmentID) ?? [:]).keys)
            cardsByEnv.removeValue(forKey: environmentID)
            baselineRawCardJSONByEnv.removeValue(forKey: environmentID)
            baselineRawCardBytesByEnv.removeValue(forKey: environmentID)
            baselineOverflowedEnvs.remove(environmentID)
            projectsByEnv.removeValue(forKey: environmentID)
            inboxByEnv.removeValue(forKey: environmentID)
            pendingInboxParts.removeValue(forKey: environmentID)
            phoneIDByEnv.removeValue(forKey: environmentID)
            phoneAlertsSupportedByEnv.removeValue(forKey: environmentID)
            pushCoalesceSupportedByEnv.removeValue(forKey: environmentID)
            cardsCaughtUpEnvs.remove(environmentID)
            parsedBotProfilesByEnv.removeValue(forKey: environmentID)
            parsedBotBundlesByKey.removeValue(forKey: "env:\(environmentID)")
            parsedBotBundlesByKey.removeValue(forKey: "hub:\(environmentID)")
            inboxMetaByID = inboxMetaByID.filter { $0.value.environmentID != environmentID }
            threadRequestTargetsByID = threadRequestTargetsByID.filter { $0.value.environmentID != environmentID }
            threadRequestTargetOrder.removeAll { threadRequestTargetsByID[$0] == nil }
            _workspaceDataRevision &+= 1
            let alertPrefix = "\(environmentID)\u{0000}"
            seenPhoneAlertKeys = seenPhoneAlertKeys.filter { !$0.hasPrefix(alertPrefix) }
            seenPhoneAlertOrder.removeAll { $0.hasPrefix(alertPrefix) }
            seenTempWebAlertKeys = seenTempWebAlertKeys.filter { !$0.hasPrefix(alertPrefix) }
            seenTempWebAlertOrder.removeAll { $0.hasPrefix(alertPrefix) }
            bufferedTemporaryWebSessionAlerts.removeAll { $0.environmentID == environmentID }
            return removedKeys.compactMap { scoped in
                winningLifecycleLocked(forScopedID: scoped).map { (scoped, $0.record) }
            }
        }
        threadList.clearEnvironment(environmentID)
        for item in survivingLifecycles {
            threadList.recordLifecycle(item.record, forScopedID: item.scopedID)
        }
        rpcSession.clearEnvironment(environmentID)
        cardCursorStore.clear(environmentID: environmentID)
        fleetPages.clearEnvironment(environmentID)
        catalog.clearEnvironment(environmentID)
        botSettings.clearEnvironment(environmentID)
        memory.clear(environmentID)
        providerAccountsStore.clear(environmentID)
        livePreview.clearEnvironment(environmentID)
    }
}
