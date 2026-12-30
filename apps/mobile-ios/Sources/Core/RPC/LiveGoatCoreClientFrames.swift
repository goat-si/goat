import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Host-authoritative metadata retained per `InboxDecisionItem.id` from `HostFrame::Inbox` so
/// Path 5 (`resolveDecision` / `answerDecision`) dispatches exact `ClientFrame::ResolveRequest`
/// payloads (`threadId`, `requestId`, `outcome`, `optionId`, `answers`).
struct InboxResolutionMeta: Sendable {
    let itemID: String, environmentID: String, threadID: String, requestID: String
    let source: String, requestKind: String, firstQuestionID: String?
    let options: [(id: String, label: String)]
    let remoteMachineNodeID: String?, remoteMachineName: String?
    let secretRequestKind: InboxSecretRequestKind?

    var remoteMachineWire: [String: Any]? {
        guard let nodeID = remoteMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines), !nodeID.isEmpty else { return nil }
        let name = remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines)
        return ["nodeId": nodeID, "name": (name?.isEmpty == false ? name! : nodeID)]
    }
}

struct LiveProjectRecord: Sendable {
    let title: String?
    let workspaceRoot: String?
}

struct LiveThreadCardMetadata: Sendable, Equatable {
    let projectID: String?, workspaceRoot: String?, currentBranch: String?, sideChatOfThreadID: String?
    let latestAnswerExcerpt: String?, activeRunStartedAt: Date?, engine: LiveThreadEngineConfig?
    /// What the card says to a bot's face, and the threads this one works for.
    var face: BotFaceFacts.Conversation?, workerOf: [String] = []
}

/// Decodes real `goat2-contracts` `HostFrame` subscription frames arriving over the live Pen
/// WebSocket (routed exhaustively via R-19C `HostFrameRouter`) and projects them into `LiveGoatCoreClient`.
final class LiveGoatCoreClientFrames: @unchecked Sendable {
    struct PendingInboxParts {
        let snapshotID: String
        var nextIndex: Int
        var items: [[String: Any]]
    }

    struct CardEntry: Equatable {
        let summary: ThreadSummary, updatedMs: Int64, appliedSeq: UInt64, activeRunID: String?
        let metadata: LiveThreadCardMetadata, isDirect: Bool, transportEnvironmentID: String, pinOrderKey: String?

        init(
            summary: ThreadSummary, updatedMs: Int64, appliedSeq: UInt64 = 0, activeRunID: String? = nil,
            metadata: LiveThreadCardMetadata, isDirect: Bool = true, transportEnvironmentID: String = "", pinOrderKey: String? = nil
        ) {
            self.summary = summary; self.updatedMs = updatedMs; self.appliedSeq = appliedSeq; self.activeRunID = activeRunID
            self.metadata = metadata; self.isDirect = isDirect; self.transportEnvironmentID = transportEnvironmentID; self.pinOrderKey = pinOrderKey
        }

        /// The same card with another summary. Everything else the host said about it stays.
        func replacing(summary: ThreadSummary) -> CardEntry {
            CardEntry(
                summary: summary, updatedMs: updatedMs, appliedSeq: appliedSeq, activeRunID: activeRunID, metadata: metadata,
                isDirect: isDirect, transportEnvironmentID: transportEnvironmentID, pinOrderKey: pinOrderKey
            )
        }
    }

    struct TransportLifecycleEntry {
        let record: LiveThreadCardLifecycleRecord, isDirect: Bool, appliedSeq: UInt64, updatedMs: Int64, transportEnvironmentID: String
    }

