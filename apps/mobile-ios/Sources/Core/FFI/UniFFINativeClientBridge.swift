import CryptoKit
import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Strongly-typed Swift 6 UniFFI adapter over `NativeClientHandle` (R-18A SQLite v3 `shell_store`,
/// cold-start `CardIndexes`, unbounded cursor KV, auto-GSB1, and R-17D `SupervisorHandle`).
public final class UniFFINativeClientBridge: NativeClientBridgeProtocol, @unchecked Sendable {
    public static var isAvailable: Bool {
        #if canImport(GoatClientCore)
        return true
        #else
        return false
        #endif
    }

    static func resolvedOutboxDispatchGeneration(
        environmentID: String,
        activeSocketID: String?,
        attachmentEpochsBySocket: [String: UInt64],
        latestEpochByEnv: [String: UInt64]
    ) -> UInt64 {
        max(activeSocketID.flatMap { attachmentEpochsBySocket[$0] } ?? 0, latestEpochByEnv[environmentID] ?? 0, 1)
    }

    static func resolvedSocketAttachmentEpoch(
        environmentID: String,
        socketID: String,
        fence: SocketFenceTracker
    ) -> UInt64 {
        if let direct = fence.attachmentEpochsBySocket[socketID], direct > 0 { return direct }
        return max(fence.latestAttachmentEpochByEnv[environmentID] ?? 1, 1)
    }

    static func boundedSubscriptionScopeID(environmentID: String, topic: String, paramsJSON: String?) -> String {
        let rawSuffix = paramsJSON ?? topic
        let candidate = "\(environmentID):\(topic):\(rawSuffix)"
        if rawSuffix.utf8.count <= 64, candidate.utf8.count <= 128 { return candidate }
        let compact = "\(compactScopeSegment(environmentID, maxBytes: 32)):\(compactScopeSegment(topic, maxBytes: 32)):h:\(sha256HexPrefix(rawSuffix, bytes: 16))"
        return compact.utf8.count <= 128
            ? compact
            : "sub:\(sha256HexPrefix("\(environmentID)\u{0000}\(topic)\u{0000}\(rawSuffix)", bytes: 24))"
    }

    private static func compactScopeSegment(_ value: String, maxBytes: Int) -> String {
        if value.utf8.count <= maxBytes { return value }
        let digest = sha256HexPrefix(value, bytes: 6)
        let budget = max(4, maxBytes - digest.utf8.count - 1)
        var prefix = ""
        for ch in value {
            let next = prefix + String(ch)
            if next.utf8.count > budget { break }
            prefix = next
        }
        return "\(prefix)-\(digest)"
    }

    private static func sha256HexPrefix(_ text: String, bytes: Int) -> String {
        SHA256.hash(data: Data(text.utf8)).prefix(bytes).map { String(format: "%02x", $0) }.joined()
    }

    static func isAssistantTextStreamKind(_ rawStreamKind: String?) -> Bool {
        guard let trimmed = rawStreamKind?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
              !trimmed.isEmpty else { return true }
        return trimmed == "assistant_text" || trimmed == "assistant" || trimmed == "plan_text"
    }

    struct ShellCardStatusBucket: Equatable, Sendable {
        let key: String
        let count: UInt64
    }

    struct ShellCardEnvironmentBuckets: Equatable, Sendable {
        let environmentID: String
        let total: UInt64
        let byStatus: [ShellCardStatusBucket]
    }

    static func buildShellSummaryFromSingleQuery(
        total: UInt64,
        byStatus: [ShellCardStatusBucket],
        byEnvironment: [ShellCardStatusBucket]
    ) -> NativeShellSummaryRecord {
        let global = aggregateStatusCounts(byStatus)
        let envBuckets: [ShellCardEnvironmentBuckets]
        if byEnvironment.count == 1, let only = byEnvironment.first {
            envBuckets = [ShellCardEnvironmentBuckets(environmentID: only.key, total: only.count, byStatus: byStatus)]
        } else if global.running == 0 && global.needsYou == 0 && global.archived == 0 {
            envBuckets = byEnvironment.map { ShellCardEnvironmentBuckets(environmentID: $0.key, total: $0.count, byStatus: []) }
        } else {
            envBuckets = []
        }
        return buildShellSummary(total: total, byStatus: byStatus, byEnvironment: envBuckets)
    }

    static func buildShellSummary(
        total: UInt64,
        byStatus: [ShellCardStatusBucket],
        byEnvironment: [ShellCardEnvironmentBuckets]
    ) -> NativeShellSummaryRecord {
        let global = aggregateStatusCounts(byStatus)
        let machines = byEnvironment.map { env -> NativeShellMachineCountRecord in
            let c = aggregateStatusCounts(env.byStatus)
            return NativeShellMachineCountRecord(
                machineID: env.environmentID, totalCards: env.total,
                archivedCards: c.archived, runningCards: c.running, needsYouCards: c.needsYou, latestUpdatedAtMs: nil
            )
        }
        return NativeShellSummaryRecord(
            totalCards: total, archivedCards: global.archived,
            totalRunning: global.running, totalNeedsYou: global.needsYou, machines: machines
        )
    }

    private static func aggregateStatusCounts(_ buckets: [ShellCardStatusBucket]) -> (archived: UInt64, running: UInt64, needsYou: UInt64) {
        var archived: UInt64 = 0, running: UInt64 = 0, needsYou: UInt64 = 0
        for b in buckets {
            switch b.key.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "archived": archived &+= b.count
            case "running": running &+= b.count
            case "needs_you", "needs_approval", "waiting": needsYou &+= b.count
            default: break
            }
        }
        return (archived, running, needsYou)
    }

    #if canImport(GoatClientCore)
    private final class WakeListenerAdapter: NativeClientWakeListener, @unchecked Sendable {
        private let onWake: @Sendable () -> Void
        init(onWake: @escaping @Sendable () -> Void) { self.onWake = onWake }
        func onNativeChangesAvailable(signal: FfiNativeWakeSignal) throws { onWake() }
    }

    let handle: NativeClientHandle
    let pairingService: GoatClientCore.PenPairingService
    let penChannel: GoatPenChannel
    let includeSchemaBinary: Bool
    let lock = NSLock()
    let ffiLifecycleLock = NSLock()
    let inboundFrameDispatcher = InboundFrameDispatcher()
    var penHttpMediaStorage: PenHttpMedia?
    private var wakeListeners: [UInt64: WakeListenerAdapter] = [:]
    var socketFence = SocketFenceTracker()
    private var outboxEnvByClientRequestID: [String: String] = [:]
    private var rpcErrorDetailByRequestID: [String: ExtractedRpcErrorDetail] = [:]
    private var rpcErrorDetailOrder: [String] = []
    private static let maxCachedRpcErrorDetails = 128
    private var inboundFrameHandler: (@Sendable (String, String, String) -> Void)?
    private var parsedInboundFrameHandler: (@Sendable (String, String, String, PreParsedJSONObject?) -> Void)?
    private var socketCloseDetailHandler: (@Sendable (String, String, UInt16, String, String?) -> Void)?
    private var activeSurfaceLabel: String = "workspace"
    /// The subscription each open thread feed got, by its scope.
    var threadSubscriptionIDByScope: [String: String] = [:]
    var rpcRequestsSent: UInt64 = 0
    private var rpcResponsesReceived: UInt64 = 0
    private var quiesceCountTotal: UInt64 = 0
    private var pendingOutboxObservation: PendingOutboxObservation?

    var composerOutbox: ComposerOutboxHandle { handle.composerOutbox() }
    var conversationCache: ConversationCache { handle.conversationCache() }
    var shellCache: CacheShellHandle { handle.shellCache() }
    var cardIndexes: CardIndexes { handle.cardIndexes() }

    public init(
        conversationsDBPath: String,
        shellStorePath: String? = nil,
        penChannel: GoatPenChannel = .release,
        includeSchemaBinary: Bool = true
    ) throws {
        self.penChannel = penChannel
        self.includeSchemaBinary = includeSchemaBinary
        var config = defaultNativeClientConfig(conversationsDbPath: conversationsDBPath)
        if let shellStorePath, !shellStorePath.isEmpty { config.shellStorePath = shellStorePath }
        config.penTransport.channel = penChannel == .dev ? .dev : .release
        config.includeSchemaBinary = includeSchemaBinary
        // The app removes the saved threads that a host's answer and pages did not have. The core still clears those of an older host.
        config.keepSavedCardsOnReset = true
        if let directHintsPath = Self.directHintsPath(channel: penChannel) {
            config.directHintsPath = directHintsPath
            config.penTransport.directHintsPath = directHintsPath
        }
        self.handle = try NativeClientHandle(config: config)
        var pairingConfig = defaultPenPairingConfig()
        pairingConfig.channel = penChannel == .dev ? .dev : .release
        self.pairingService = GoatClientCore.PenPairingService(config: pairingConfig)
    }

    deinit {
        penHttpMediaStorage?.shutdown()
        _ = try? handle.shutdown(nowMs: Self.nowMs())
    }

    static func nowMs() -> UInt64 { UInt64(max(0, Date().timeIntervalSince1970 * 1000.0)) }

    public func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 {
        let adapter = WakeListenerAdapter(onWake: onWake)
        let token = try handle.subscribeWake(listener: adapter)
        lock.withLock { wakeListeners[token] = adapter }
        return token
    }

    public func unsubscribeWake(token: UInt64) {
        _ = try? handle.unsubscribeWake(subscriptionId: token)
        lock.withLock { _ = wakeListeners.removeValue(forKey: token) }
    }

    public func drainChanges(maxItems: UInt32) -> NativeChangeBatch {
        let budget = UInt64(max(maxItems, 1)) * 1024
        guard let batch = try? handle.drainChanges(byteBudget: budget) else {
            return NativeChangeBatch(changes: [], hasMore: false, approxBytes: 0)
        }
        let mapped = Self.mapChangeBatch(batch, consumeRpcErrorDetail: { [weak self] reqID in
            guard let self else { return nil }
            return self.lock.withLock {
                guard let detail = self.rpcErrorDetailByRequestID.removeValue(forKey: reqID) else { return nil }
                self.rpcErrorDetailOrder.removeAll { $0 == reqID }
                return detail
            }
        })
        lock.withLock {
            rpcResponsesReceived &+= mapped.rpcResponseCount
            for update in mapped.socketUpdates {
                if let epoch = update.epoch {
                    socketFence.recordOpen(environmentID: update.environmentID, socketID: update.socketID, epoch: epoch, allowReopenFromClosed: false)
                } else {
                    socketFence.markClosed(environmentID: update.environmentID, socketID: update.socketID)
                }
            }
        }
        return NativeChangeBatch(changes: mapped.changes, hasMore: batch.hasMore, approxBytes: batch.approxBytes)
    }

    public func setActiveSurface(_ surface: NativeClientSurface) {
        let (ffiSurface, label): (FfiClientSurface, String) = switch surface {
        case .workspace: (.workspace, "workspace")
        case .inbox: (.workspace, "inbox")
        case .library: (.workspace, "library")
        case .thread(let envID, let threadID): (.thread(environmentId: envID, threadId: threadID), "thread:\(envID)::\(threadID)")
        case .background: (.background, "background")
        }
        lock.withLock { activeSurfaceLabel = label }
        try? handle.setActiveSurface(surface: ffiSurface, nowMs: Self.nowMs())
    }

    public func metricsSnapshot() -> FfiBoundaryMetricsSnapshot {
        let m = handle.ffiMetrics()
        let openConns = UInt64(handle.conversationCache().openConnectionCount()) + UInt64(handle.shellCache().openConnectionCount())
        let state = lock.withLock { (rpcRequestsSent, rpcResponsesReceived, quiesceCountTotal, activeSurfaceLabel) }
        return FfiBoundaryMetricsSnapshot(
            rustInternalEventsTotal: m.rustInternalEventsTotal, ffiDrainBatchesTotal: m.ffiCallsTotal,
            ffiDrainItemsTotal: m.coalescedBatchesTotal, ffiDrainBytesTotal: m.ffiBytesOutTotal,
            ffiWakeSignalsTotal: m.wakeSignalsTotal, ffiWakeSignalsCoalesced: m.offscreenSuppressedEventsTotal,
            rpcRequestsSentTotal: state.0, rpcResponsesReceivedTotal: state.1,
            quiesceCount: state.2, activeOpenConnections: openConns, activeSurface: state.3
        )
    }

    public func canonicalMethodName(_ method: String) -> String { canonicalHostWsMethod(method: method) }

    public func compiledRelays() -> [String] {
        let relays = pairingService.compiledRelays()
        return relays.isEmpty ? PairingLinkParser.defaultPenRelays : relays
    }

    public func setInboundFrameHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ rawJSON: String) -> Void)?) {
        lock.withLock {
            inboundFrameHandler = handler
            if handler == nil { parsedInboundFrameHandler = nil }
        }
    }

    func setParsedInboundFrameHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ rawJSON: String, _ preParsed: PreParsedJSONObject?) -> Void)?) {
        lock.withLock { parsedInboundFrameHandler = handler }
    }

    public func setSocketCloseDetailHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ code: UInt16, _ reason: String, _ refusalReason: String?) -> Void)?) {
        lock.withLock { socketCloseDetailHandler = handler }
    }

    func recordAttachmentEpoch(environmentID: String, socketID: String, epoch: UInt64) {
        lock.withLock { socketFence.recordOpen(environmentID: environmentID, socketID: socketID, epoch: epoch, allowReopenFromClosed: false) }
    }

    func clearAttachmentEpoch(environmentID: String, socketID: String) {
        lock.withLock { socketFence.markClosed(environmentID: environmentID, socketID: socketID) }
    }

    func isStaleSocket(environmentID: String, socketID: String, epoch: UInt64 = 0) -> Bool {
        lock.withLock { socketFence.isStale(environmentID: environmentID, socketID: socketID, epoch: epoch) }
    }

    func notifyInboundFrame(environmentID: String, socketID: String, rawJSON: String, preParsed: PreParsedJSONObject?) {
        let (parsedHandler, rawHandler) = lock.withLock { (parsedInboundFrameHandler, inboundFrameHandler) }
        if let parsedHandler { parsedHandler(environmentID, socketID, rawJSON, preParsed) }
        else { rawHandler?(environmentID, socketID, rawJSON) }
    }

    func recordInboundRpcErrorIfPresent(_ root: [String: Any]) {
        guard let extracted = Self.extractRpcErrorDetail(from: root) else { return }
        lock.withLock {
            if rpcErrorDetailByRequestID[extracted.requestID] == nil {
                rpcErrorDetailOrder.append(extracted.requestID)
                if rpcErrorDetailOrder.count > Self.maxCachedRpcErrorDetails, let oldest = rpcErrorDetailOrder.first {
                    rpcErrorDetailOrder.removeFirst()
                    rpcErrorDetailByRequestID.removeValue(forKey: oldest)
                }
            }
            rpcErrorDetailByRequestID[extracted.requestID] = extracted
        }
    }

    func notifySocketCloseDetail(environmentID: String, socketID: String, code: UInt16, reason: String, refusalReason: String?) {
        let handler = lock.withLock { socketCloseDetailHandler }
        handler?(environmentID, socketID, code, reason, refusalReason)
    }

    /// Primary R-18A SQLite v3 materialized O(1) `shell_summary_counts()` (preserving per-machine
    /// `rootCards`, `runningCards`, `needsYouCards`, `latestUpdatedAtMs`), falling back to
    /// `handle.shellCardsSummary()` only when v3 has not yet populated.
    public func shellSummary() -> NativeShellSummaryRecord? {
        if let v3 = try? handle.shellSummaryCounts(), v3.totalCards > 0 || !v3.machines.isEmpty {
            return Self.mapShellSummaryV3(v3)
        }
        guard let counts = try? handle.shellCardsSummary() else { return nil }
        return Self.buildShellSummaryFromSingleQuery(
            total: counts.total,
            byStatus: counts.byStatus.map { ShellCardStatusBucket(key: $0.key, count: $0.count) },
            byEnvironment: counts.byEnvironment.map { ShellCardStatusBucket(key: $0.key, count: $0.count) }
        )
    }

    /// R-18A indexed SQLite v3 query replacing legacy v2 `cardsQueryPage`.
    public func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
        var query = defaultRootCardsPageQuery()
        query.environmentId = environmentID
        query.rootOnly = nil
        query.archived = nil
        query.limit = limit
        return try handle.queryRootCardsPage(query: query).cards.map(Self.mapShellCardRecordV3)
    }

    /// R-18A indexed SQLite v3 page query paginating `nextCursor` past Rust's 256-row page cap
    /// and preserving `isVisibleBrowseRoot(inEnvironmentID:)` semantics for pinned/cross-machine cards.
    public func queryShellCardsPage(environmentID: String?, rootOnly: Bool, limit: UInt32) throws -> NativeShellCardPageResult {
        let target = max(1, Int(limit))
        let maxPageRows: UInt32 = 256
        let maxPages = 32
        var cursor: FfiCardQueryCursor?
        var collected: [NativeShellCardRecord] = []
        collected.reserveCapacity(min(target, 256))
        var hasMore = false
        var reachedEnd = false
        for _ in 0..<maxPages {
            var query = defaultRootCardsPageQuery()
            query.environmentId = environmentID
            query.rootOnly = nil
            query.archived = rootOnly ? false : nil
            query.cursor = cursor
            query.limit = rootOnly ? maxPageRows : UInt32(clamping: min(Int(maxPageRows), max(1, (target + 1) - collected.count)))
            let page = try handle.queryRootCardsPage(query: query)
            if page.cards.isEmpty { reachedEnd = true; break }
            for raw in page.cards {
                let mapped = Self.mapShellCardRecordV3(raw)
                if rootOnly, mapped.archived || !mapped.isVisibleBrowseRoot(inEnvironmentID: environmentID) { continue }
                if collected.count < target { collected.append(mapped) }
                else { hasMore = true; break }
            }
            if hasMore { break }
            guard page.hasMore, let next = page.nextCursor else { reachedEnd = true; break }
            cursor = next
        }
        let summaryRoots: Int? = rootOnly ? shellSummary().flatMap { summary in
            if let environmentID, !environmentID.isEmpty {
                return summary.machines.first(where: { $0.machineID == environmentID })?.rootCards.map { Int(clamping: $0) }
            }
            return summary.totalRoots.map { Int(clamping: $0) }
        } : nil
        if !hasMore && !reachedEnd { hasMore = summaryRoots.map { $0 > collected.count } ?? true }
        if !hasMore, rootOnly, let summaryRoots, summaryRoots > collected.count { hasMore = true }
        let resolvedTotalRoots: Int? = (rootOnly && summaryRoots != nil) ? (!hasMore ? max(summaryRoots!, collected.count) : (summaryRoots! > collected.count ? summaryRoots : nil)) : nil
        return NativeShellCardPageResult(cards: collected, hasMore: hasMore, totalRoots: resolvedTotalRoots)
    }

    public func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
        let filter = FfiActivityFilter(
            tab: .all, ownedAgentsOnly: false, includeSnoozed: true, includeSettled: false,
            includeArchived: false, environmentId: environmentID
        )
        return try handle.threadSession().listActivityItems(filter: filter, nowMs: Self.nowMs()).map(Self.mapActivityItem)
    }

    public func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
        guard let snap = try? handle.activeMarkdownSnapshotForThread(environmentId: environmentID, threadId: threadID),
              !snap.finished else { return nil }
        return Self.extractMarkdownText(from: snap)
    }

    @discardableResult
    func runLegacyShellImportIfNeeded(sources: SQLiteHotShellCatalogMetadataProvider.LegacyImportDescriptor) -> Bool {
        let shell = handle.shellCache()
        do {
            let status = try shell.legacyImportStatus(generation: shell.generation(), class: .required, nowMs: Int64(Self.nowMs()))
            if status.phase == .complete || status.phase == .importedPendingCleanup { return true }
            let report = try shell.legacyImportRun(generation: shell.generation(), sources: sources.makeFfiLegacyImportSources(), nowMs: Int64(Self.nowMs()))
            GoatCoreLog.info("Legacy shell import completed phase=\(String(describing: report.phase)) kv=\(report.importedKvEntries) cards=\(report.importedShellCards)")
            return report.phase == .complete || report.phase == .importedPendingCleanup
        } catch {
            GoatCoreLog.warning("Legacy shell import deferred/failed: \(error)")
            return false
        }
    }

    public func enqueueOutbox(
        entryID: String, clientRequestID: String, environmentID: String, scopeID: String,
        kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
    ) throws -> NativeOutboxEntryRecord {
        let request = FfiOutboxEnqueueRequest(
            entryId: entryID, clientRequestId: clientRequestID, environmentId: environmentID, scopeId: scopeID,
            kind: kind == .offlineApproval ? .offlineApproval : .threadMessage,
            payloadJson: payloadJSON, attachmentPaths: attachmentPaths, tombstoneEpoch: nil
        )
        switch try handle.composerOutbox().enqueueOutboxEntry(request: request, nowMs: Self.nowMs()) {
        case .enqueued(let entry):
            lock.withLock { outboxEnvByClientRequestID[entry.clientRequestId] = environmentID }
            return Self.mapOutboxEntry(entry)
        case .duplicateIgnored(let existingID, let reqID, let status):
            lock.withLock { outboxEnvByClientRequestID[reqID] = environmentID }
            return NativeOutboxEntryRecord(
                entryID: existingID, clientRequestID: reqID, environmentID: environmentID, scopeID: scopeID,
                kind: kind, payloadJSON: payloadJSON, status: Self.outboxStatusLabel(status)
            )
        }
    }

    public var publishesPendingOutboxChanges: Bool { lock.withLock { pendingOutboxObservation != nil } }

    public func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
        let trimmed = scopeID.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            try lock.withLock {
                if pendingOutboxObservation == nil { pendingOutboxObservation = try PendingOutboxObservation(handle: composerOutbox) }
            }
        }
        return try composerOutbox
            .listOutboxEntries(environmentId: environmentID, scopeId: trimmed.isEmpty ? nil : trimmed)
            .filter { $0.kind == .threadMessage || $0.kind == .offlineApproval }
            .map(Self.mapOutboxEntry)
    }

    public func ackOutboxDelivered(clientRequestID: String) throws {
        let now = Self.nowMs()
        let trackedEnv = lock.withLock { outboxEnvByClientRequestID.removeValue(forKey: clientRequestID) }
        if (try? handle.composerOutbox().ackDelivered(clientRequestId: clientRequestID, nowMs: now)) != nil { return }
        guard let envID = trackedEnv else {
            _ = try handle.composerOutbox().ackDelivered(clientRequestId: clientRequestID, nowMs: now)
            return
        }
        let queued = (try? handle.composerOutbox().listOutboxEntries(environmentId: envID, scopeId: nil)) ?? []
        let gen = lock.withLock {
            Self.resolvedOutboxDispatchGeneration(
                environmentID: envID, activeSocketID: socketFence.activeSocketByEnv[envID],
                attachmentEpochsBySocket: socketFence.attachmentEpochsBySocket, latestEpochByEnv: socketFence.latestAttachmentEpochByEnv
            )
        }
        if queued.first?.clientRequestId == clientRequestID {
            _ = try? handle.composerOutbox().takeReadyForDispatch(environmentId: envID, socketGeneration: gen, nowMs: now, maxEntries: 1)
            if (try? handle.composerOutbox().ackDelivered(clientRequestId: clientRequestID, nowMs: now)) != nil { return }
        }
        if let match = queued.first(where: { $0.clientRequestId == clientRequestID }) {
            _ = try handle.composerOutbox().cancelOutboxEntry(entryId: match.entryId, nowMs: now)
        }
    }

    public func cancelOutbox(entryID: String) throws -> Bool {
        _ = try handle.composerOutbox().cancelOutboxEntry(entryId: entryID, nowMs: Self.nowMs())
        return true
    }

    public func retryOutbox(entryID: String) throws -> Bool {
        _ = try handle.composerOutbox().retryFailedOutboxEntry(entryId: entryID, nowMs: Self.nowMs())
        return true
    }

    public func pauseWrites() -> NativeLifecycleReport {
        let report = try? handle.willResignActive(nowMs: Self.nowMs())
        return NativeLifecycleReport(
            lifecycleGeneration: report?.lifecycleGeneration ?? 0,
            openConnections: handle.conversationCache().openConnectionCount() + handle.shellCache().openConnectionCount()
        )
    }

    public func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
        let nowMs = Self.nowMs()
        let report = deadlineMs == 0
            ? try handle.backgroundTimeExpiring(nowMs: nowMs)
            : try handle.quiesceAndClose(deadlineMs: UInt64(deadlineMs), nowMs: nowMs)
        lock.withLock { quiesceCountTotal &+= 1 }
        return NativeQuiesceReport(totalOpenConnectionsAfter: report.totalOpenConnectionsAfter, safeToSuspend: report.safeToSuspend)
    }

    public func willEnterForeground() -> NativeLifecycleReport {
        let report = try? handle.resumeWrites(nowMs: Self.nowMs())
        return NativeLifecycleReport(
            lifecycleGeneration: report?.lifecycleGeneration ?? 0,
            openConnections: handle.conversationCache().openConnectionCount() + handle.shellCache().openConnectionCount()
        )
    }

    public func didBecomeActive() -> NativeLifecycleReport { willEnterForeground() }

    public func trimMemory() -> NativeTrimReport {
        guard let r = try? handle.trimMemory(keepActiveSurface: true) else { return NativeTrimReport(freedBytes: 0) }
        let units = r.engineScopes &+ UInt64(r.evictedSessions) &+ UInt64(r.evictedMarkdownSessions)
            &+ UInt64(r.shellStoreClosedReaders) &+ (r.conversationsTrimmed ? 1 : 0)
        return NativeTrimReport(freedBytes: r.engineScopes, trimmedCacheEntries: units, reclaimedVolatileBytes: 0)
    }
    #else
    public init(conversationsDBPath: String, shellStorePath: String? = nil, penChannel: GoatPenChannel = .release, includeSchemaBinary: Bool = true) throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "UniFFINativeClientBridge.init")
    }

    func setParsedInboundFrameHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ rawJSON: String, _ preParsed: PreParsedJSONObject?) -> Void)?) { _ = handler }

    @discardableResult
    func runLegacyShellImportIfNeeded(sources: SQLiteHotShellCatalogMetadataProvider.LegacyImportDescriptor) -> Bool { true }
    #endif
}