    let lock = NSLock()
    let threadList = LiveThreadListCatalogStore()
    /// Replaced only by tests, before the first frame.
    var threadWork = LiveThreadWorkStore.shared
    var cardsByEnv: [String: [String: CardEntry]] = [:] { didSet { invalidateLiveThreadsCacheLocked() } }
    var lifecyclesByTransportAndScoped: [String: [String: TransportLifecycleEntry]] = [:]
    var baselineRawCardJSONByEnv: [String: [String: String]] = [:]
    var baselineRawCardBytesByEnv: [String: Int] = [:]
    var baselineOverflowedEnvs: Set<String> = []
    private var cardsRevision: UInt64 = 0, _workspaceDataRevision: UInt64 = 0
    private var cachedAllLiveThreads: (revision: UInt64, threads: [ThreadSummary])?
    private var cachedLiveThreadsByEnv: [String: (revision: UInt64, threads: [ThreadSummary])] = [:]
    private var cachedWorkers: (revision: UInt64, byEnvAndRaw: [String: [String: [BotFaceFacts.Conversation]]])?
    private var cachedLiveThreadsIndex: (
        revision: UInt64,
        byMachineAndRaw: [String: [String: ThreadSummary]],
        metadataByEnvAndRaw: [String: [String: LiveThreadCardMetadata]]
    )?
    var projectsByEnv: [String: [String: LiveProjectRecord]] = [:]
    var inboxByEnv: [String: [InboxDecisionItem]] = [:]
    /// By computer, then item id. A row of the fleet names both.
    var inboxMetasByEnv: [String: [String: InboxResolutionMeta]] = [:]
    /// The node ids that hubs list other computers by.
    var inboxHubNodeIDs: Set<String> = []
    let inboxFleet = InboxFleetHandle()
    /// The paired computers, from the client.
    var inboxComputers: (@Sendable () -> [InboxPairedComputer])?
    private var threadRequestTargetsByID: [String: (environmentID: String, threadID: String)] = [:]
    private var threadRequestTargetOrder: [String] = []
    private static let maxThreadRequestTargets = 512
    var pendingInboxParts: [String: PendingInboxParts] = [:]
    var hostLabelsByEnv: [String: String] = [:]
    var phoneIDByEnv: [String: String] = [:]
    var phoneAlertsSupportedByEnv: [String: Bool] = [:]
    var pushSealSupportedEnvs: Set<String> = []
    var pushCoalesceSupportedByEnv: [String: Bool] = [:]
    var cardsCaughtUpEnvs: Set<String> = []
    var bufferedPhoneAlerts: [(environmentID: String, socketID: String, event: HostPhoneAlertEvent)] = []
    var _onPhoneAlert: (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostPhoneAlertEvent) -> Void)?
    var bufferedTemporaryWebSessionAlerts: [(environmentID: String, alert: HostTemporaryWebSessionAlertEvent)] = []
    var _onTemporaryWebSessionAlert: (@Sendable (_ environmentID: String, _ alert: HostTemporaryWebSessionAlertEvent) -> Void)?
    static let maxBufferedPhoneAlerts = 64
    var _perfFallbackJSONParseCount: Int = 0
    var seenPhoneAlertKeys: Set<String> = [], seenPhoneAlertOrder: [String] = []
    var seenTempWebAlertKeys: Set<String> = [], seenTempWebAlertOrder: [String] = []
    static let maxAlertDedupEntries = 256
    // Retained bounded U-P1-5 live HostFrame state (cleared on `clearEnvironment`).
    var threadUsageByEnvAndThread = BoundedFIFOCache<String, BoundedFIFOCache<String, HostThreadUsageEvent>>(capacity: maxTrackedLiveEnvs)
    var threadGroupsByEnv = BoundedFIFOCache<String, HostThreadGroupsEvent>(capacity: maxTrackedLiveEnvs)
    var attentionByEnv = BoundedFIFOCache<String, HostAttentionEvent>(capacity: maxTrackedLiveEnvs)
    var agentCursorByEnvAndThread = BoundedFIFOCache<String, BoundedFIFOCache<String, HostAgentCursorEvent>>(capacity: maxTrackedLiveEnvs)
    var appearanceByEnv = BoundedFIFOCache<String, HostAppearanceUpdatedEvent>(capacity: maxTrackedLiveEnvs)
    var storageCleanupByEnv = BoundedFIFOCache<String, HostStorageCleanupEvent>(capacity: maxTrackedLiveEnvs)
    // Lock-guarded R-19C / U-P1-5 callback backing stores.
    var _onHostFrameRouted: (@Sendable (_ event: NormalizedHostFrameEvent) -> Void)?
    var _onThreadUsageUpdated: (@Sendable (_ event: HostThreadUsageEvent) -> Void)?
    var _onPromptSuggestionUpdated: (@Sendable (_ environmentID: String, _ threadID: String, _ suggestion: ThreadPromptSuggestion?) -> Void)?
    var _onThreadGroupsUpdated: (@Sendable (_ event: HostThreadGroupsEvent) -> Void)?
    var _onAttentionUpdated: (@Sendable (_ event: HostAttentionEvent) -> Void)?
    var _onHistoryBackfillReceived: (@Sendable (_ event: HostHistoryBackfillEvent) -> Void)?
    var _onAgentCursorUpdated: (@Sendable (_ event: HostAgentCursorEvent) -> Void)?
    var _onAppearanceUpdated: (@Sendable (_ event: HostAppearanceUpdatedEvent) -> Void)?
    var _onKeybindingsUpdated: (@Sendable (_ event: HostKeybindingsUpdatedEvent) -> Void)?
    var _onSignInChanged: (@Sendable (_ event: HostSignInChangedEvent) -> Void)?
    var _onLiveViewRemoteChanged: (@Sendable (_ event: HostLiveViewRemoteChangedEvent) -> Void)?
    var _onStorageCleanupUpdated: (@Sendable (_ event: HostStorageCleanupEvent) -> Void)?
    private var parsedBotProfilesByEnv: [String: [String: (rawJSON: String, parsed: ParsedBotProfile?)]] = [:]
    private var parsedBotBundlesByKey: [String: (rawJSON: String, parsed: [ParsedBotProfile])] = [:]

    let rpcSession = LiveHostRpcSessionCoordinator()
    let cardCursorStore: LiveCardCursorStore
    let fleetPages = LiveFleetCardPagesStore(), groupsAndJobs = LiveGroupsAndJobsStore()
    let mainListFills = LiveMainListFills()
    let catalog = LiveHostCatalogStore()
    let botSettings = LiveGoatCoreClientBotSettingsStore()
    let memory = LiveMemoryStore()
    let providerAccountsStore = LiveProviderAccountsStore()
    let livePreview = LivePreviewRelayBroker()

    /// Reads that wait for their computers. Their threads show as read.
    let waitingReads: LiveThreadReadQueue
    var onWaitingReadsDue: (@Sendable () -> Void)?

    init(cardCursorStore: LiveCardCursorStore = .inMemory(), waitingReads: LiveThreadReadQueue = LiveThreadReadQueue(fileURL: nil)) {
        self.cardCursorStore = cardCursorStore
        self.waitingReads = waitingReads
        threadList.waitingReads = waitingReads
    }

    func hasLiveCards(environmentID: String) -> Bool { lock.withLock { !(cardsByEnv[environmentID]?.isEmpty ?? true) } }

    @discardableResult
    func restoreAtomicCardBaseline(rawCardJSONs: [String], environmentID: String, machineNameLookup: (String) -> String) -> Bool {
        guard !rawCardJSONs.isEmpty else { return false }
        var cardObjects: [[String: Any]] = []
        cardObjects.reserveCapacity(rawCardJSONs.count)
        for raw in rawCardJSONs {
            guard let obj = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return false }
            cardObjects.append(obj)
        }
        _ = botSettings.handleFrame("cards_changed", root: ["type": "cards_changed", "cards": cardObjects], rawJSON: nil, environmentID: environmentID)
        _ = upsertCards(cardObjects, environmentID: environmentID, machineNameLookup: machineNameLookup)
        return hasLiveCards(environmentID: environmentID)
    }

    var perfFallbackJSONParseCount: Int { lock.withLock { _perfFallbackJSONParseCount } }
    func resetPerfCounters() { lock.withLock { _perfFallbackJSONParseCount = 0 } }

    func invalidateLiveThreadsCacheLocked() {
        cardsRevision &+= 1
        cachedAllLiveThreads = nil
        cachedLiveThreadsByEnv.removeAll(keepingCapacity: true)
        cachedLiveThreadsIndex = nil
        cachedWorkers = nil
    }

    var workspaceDataRevision: UInt64 { lock.withLock { _workspaceDataRevision } }
    var cardsRevisionSnapshot: UInt64 { lock.withLock { cardsRevision } }
    func bumpWorkspaceDataRevision() { lock.withLock { _workspaceDataRevision &+= 1 } }

    var onPhoneHello: (@Sendable (_ environmentID: String, _ socketID: String) -> Void)?
    var onPushCapabilityAdvertised: (@Sendable (_ environmentID: String, _ socketID: String) -> Void)?
    var onFleetPageOneShotCompleted: (@Sendable (_ environmentID: String, _ socketID: String, _ subID: String) -> Void)?
    var onInboundActivity: (@Sendable (_ environmentID: String) -> Void)?
    var onWorkspaceChanged: (@Sendable () -> Void)?
    var onWorkspaceChangedBurst: (@Sendable () -> Void)?
    var onWorkspaceChangedUrgent: (@Sendable () -> Void)?
    var onOfflineSummaryInvalidated: (@Sendable () -> Void)?
    var shouldNotifyCardThreadChanged: (@Sendable (_ environmentID: String, _ rawThreadID: String) -> Bool)?
    var onThreadChanged: (@Sendable (_ environmentID: String, _ rawThreadID: String) -> Void)?
    var onCardsCaughtUp: (@Sendable (_ environmentID: String) -> Void)?
    /// A thread is gone, also one that only the saved list has.
    var onCardsRemoved: (@Sendable (_ scopedIDs: Set<String>) -> Void)?
    /// The main list may have more to read: a first answer is complete (`isAnswer`), or the counts of the groups changed.
    var onMainListDue: (@Sendable (_ environmentID: String, _ isAnswer: Bool) -> Void)?
    var onHostStatusPoolOwnerUpdated: (@Sendable (_ environmentID: String, _ owner: LivePoolOwnerRecord?) -> Void)?
    var onProvidersUpdated: (@Sendable (_ targetEnvironmentID: String) -> Void)?
    var onPushTargetUpdated: (@Sendable (_ environmentID: String, _ target: HostPushTarget) -> Void)?
    var onPushSealKey: (@Sendable (_ environmentID: String, _ socketID: String, _ answer: HostPushSealKeyAnswer) -> Void)?
    var onNotificationDismissed: (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostNotificationDismissEvent) -> Void)?
    // Lock-guarded R-19C exhaustive 87-HostFrame + U-P1-5 typed live HostFrame callbacks.
    var onHostFrameRouted: (@Sendable (_ event: NormalizedHostFrameEvent) -> Void)? {
        get { lock.withLock { _onHostFrameRouted } }
        set { lock.withLock { _onHostFrameRouted = newValue } }
    }
    var onThreadUsageUpdated: (@Sendable (_ event: HostThreadUsageEvent) -> Void)? {
        get { lock.withLock { _onThreadUsageUpdated } }
        set { lock.withLock { _onThreadUsageUpdated = newValue } }
    }
    var onPromptSuggestionUpdated: (@Sendable (_ environmentID: String, _ threadID: String, _ suggestion: ThreadPromptSuggestion?) -> Void)? {
        get { lock.withLock { _onPromptSuggestionUpdated } }
        set { lock.withLock { _onPromptSuggestionUpdated = newValue } }
    }
    var onThreadGroupsUpdated: (@Sendable (_ event: HostThreadGroupsEvent) -> Void)? {
        get { lock.withLock { _onThreadGroupsUpdated } }
        set { lock.withLock { _onThreadGroupsUpdated = newValue } }
    }
    var onAttentionUpdated: (@Sendable (_ event: HostAttentionEvent) -> Void)? {
        get { lock.withLock { _onAttentionUpdated } }
        set { lock.withLock { _onAttentionUpdated = newValue } }
    }
    var onHistoryBackfillReceived: (@Sendable (_ event: HostHistoryBackfillEvent) -> Void)? {
        get { lock.withLock { _onHistoryBackfillReceived } }
        set { lock.withLock { _onHistoryBackfillReceived = newValue } }
    }
    var onAgentCursorUpdated: (@Sendable (_ event: HostAgentCursorEvent) -> Void)? {
        get { lock.withLock { _onAgentCursorUpdated } }
        set { lock.withLock { _onAgentCursorUpdated = newValue } }
    }
    var onAppearanceUpdated: (@Sendable (_ event: HostAppearanceUpdatedEvent) -> Void)? {
        get { lock.withLock { _onAppearanceUpdated } }
        set { lock.withLock { _onAppearanceUpdated = newValue } }
    }
    var onKeybindingsUpdated: (@Sendable (_ event: HostKeybindingsUpdatedEvent) -> Void)? {
        get { lock.withLock { _onKeybindingsUpdated } }
        set { lock.withLock { _onKeybindingsUpdated = newValue } }
    }
    var onSignInChanged: (@Sendable (_ event: HostSignInChangedEvent) -> Void)? {
        get { lock.withLock { _onSignInChanged } }
        set { lock.withLock { _onSignInChanged = newValue } }
    }
    var onLiveViewRemoteChanged: (@Sendable (_ event: HostLiveViewRemoteChangedEvent) -> Void)? {
        get { lock.withLock { _onLiveViewRemoteChanged } }
        set { lock.withLock { _onLiveViewRemoteChanged = newValue } }
    }
    var onStorageCleanupUpdated: (@Sendable (_ event: HostStorageCleanupEvent) -> Void)? {
        get { lock.withLock { _onStorageCleanupUpdated } }
        set { lock.withLock { _onStorageCleanupUpdated = newValue } }
    }

    var onPhoneAlert: (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostPhoneAlertEvent) -> Void)? {
        get { lock.withLock { _onPhoneAlert } }
        set {
            let drained: [(environmentID: String, socketID: String, event: HostPhoneAlertEvent)] = lock.withLock {
                _onPhoneAlert = newValue
                guard newValue != nil else { return [] }
                let out = bufferedPhoneAlerts; bufferedPhoneAlerts.removeAll(); return out
            }
            if let handler = newValue { for item in drained { handler(item.environmentID, item.socketID, item.event) } }
        }
    }
    var onTemporaryWebSessionAlert: (@Sendable (_ environmentID: String, _ alert: HostTemporaryWebSessionAlertEvent) -> Void)? {
        get { lock.withLock { _onTemporaryWebSessionAlert } }
        set {
            let drained: [(environmentID: String, alert: HostTemporaryWebSessionAlertEvent)] = lock.withLock {
                _onTemporaryWebSessionAlert = newValue
                guard newValue != nil else { return [] }
                let out = bufferedTemporaryWebSessionAlerts; bufferedTemporaryWebSessionAlerts.removeAll(); return out
            }
            if let handler = newValue { for item in drained { handler(item.environmentID, item.alert) } }
        }
    }

    func caughtUpCardEnvironments() -> Set<String> { lock.withLock { cardsCaughtUpEnvs } }
    func supportsPushSeal(for environmentID: String) -> Bool { lock.withLock { pushSealSupportedEnvs.contains(environmentID) } }
    func supportsPhoneAlerts(for environmentID: String) -> Bool { lock.withLock { phoneAlertsSupportedByEnv[environmentID] ?? false } }
    func supportsPushCoalescing(for environmentID: String) -> Bool { lock.withLock { pushCoalesceSupportedByEnv[environmentID] ?? false } }
    func phoneID(for environmentID: String) -> String? { lock.withLock { phoneIDByEnv[environmentID] } }
    func hostLabel(for environmentID: String) -> String? { lock.withLock { hostLabelsByEnv[environmentID] } }

    static func buildPongReplyIfPing(root: [String: Any]) -> String? {
        guard (root["type"] as? String) == "ping" else { return nil }
        let at = (root["at"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? currentRFC3339UTC()
        return LiveGoatCoreClientProjections.encodeJSON(["type": "pong", "at": at])
    }

    static func buildPongReplyIfPing(_ rawJSON: String) -> String? {
        guard rawJSON.contains("\"ping\""), let obj = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        return buildPongReplyIfPing(root: obj)
    }

    func recordThreadRequestTarget(requestID: String, environmentID: String, threadID: String) {
        let req = requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        let tid = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !req.isEmpty, !tid.isEmpty else { return }
        lock.withLock {
            if threadRequestTargetsByID[req] == nil {
                threadRequestTargetOrder.append(req)
                if threadRequestTargetOrder.count > Self.maxThreadRequestTargets {
                    threadRequestTargetsByID.removeValue(forKey: threadRequestTargetOrder.removeFirst())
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
            for (scopedID, entry) in cardsByEnv[environmentID] ?? [:] { out[HostScopedThreadID.rawThreadID(from: scopedID)] = entry.metadata }
            return out
        }
    }

    /// Direct paired host ALWAYS beats relayed copy; among relayed copies prefer higher appliedSeq,
    /// newer updatedMs, then lexicographically smallest transport environment ID.
    static func shouldPreferCard(_ lhs: CardEntry, over rhs: CardEntry) -> Bool {
        if lhs.isDirect != rhs.isDirect { return lhs.isDirect }
        if lhs.appliedSeq != rhs.appliedSeq { return lhs.appliedSeq > rhs.appliedSeq }
        if lhs.updatedMs != rhs.updatedMs { return lhs.updatedMs > rhs.updatedMs }
        return lhs.transportEnvironmentID < rhs.transportEnvironmentID
    }

    private static func shouldPreferLifecycle(_ lhs: TransportLifecycleEntry, over rhs: TransportLifecycleEntry) -> Bool {
        if lhs.isDirect != rhs.isDirect { return lhs.isDirect }
        if lhs.appliedSeq != rhs.appliedSeq { return lhs.appliedSeq > rhs.appliedSeq }
        if lhs.updatedMs != rhs.updatedMs { return lhs.updatedMs > rhs.updatedMs }
        return lhs.transportEnvironmentID < rhs.transportEnvironmentID
    }

    private static func comparePinOrder(_ lKey: String?, _ rKey: String?) -> Bool? {
        switch (lKey, rKey) {
        case let (l?, r?) where l != r: return l < r
        case (_?, nil): return true
        case (nil, _?): return false
        default: return nil
        }
    }

    private static func sortCardEntries(_ entries: [CardEntry]) -> [ThreadSummary] {
        entries.sorted { lhs, rhs in
            if lhs.summary.isPinned != rhs.summary.isPinned { return lhs.summary.isPinned }
            if lhs.summary.isPinned, let cmp = comparePinOrder(lhs.pinOrderKey, rhs.pinOrderKey) { return cmp }
            return lhs.updatedMs > rhs.updatedMs
        }.map(\.summary)
    }

    private static func upsertPreferred(_ entry: CardEntry, forKey key: String, into map: inout [String: CardEntry]) {
        if let existing = map[key] {
            if shouldPreferCard(entry, over: existing) { map[key] = entry }
        } else { map[key] = entry }
    }

    func allPinOrderKeysByScopedID() -> [String: String] {
        lock.withLock {
            var best: [String: CardEntry] = [:]
            for envCards in cardsByEnv.values {
                for (scopedID, entry) in envCards where entry.pinOrderKey != nil { Self.upsertPreferred(entry, forKey: scopedID, into: &best) }
            }
            return best.compactMapValues(\.pinOrderKey)
        }
    }

    func pinOrderKey(forScopedID scopedID: String) -> String? {
        lock.withLock {
            var best: CardEntry?
            for envCards in cardsByEnv.values {
                guard let entry = envCards[scopedID] else { continue }
                if let current = best { if Self.shouldPreferCard(entry, over: current) { best = entry } } else { best = entry }
            }
            return best?.pinOrderKey
        }
    }

    func pinnedEntriesInOrder(forMachineID machineID: String) -> [(scopedID: String, pinOrderKey: String?)] {
        lock.withLock {
            var deduped: [String: CardEntry] = [:]
            for envCards in cardsByEnv.values {
                for (scopedID, entry) in envCards where entry.summary.isPinned && !entry.summary.isArchived {
                    let owner = entry.summary.machineID.isEmpty ? entry.transportEnvironmentID : entry.summary.machineID
                    guard owner == machineID else { continue }
                    Self.upsertPreferred(entry, forKey: scopedID, into: &deduped)
                }
            }
            return deduped.sorted { lhs, rhs in
                if let cmp = Self.comparePinOrder(lhs.value.pinOrderKey, rhs.value.pinOrderKey) { return cmp }
                return lhs.value.updatedMs != rhs.value.updatedMs ? lhs.value.updatedMs > rhs.value.updatedMs : lhs.key < rhs.key
            }.map { ($0.key, $0.value.pinOrderKey) }
        }
    }

    func seedProvisionalLifecycle(_ record: LiveThreadCardLifecycleRecord, forScopedID scopedID: String) {
        let entry = TransportLifecycleEntry(
            record: record, isDirect: record.remoteMachineNodeID == nil,
            appliedSeq: record.appliedSeq, updatedMs: record.updatedAtMs, transportEnvironmentID: record.transportEnvironmentID
        )
        let winner = lock.withLock { () -> LiveThreadCardLifecycleRecord? in
            if lifecyclesByTransportAndScoped[record.transportEnvironmentID]?[scopedID] == nil {
                lifecyclesByTransportAndScoped[record.transportEnvironmentID, default: [:]][scopedID] = entry
            }
            return winningLifecycleLocked(forScopedID: scopedID)?.record
        }
        if let winner { threadList.recordLifecycle(winner, forScopedID: scopedID) }
    }

    func winningLifecycleLocked(forScopedID scopedID: String) -> TransportLifecycleEntry? {
        if let parsed = HostScopedThreadID.parse(scopedID),
           let direct = lifecyclesByTransportAndScoped[parsed.environmentID]?[scopedID], direct.isDirect { return direct }
        var best: TransportLifecycleEntry?
        for byScoped in lifecyclesByTransportAndScoped.values {
            guard let candidate = byScoped[scopedID] else { continue }
            if let current = best { if Self.shouldPreferLifecycle(candidate, over: current) { best = candidate } } else { best = candidate }
        }
        return best
    }

    /// The first of these scoped ids with a card, preferring the named host's own copy. An open thread asks for its card on
    /// every workspace event; `liveThreads` would sort every card of the fleet to answer.
    func liveThread(anyOf scopedIDs: [String], preferring environmentID: String) -> ThreadSummary? {
        lock.withLock {
            if let cards = cardsByEnv[environmentID] {
                for id in scopedIDs { if let hit = cards[id] { return hit.summary } }
            }
            for id in scopedIDs {
                var best: CardEntry?
                for cards in cardsByEnv.values {
                    guard let entry = cards[id] else { continue }
                    if let current = best { if Self.shouldPreferCard(entry, over: current) { best = entry } } else { best = entry }
                }
                if let best { return best.summary }
            }
            return nil
        }
    }

    func liveThreads(environmentID: String? = nil) -> [ThreadSummary] {
        lock.withLock {
            if let environmentID {
                if let cached = cachedLiveThreadsByEnv[environmentID], cached.revision == cardsRevision { return cached.threads }
                var deduped: [String: CardEntry] = [:]
                for entry in (cardsByEnv[environmentID] ?? [:]).values { Self.upsertPreferred(entry, forKey: entry.summary.id, into: &deduped) }
                let sorted = groupsAndJobs.withGroupCounts(showingWaitingReads(Self.sortCardEntries(Array(deduped.values))))
                cachedLiveThreadsByEnv[environmentID] = (revision: cardsRevision, threads: sorted)
                return sorted
            }
            if let cached = cachedAllLiveThreads, cached.revision == cardsRevision { return cached.threads }
            var deduped: [String: CardEntry] = [:]
            for envCards in cardsByEnv.values {
                for entry in envCards.values { Self.upsertPreferred(entry, forKey: entry.summary.id, into: &deduped) }
            }
            let sorted = groupsAndJobs.withGroupCounts(showingWaitingReads(Self.sortCardEntries(Array(deduped.values))))
            cachedAllLiveThreads = (revision: cardsRevision, threads: sorted)
            return sorted
        }
    }

    func liveThreadsIndexForBots() -> (byMachineAndRaw: [String: [String: ThreadSummary]], metadataByEnvAndRaw: [String: [String: LiveThreadCardMetadata]]) {
        lock.withLock {
            if let cached = cachedLiveThreadsIndex, cached.revision == cardsRevision { return (cached.byMachineAndRaw, cached.metadataByEnvAndRaw) }
            var byMachine: [String: [String: ThreadSummary]] = [:], bestEntryByMachine: [String: [String: CardEntry]] = [:]
            var metaByEnv: [String: [String: LiveThreadCardMetadata]] = [:]
            for (envID, envCards) in cardsByEnv {
                var envMeta: [String: LiveThreadCardMetadata] = [:]; envMeta.reserveCapacity(envCards.count)
                for (scopedID, entry) in envCards {
                    let raw = HostScopedThreadID.rawThreadID(from: scopedID)
                    envMeta[raw] = entry.metadata
                    let machineKey = entry.summary.machineID.isEmpty ? envID : entry.summary.machineID
                    for key in (machineKey == envID ? [envID] : [machineKey, envID]) {
                        if let prev = bestEntryByMachine[key]?[raw] {
                            if Self.shouldPreferCard(entry, over: prev) {
                                byMachine[key, default: [:]][raw] = entry.summary; bestEntryByMachine[key, default: [:]][raw] = entry
                            }
                        } else {
                            byMachine[key, default: [:]][raw] = entry.summary; bestEntryByMachine[key, default: [:]][raw] = entry
                        }
                    }
                }
                metaByEnv[envID] = envMeta
            }
            cachedLiveThreadsIndex = (revision: cardsRevision, byMachineAndRaw: byMachine, metadataByEnvAndRaw: metaByEnv)
            return (byMachine, metaByEnv)
        }
    }

    func parsedBotProfiles(environmentID: String, botsByID: [String: String]) -> [ParsedBotProfile] {
        guard !botsByID.isEmpty else { return [] }
        let existing = lock.withLock { parsedBotProfilesByEnv[environmentID] ?? [:] }
        var nextCache: [String: (rawJSON: String, parsed: ParsedBotProfile?)] = [:]; nextCache.reserveCapacity(botsByID.count)
        var profiles: [ParsedBotProfile] = []; profiles.reserveCapacity(botsByID.count)
        for (botID, rawJSON) in botsByID {
            if let hit = existing[botID], hit.rawJSON == rawJSON {
                nextCache[botID] = hit; if let p = hit.parsed { profiles.append(p) }
            } else {
                let p = LiveGoatCoreClientProjections.parseBotProfile(json: rawJSON)
                nextCache[botID] = (rawJSON: rawJSON, parsed: p); if let p { profiles.append(p) }
            }
        }
        lock.withLock { parsedBotProfilesByEnv[environmentID] = nextCache }
        return LiveGoatCoreClientProjections.sortParsedBotProfiles(profiles)
    }

    func parsedBotBundle(bundleKey: String, rawJSON: String) -> [ParsedBotProfile] {
        if let hit = lock.withLock({ parsedBotBundlesByKey[bundleKey] }), hit.rawJSON == rawJSON { return hit.parsed }
        let parsed = LiveGoatCoreClientProjections.parseBotProfiles(json: rawJSON)
        lock.withLock { parsedBotBundlesByKey[bundleKey] = (rawJSON: rawJSON, parsed: parsed) }
        return parsed
    }

    /// The workers of every thread, by computer and thread. Read again only when a card changed.
    private func workersLocked() -> [String: [String: [BotFaceFacts.Conversation]]] {
        if let cached = cachedWorkers, cached.revision == cardsRevision { return cached.byEnvAndRaw }
        // Two computers can send the same worker, and the one that is away sends an old card.
        var newest: [String: (card: CardEntry, envs: Set<String>)] = [:]
        for (env, cards) in cardsByEnv {
            for (id, card) in cards where !card.metadata.workerOf.isEmpty {
                let known = newest[id], machine = card.summary.machineID.isEmpty ? env : card.summary.machineID
                let best = known.map { Self.shouldPreferCard($0.card, over: card) ? $0.card : card } ?? card
                newest[id] = (best, (known?.envs ?? []).union([env, machine]))
            }
        }
        var found: [String: [String: [BotFaceFacts.Conversation]]] = [:]
        for (card, envs) in newest.values where !card.summary.isArchived {
            guard let face = card.metadata.face else { continue }
            for owner in card.metadata.workerOf { for env in envs { found[env, default: [:]][owner, default: []].append(face) } }
        }
        cachedWorkers = (cardsRevision, found)
        return found
    }

    func liveThreadsAndMetadataForBots(rawIDsByEnv: [String: Set<String>]) -> (
        byMachineAndRaw: [String: [String: ThreadSummary]], metadataByEnvAndRaw: [String: [String: LiveThreadCardMetadata]],
        workersByEnvAndRaw: [String: [String: [BotFaceFacts.Conversation]]]
    ) {
        guard rawIDsByEnv.values.contains(where: { !$0.isEmpty }) else { return ([:], [:], [:]) }
        return lock.withLock {
            var byMachine: [String: [String: ThreadSummary]] = [:], bestByMachine: [String: [String: CardEntry]] = [:]
            var metaByEnv: [String: [String: LiveThreadCardMetadata]] = [:]
            for (targetEnv, rawIDs) in rawIDsByEnv {
                for raw in rawIDs {
                    let scopedTarget = HostScopedThreadID.format(environmentID: targetEnv, threadID: raw)
                    if let entry = cardsByEnv[targetEnv]?[scopedTarget] {
                        metaByEnv[targetEnv, default: [:]][raw] = entry.metadata
                        byMachine[targetEnv, default: [:]][raw] = entry.summary
                        bestByMachine[targetEnv, default: [:]][raw] = entry
                        continue
                    }
                    for (transportEnv, envCards) in cardsByEnv {
                        guard let entry = envCards[scopedTarget] ?? envCards[HostScopedThreadID.format(environmentID: transportEnv, threadID: raw)] else { continue }
                        let owner = entry.summary.machineID.isEmpty ? transportEnv : entry.summary.machineID
                        guard owner == targetEnv || transportEnv == targetEnv else { continue }
                        if let prev = bestByMachine[targetEnv]?[raw], !Self.shouldPreferCard(entry, over: prev) { continue }
                        byMachine[targetEnv, default: [:]][raw] = entry.summary
                        bestByMachine[targetEnv, default: [:]][raw] = entry
                        metaByEnv[targetEnv, default: [:]][raw] = entry.metadata
                    }
                }
            }
            return (byMachine, metaByEnv, workersLocked())
        }
    }

    func trimDerivedCaches() -> (evictedEntries: UInt64, estimatedBytes: UInt64) {
        lock.withLock {
            var entries: UInt64 = 0, bytes: UInt64 = 0
            if let all = cachedAllLiveThreads {
                let c = UInt64(all.threads.count); entries &+= c; bytes &+= c &* 1_024; cachedAllLiveThreads = nil
            }
            for cached in cachedLiveThreadsByEnv.values {
                let c = UInt64(cached.threads.count); entries &+= c; bytes &+= c &* 1_024
            }
            cachedLiveThreadsByEnv.removeAll()
            if let idx = cachedLiveThreadsIndex {
                let tr = idx.byMachineAndRaw.values.reduce(UInt64(0)) { $0 &+ UInt64($1.count) }
                let mr = idx.metadataByEnvAndRaw.values.reduce(UInt64(0)) { $0 &+ UInt64($1.count) }
                entries &+= tr &+ mr; bytes &+= (tr &* 1_024) &+ (mr &* 384); cachedLiveThreadsIndex = nil
            }
            for envMap in parsedBotProfilesByEnv.values {
                entries &+= UInt64(envMap.count)
                for item in envMap.values { bytes &+= UInt64(item.rawJSON.utf8.count) &+ 512 }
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
                parsedBotProfilesByEnv.removeAll(); parsedBotBundlesByKey.removeAll()
            }
        }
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
            for key in [environmentID, InboxClientMemory.freshPartsKey(environmentID)] { pendingInboxParts.removeValue(forKey: key) }
            phoneIDByEnv.removeValue(forKey: environmentID)
            phoneAlertsSupportedByEnv.removeValue(forKey: environmentID)
            pushSealSupportedEnvs.remove(environmentID)
            pushCoalesceSupportedByEnv.removeValue(forKey: environmentID)
            cardsCaughtUpEnvs.remove(environmentID)
            parsedBotProfilesByEnv.removeValue(forKey: environmentID)
            parsedBotBundlesByKey.removeValue(forKey: "env:\(environmentID)")
            parsedBotBundlesByKey.removeValue(forKey: "hub:\(environmentID)")
            inboxMetasByEnv.removeValue(forKey: environmentID)
            threadRequestTargetsByID = threadRequestTargetsByID.filter { $0.value.environmentID != environmentID }
            threadRequestTargetOrder.removeAll { threadRequestTargetsByID[$0] == nil }
            threadUsageByEnvAndThread.removeValue(forKey: environmentID)
            for key in threadUsageByEnvAndThread.keys {
                if var map = threadUsageByEnvAndThread[key] {
                    map.removeAll { _, ev in ev.environmentID == environmentID }
                    threadUsageByEnvAndThread[key] = map.isEmpty ? nil : map
                }
            }
            threadGroupsByEnv.removeValue(forKey: environmentID)
            attentionByEnv.removeValue(forKey: environmentID)
            agentCursorByEnvAndThread.removeValue(forKey: environmentID)
            for key in agentCursorByEnvAndThread.keys {
                if var map = agentCursorByEnvAndThread[key] {
                    map.removeAll { _, ev in ev.environmentID == environmentID }
                    agentCursorByEnvAndThread[key] = map.isEmpty ? nil : map
                }
            }
            appearanceByEnv.removeValue(forKey: environmentID)
            storageCleanupByEnv.removeValue(forKey: environmentID)
            _workspaceDataRevision &+= 1
            let alertPrefix = "\(environmentID)\u{0000}"
            seenPhoneAlertKeys = seenPhoneAlertKeys.filter { !$0.hasPrefix(alertPrefix) }
            seenPhoneAlertOrder.removeAll { $0.hasPrefix(alertPrefix) }
            seenTempWebAlertKeys = seenTempWebAlertKeys.filter { !$0.hasPrefix(alertPrefix) }
            seenTempWebAlertOrder.removeAll { $0.hasPrefix(alertPrefix) }
            bufferedTemporaryWebSessionAlerts.removeAll { $0.environmentID == environmentID }
            return removedKeys.compactMap { scoped in winningLifecycleLocked(forScopedID: scoped).map { (scoped, $0.record) } }
        }
        _ = inboxFleet.removeComputer(environmentId: environmentID)
        threadList.clearEnvironment(environmentID)
        for item in survivingLifecycles { threadList.recordLifecycle(item.record, forScopedID: item.scopedID) }
        rpcSession.clearEnvironment(environmentID)
        cardCursorStore.clear(environmentID: environmentID)
        waitingReads.forgetHost(environmentID)
        fleetPages.clearEnvironment(environmentID); groupsAndJobs.clearEnvironment(environmentID, catalog: catalog); mainListFills.stop(environmentID: environmentID); mainListFills.forgetMachine(environmentID); groupCountsChanged(); onMainListDue?(environmentID, false)
        catalog.clearEnvironment(environmentID)
        botSettings.clearEnvironment(environmentID)
        memory.clear(environmentID)
        providerAccountsStore.clear(environmentID)
        livePreview.clearEnvironment(environmentID)
    }
}
