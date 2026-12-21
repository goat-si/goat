import CryptoKit
import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Strongly-typed Swift 6 UniFFI adapter over M1-INT `NativeClientHandle` and `PenPairingService`.
/// Compiles cleanly both when `GoatClientCore` is linked (real-hub mode) and in standalone
/// SwiftPM builds where `isAvailable` honestly returns `false`.
public final class UniFFINativeClientBridge: NativeClientBridgeProtocol, @unchecked Sendable {
    public static var isAvailable: Bool {
        #if canImport(GoatClientCore)
        return true
        #else
        return false
        #endif
    }

    /// Resolves the monotonic Rust `ComposerOutboxHandle` dispatch generation for an environment so
    /// reconnected sockets (epoch >= 2) never pass a stale generation `1` to `takeReadyForDispatch`.
    static func resolvedOutboxDispatchGeneration(
        environmentID: String,
        activeSocketID: String?,
        attachmentEpochsBySocket: [String: UInt64],
        latestEpochByEnv: [String: UInt64]
    ) -> UInt64 {
        let socketEpoch = activeSocketID.flatMap { attachmentEpochsBySocket[$0] } ?? 0
        let envEpoch = latestEpochByEnv[environmentID] ?? 0
        return max(socketEpoch, envEpoch, 1)
    }

    /// Resolves the authoritative attachment epoch for `socketID` on `environmentID`, never falling
    /// back to stale epoch `1` after a reconnect (`epoch >= 2`) when `latestAttachmentEpochByEnv`
    /// already advanced (`P0-5`).
    static func resolvedSocketAttachmentEpoch(
        environmentID: String,
        socketID: String,
        fence: SocketFenceTracker
    ) -> UInt64 {
        if let direct = fence.attachmentEpochsBySocket[socketID], direct > 0 {
            return direct
        }
        return max(fence.latestAttachmentEpochByEnv[environmentID] ?? 1, 1)
    }

    /// Formats a deterministic, collision-resistant subscription `scopeId` strictly `<= 128` UTF-8
    /// bytes (well under `MAX_RPC_IDENTIFIER_BYTES = 256` in `crates/goat2-host-ws/src/codec.rs:120`)
    /// so long remote `subscribe_thread` `paramsJSON` payloads never fail codec validation (`P0-5`).
    static func boundedSubscriptionScopeID(
        environmentID: String,
        topic: String,
        paramsJSON: String?
    ) -> String {
        let rawSuffix = paramsJSON ?? topic
        let candidate = "\(environmentID):\(topic):\(rawSuffix)"
        if rawSuffix.utf8.count <= 64, candidate.utf8.count <= 128 {
            return candidate
        }
        let envPart = compactScopeSegment(environmentID, maxBytes: 32)
        let topicPart = compactScopeSegment(topic, maxBytes: 32)
        let suffixHash = sha256HexPrefix(rawSuffix, bytes: 16)
        let compact = "\(envPart):\(topicPart):h:\(suffixHash)"
        if compact.utf8.count <= 128 {
            return compact
        }
        return "sub:\(sha256HexPrefix("\(environmentID)\u{0000}\(topic)\u{0000}\(rawSuffix)", bytes: 24))"
    }

    private static func compactScopeSegment(_ value: String, maxBytes: Int) -> String {
        if value.utf8.count <= maxBytes { return value }
        let digest = sha256HexPrefix(value, bytes: 6)
        let prefixBudget = max(4, maxBytes - digest.utf8.count - 1)
        var prefix = ""
        for ch in value {
            let next = prefix + String(ch)
            if next.utf8.count > prefixBudget { break }
            prefix = next
        }
        return "\(prefix)-\(digest)"
    }

    private static func sha256HexPrefix(_ text: String, bytes: Int) -> String {
        let digest = SHA256.hash(data: Data(text.utf8))
        return digest.prefix(bytes).map { String(format: "%02x", $0) }.joined()
    }

    /// Classifies whether an inbound `VisibleThreadDelta.streamKind` carries assistant text
    /// (aligned with Rust `is_assistant_markdown_stream`: `assistant_text`, `assistant`, `plan_text`,
    /// or empty/omitted) so non-assistant deltas (`reasoning`, `command_output`, `widget_html`)
    /// never bleed into visible assistant bubbles (`UniFFINativeClientBridge+Mapping.swift`).
    static func isAssistantTextStreamKind(_ rawStreamKind: String?) -> Bool {
        guard let trimmed = rawStreamKind?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
              !trimmed.isEmpty else {
            return true
        }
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

    /// Single-query projection of Rust `NativeClientHandle::shell_cards_summary()` (`FfiShellCardCounts`)
    /// into `NativeShellSummaryRecord`, eliminating the 1+M per-environment SQLite `cardsCounts` loop.
    static func buildShellSummaryFromSingleQuery(
        total: UInt64,
        byStatus: [ShellCardStatusBucket],
        byEnvironment: [ShellCardStatusBucket]
    ) -> NativeShellSummaryRecord {
        let globalCounts = aggregateStatusCounts(byStatus)
        let envBuckets: [ShellCardEnvironmentBuckets]
        if byEnvironment.count == 1, let only = byEnvironment.first {
            envBuckets = [
                ShellCardEnvironmentBuckets(
                    environmentID: only.key,
                    total: only.count,
                    byStatus: byStatus
                ),
            ]
        } else if globalCounts.running == 0 && globalCounts.needsYou == 0 && globalCounts.archived == 0 {
            // Every environment has exact zero status counts when global status buckets are all zero.
            envBuckets = byEnvironment.map { env in
                ShellCardEnvironmentBuckets(
                    environmentID: env.key,
                    total: env.count,
                    byStatus: []
                )
            }
        } else {
            // Per-environment running/needsYou breakdown is unavailable from one global query; leave
            // `machines` empty so `LiveGoatCoreClient+WorkspaceSnapshot` preserves `hotMachine?.waiting`
            // / `hotMachine?.running` fallback counts instead of clobbering them with fabricated zeros.
            envBuckets = []
        }
        return buildShellSummary(
            total: total,
            byStatus: byStatus,
            byEnvironment: envBuckets
        )
    }

    /// Maps Rust `NativeClientHandle::shell_cards_summary()` (`FfiShellCardCounts`) into
    /// `NativeShellSummaryRecord` without touching legacy `ConversationCache::shell_summary`.
    static func buildShellSummary(
        total: UInt64,
        byStatus: [ShellCardStatusBucket],
        byEnvironment: [ShellCardEnvironmentBuckets]
    ) -> NativeShellSummaryRecord {
        let globalCounts = aggregateStatusCounts(byStatus)
        let machines = byEnvironment.map { env in
            let counts = aggregateStatusCounts(env.byStatus)
            return NativeShellMachineCountRecord(
                machineID: env.environmentID,
                totalCards: env.total,
                archivedCards: counts.archived,
                runningCards: counts.running,
                needsYouCards: counts.needsYou,
                latestUpdatedAtMs: nil
            )
        }
        return NativeShellSummaryRecord(
            totalCards: total,
            archivedCards: globalCounts.archived,
            totalRunning: globalCounts.running,
            totalNeedsYou: globalCounts.needsYou,
            machines: machines
        )
    }

    private static func aggregateStatusCounts(
        _ buckets: [ShellCardStatusBucket]
    ) -> (archived: UInt64, running: UInt64, needsYou: UInt64) {
        var archived: UInt64 = 0
        var running: UInt64 = 0
        var needsYou: UInt64 = 0
        for bucket in buckets {
            switch bucket.key.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "archived":
                archived &+= bucket.count
            case "running":
                running &+= bucket.count
            case "needs_you", "needs_approval", "waiting":
                needsYou &+= bucket.count
            default:
                break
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
    let lock = NSLock()
    /// Serializes socket attach/close lifecycle (`attachSocket` + `recordAttachmentEpoch`,
    /// `onSocketClosed`, `closeManagedSocket`); `handle.ingestRawFrame` runs lock-free outside this
    /// mutex using `isStaleSocket` + Rust `NativeClientHandle`'s internal Send+Sync epoch fencing.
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
    var rpcRequestsSent: UInt64 = 0
    private var rpcResponsesReceived: UInt64 = 0
    private var quiesceCountTotal: UInt64 = 0

    public init(
        conversationsDBPath: String,
        shellStorePath: String? = nil,
        penChannel: GoatPenChannel = .release
    ) throws {
        self.penChannel = penChannel
        var config = defaultNativeClientConfig(conversationsDbPath: conversationsDBPath)
        if let shellStorePath, !shellStorePath.isEmpty {
            config.shellStorePath = shellStorePath
        }
        let channel: PenChannel = penChannel == .dev ? .dev : .release
        config.penTransport.channel = channel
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

    static func nowMs() -> UInt64 {
        UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
    }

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
        let mapped = Self.mapChangeBatch(
            batch,
            consumeRpcErrorDetail: { [weak self] reqID in
                guard let self else { return nil }
                return self.lock.withLock {
                    if let detail = self.rpcErrorDetailByRequestID.removeValue(forKey: reqID) {
                        self.rpcErrorDetailOrder.removeAll { $0 == reqID }
                        return detail
                    }
                    return nil
                }
            }
        )
        lock.withLock {
            rpcResponsesReceived &+= mapped.rpcResponseCount
            for update in mapped.socketUpdates {
                if let epoch = update.epoch {
                    // Never resurrect a socket that already closed before this open batch drained.
                    socketFence.recordOpen(
                        environmentID: update.environmentID,
                        socketID: update.socketID,
                        epoch: epoch,
                        allowReopenFromClosed: false
                    )
                } else {
                    socketFence.markClosed(environmentID: update.environmentID, socketID: update.socketID)
                }
            }
        }
        return NativeChangeBatch(changes: mapped.changes, hasMore: batch.hasMore, approxBytes: batch.approxBytes)
    }

    public func setActiveSurface(_ surface: NativeClientSurface) {
        let ffiSurface: FfiClientSurface
        let label: String
        switch surface {
        case .workspace, .inbox, .library:
            ffiSurface = .workspace
            label = surface == .inbox ? "inbox" : (surface == .library ? "library" : "workspace")
        case .thread(let envID, let threadID):
            ffiSurface = .thread(environmentId: envID, threadId: threadID)
            label = "thread:\(envID)::\(threadID)"
        case .background:
            ffiSurface = .background
            label = "background"
        }
        lock.withLock { activeSurfaceLabel = label }
        try? handle.setActiveSurface(surface: ffiSurface, nowMs: Self.nowMs())
    }

    public func metricsSnapshot() -> FfiBoundaryMetricsSnapshot {
        let m = handle.ffiMetrics()
        let openConns = UInt64(handle.conversationCache().openConnectionCount())
            + UInt64(handle.shellCache().openConnectionCount())
        let state = lock.withLock { (rpcRequestsSent, rpcResponsesReceived, quiesceCountTotal, activeSurfaceLabel) }
        return FfiBoundaryMetricsSnapshot(
            rustInternalEventsTotal: m.rustInternalEventsTotal,
            ffiDrainBatchesTotal: m.ffiCallsTotal,
            ffiDrainItemsTotal: m.coalescedBatchesTotal,
            ffiDrainBytesTotal: m.ffiBytesOutTotal,
            ffiWakeSignalsTotal: m.wakeSignalsTotal,
            ffiWakeSignalsCoalesced: m.offscreenSuppressedEventsTotal,
            rpcRequestsSentTotal: state.0,
            rpcResponsesReceivedTotal: state.1,
            quiesceCount: state.2,
            activeOpenConnections: openConns,
            activeSurface: state.3
        )
    }

    public func canonicalMethodName(_ method: String) -> String {
        canonicalHostWsMethod(method: method)
    }

    public func compiledRelays() -> [String] {
        let relays = pairingService.compiledRelays()
        return relays.isEmpty ? PairingLinkParser.defaultPenRelays : relays
    }

    public func setInboundFrameHandler(
        _ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ rawJSON: String) -> Void)?
    ) {
        lock.withLock {
            inboundFrameHandler = handler
            if handler == nil {
                parsedInboundFrameHandler = nil
            }
        }
    }

    func setParsedInboundFrameHandler(
        _ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ rawJSON: String, _ preParsed: PreParsedJSONObject?) -> Void)?
    ) {
        lock.withLock { parsedInboundFrameHandler = handler }
    }

    public func setSocketCloseDetailHandler(
        _ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ code: UInt16, _ reason: String, _ refusalReason: String?) -> Void)?
    ) {
        lock.withLock { socketCloseDetailHandler = handler }
    }

    func recordAttachmentEpoch(environmentID: String, socketID: String, epoch: UInt64) {
        lock.withLock {
            // Never resurrect a socket already marked closed by a racing `closeManagedSocket` (`P2-3`).
            socketFence.recordOpen(
                environmentID: environmentID,
                socketID: socketID,
                epoch: epoch,
                allowReopenFromClosed: false
            )
        }
    }

    func clearAttachmentEpoch(environmentID: String, socketID: String) {
        lock.withLock {
            socketFence.markClosed(environmentID: environmentID, socketID: socketID)
        }
    }

    func isStaleSocket(environmentID: String, socketID: String, epoch: UInt64 = 0) -> Bool {
        lock.withLock {
            socketFence.isStale(environmentID: environmentID, socketID: socketID, epoch: epoch)
        }
    }

    func notifyInboundFrame(
        environmentID: String,
        socketID: String,
        rawJSON: String,
        preParsed: PreParsedJSONObject?
    ) {
        let (parsedHandler, rawHandler) = lock.withLock { (parsedInboundFrameHandler, inboundFrameHandler) }
        if let parsedHandler {
            parsedHandler(environmentID, socketID, rawJSON, preParsed)
        } else {
            rawHandler?(environmentID, socketID, rawJSON)
        }
    }

    func recordInboundRpcErrorIfPresent(_ root: [String: Any]) {
        guard let extracted = Self.extractRpcErrorDetail(from: root) else { return }
        lock.withLock {
            if rpcErrorDetailByRequestID[extracted.requestID] == nil {
                rpcErrorDetailOrder.append(extracted.requestID)
                if rpcErrorDetailOrder.count > Self.maxCachedRpcErrorDetails,
                   let oldest = rpcErrorDetailOrder.first {
                    rpcErrorDetailOrder.removeFirst()
                    rpcErrorDetailByRequestID.removeValue(forKey: oldest)
                }
            }
            rpcErrorDetailByRequestID[extracted.requestID] = extracted
        }
    }

    func notifySocketCloseDetail(
        environmentID: String,
        socketID: String,
        code: UInt16,
        reason: String,
        refusalReason: String?
    ) {
        let handler = lock.withLock { socketCloseDetailHandler }
        handler?(environmentID, socketID, code, reason, refusalReason)
    }

    public func shellSummary() -> NativeShellSummaryRecord? {
        guard let counts = try? handle.shellCardsSummary() else {
            return nil
        }
        let globalStatusBuckets = counts.byStatus.map {
            ShellCardStatusBucket(key: $0.key, count: $0.count)
        }
        let environmentBuckets = counts.byEnvironment.map {
            ShellCardStatusBucket(key: $0.key, count: $0.count)
        }
        return Self.buildShellSummaryFromSingleQuery(
            total: counts.total,
            byStatus: globalStatusBuckets,
            byEnvironment: environmentBuckets
        )
    }

    public func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
        let shell = handle.shellCache()
        let query = FfiShellCardPageQuery(
            environmentId: environmentID, kind: nil, status: nil, ownedOnly: false, cursor: nil, limit: limit
        )
        let page = try shell.cardsQueryPage(generation: shell.generation(), class: .required, query: query)
        return page.items.map(Self.mapShellCard)
    }

    public func queryShellCardsPage(
        environmentID: String?,
        rootOnly: Bool,
        limit: UInt32
    ) throws -> NativeShellCardPageResult {
        let target = max(1, Int(limit))
        let summaryRoots: Int? = shellSummary().flatMap { summary in
            if let environmentID, !environmentID.isEmpty {
                return summary.machines.first(where: { $0.machineID == environmentID })?.rootCards.map { Int(clamping: $0) }
            }
            return summary.totalRoots.map { Int(clamping: $0) }
        }
        let shell = handle.shellCache()
        let generation = shell.generation()
        let batchSize: UInt32 = 256
        let maxPages = 64
        var cursor: FfiShellCardCursor?
        var collected: [NativeShellCardRecord] = []
        collected.reserveCapacity(min(target, 256))
        var hasMore = false
        var reachedCursorEnd = false

        for _ in 0..<maxPages {
            let pageLimit: UInt32 = rootOnly
                ? batchSize
                : UInt32(clamping: min(Int(batchSize), max(1, (target + 1) - collected.count)))
            let query = FfiShellCardPageQuery(
                environmentId: environmentID,
                kind: nil,
                status: nil,
                ownedOnly: false,
                cursor: cursor,
                limit: pageLimit
            )
            let page = try shell.cardsQueryPage(generation: generation, class: .required, query: query)
            if page.items.isEmpty {
                reachedCursorEnd = true
                break
            }
            for item in page.items {
                let mapped = Self.mapShellCard(item)
                if rootOnly {
                    guard !mapped.archived, mapped.isVisibleBrowseRoot(inEnvironmentID: environmentID) else {
                        continue
                    }
                }
                if collected.count < target {
                    collected.append(mapped)
                } else {
                    hasMore = true
                    break
                }
            }
            if hasMore {
                break
            }
            guard page.hasMore, let nextCursor = page.nextCursor else {
                reachedCursorEnd = true
                break
            }
            cursor = nextCursor
        }

        if !hasMore && !reachedCursorEnd {
            if let summaryRoots, rootOnly {
                hasMore = summaryRoots > collected.count
            } else {
                hasMore = true
            }
        }
        if !hasMore, rootOnly, let summaryRoots, summaryRoots > collected.count {
            hasMore = true
        }

        let resolvedTotalRoots: Int?
        if rootOnly, let summaryRoots {
            if summaryRoots > collected.count {
                resolvedTotalRoots = summaryRoots
            } else if !hasMore {
                resolvedTotalRoots = max(summaryRoots, collected.count)
            } else {
                resolvedTotalRoots = nil
            }
        } else {
            resolvedTotalRoots = nil
        }

        return NativeShellCardPageResult(
            cards: collected,
            hasMore: hasMore,
            totalRoots: resolvedTotalRoots
        )
    }

    public func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
        let filter = FfiActivityFilter(
            tab: .all, ownedAgentsOnly: false, includeSnoozed: true, includeSettled: false,
            includeArchived: false, environmentId: environmentID
        )
        return try handle.threadSession().listActivityItems(filter: filter, nowMs: Self.nowMs()).map(Self.mapActivityItem)
    }

    public func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
        guard let snap = try? handle.activeMarkdownSnapshotForThread(
            environmentId: environmentID,
            threadId: threadID
        ), !snap.finished else {
            return nil
        }
        return Self.extractMarkdownText(from: snap)
    }

    /// Runs Rust's idempotent one-time legacy SQLite import into `shell-store.sqlite` (passing
    /// `conversationsDbPath` into `FfiLegacyImportSources`) if not already complete.
    /// Returns `true` once import reaches `.complete` or `.importedPendingCleanup`, or `false` if
    /// paused/suspended/interrupted so the caller can retry on the next foreground transition.
    @discardableResult
    func runLegacyShellImportIfNeeded(sources: SQLiteHotShellCatalogMetadataProvider.LegacyImportDescriptor) -> Bool {
        let shell = handle.shellCache()
        do {
            let status = try shell.legacyImportStatus(
                generation: shell.generation(),
                class: .required,
                nowMs: Int64(Self.nowMs())
            )
            if status.phase == .complete || status.phase == .importedPendingCleanup {
                return true
            }
        } catch {
            GoatCoreLog.warning("Legacy shell import status check deferred: \(error)")
            return false
        }
        let ffiSources = sources.makeFfiLegacyImportSources()
        do {
            let report = try shell.legacyImportRun(
                generation: shell.generation(),
                sources: ffiSources,
                nowMs: Int64(Self.nowMs())
            )
            GoatCoreLog.info(
                "Legacy shell import completed phase=\(String(describing: report.phase)) " +
                    "kv=\(report.importedKvEntries) cards=\(report.importedShellCards)"
            )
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
        let ffiKind: FfiOutboxEntryKind = kind == .offlineApproval ? .offlineApproval : .threadMessage
        let request = FfiOutboxEnqueueRequest(
            entryId: entryID, clientRequestId: clientRequestID, environmentId: environmentID,
            scopeId: scopeID, kind: ffiKind, payloadJson: payloadJSON, attachmentPaths: attachmentPaths, tombstoneEpoch: nil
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

    private var pendingOutboxObservation: PendingOutboxObservation?

    var composerOutbox: ComposerOutboxHandle { handle.composerOutbox() }
    var conversationCache: ConversationCache { handle.conversationCache() }
    var shellCache: CacheShellHandle { handle.shellCache() }

    public var publishesPendingOutboxChanges: Bool {
        lock.withLock { pendingOutboxObservation != nil }
    }

    public func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
        let trimmedScope = scopeID.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmedScope.isEmpty {
            // Install before the first snapshot so a concurrent change cannot fall between them.
            try lock.withLock {
                if pendingOutboxObservation == nil {
                    pendingOutboxObservation = try PendingOutboxObservation(handle: composerOutbox)
                }
            }
        }
        return try composerOutbox
            .listOutboxEntries(environmentId: environmentID, scopeId: trimmedScope.isEmpty ? nil : trimmedScope)
            .filter { $0.kind == .threadMessage || $0.kind == .offlineApproval }
            .map(Self.mapOutboxEntry)
    }

    public func ackOutboxDelivered(clientRequestID: String) throws {
        let now = Self.nowMs()
        let trackedEnv = lock.withLock { outboxEnvByClientRequestID.removeValue(forKey: clientRequestID) }
        if (try? handle.composerOutbox().ackDelivered(clientRequestId: clientRequestID, nowMs: now)) != nil {
            return
        }
        guard let envID = trackedEnv else {
            _ = try handle.composerOutbox().ackDelivered(clientRequestId: clientRequestID, nowMs: now)
            return
        }
        let queued = (try? handle.composerOutbox().listOutboxEntries(environmentId: envID, scopeId: nil)) ?? []
        let dispatchGeneration = lock.withLock {
            Self.resolvedOutboxDispatchGeneration(
                environmentID: envID,
                activeSocketID: socketFence.activeSocketByEnv[envID],
                attachmentEpochsBySocket: socketFence.attachmentEpochsBySocket,
                latestEpochByEnv: socketFence.latestAttachmentEpochByEnv
            )
        }
        if queued.first?.clientRequestId == clientRequestID {
            _ = try? handle.composerOutbox().takeReadyForDispatch(
                environmentId: envID,
                socketGeneration: dispatchGeneration,
                nowMs: now,
                maxEntries: 1
            )
            if (try? handle.composerOutbox().ackDelivered(clientRequestId: clientRequestID, nowMs: now)) != nil {
                return
            }
            if let match = queued.first(where: { $0.clientRequestId == clientRequestID }) {
                _ = try? handle.composerOutbox().cancelOutboxEntry(entryId: match.entryId, nowMs: now)
            }
        } else if let match = queued.first(where: { $0.clientRequestId == clientRequestID }) {
            // Avoid flipping unrelated queued entries ahead of this request to `in_flight` (L9-09).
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
        let open = handle.conversationCache().openConnectionCount() + handle.shellCache().openConnectionCount()
        return NativeLifecycleReport(lifecycleGeneration: report?.lifecycleGeneration ?? 0, openConnections: open)
    }

    public func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
        let nowMs = Self.nowMs()
        let report: FfiNativeQuiesceReport
        if deadlineMs == 0 {
            report = try handle.backgroundTimeExpiring(nowMs: nowMs)
        } else {
            report = try handle.quiesceAndClose(deadlineMs: UInt64(deadlineMs), nowMs: nowMs)
        }
        lock.withLock { quiesceCountTotal &+= 1 }
        return NativeQuiesceReport(totalOpenConnectionsAfter: report.totalOpenConnectionsAfter, safeToSuspend: report.safeToSuspend)
    }

    public func willEnterForeground() -> NativeLifecycleReport {
        let report = try? handle.resumeWrites(nowMs: Self.nowMs())
        let open = handle.conversationCache().openConnectionCount() + handle.shellCache().openConnectionCount()
        return NativeLifecycleReport(lifecycleGeneration: report?.lifecycleGeneration ?? 0, openConnections: open)
    }

    public func didBecomeActive() -> NativeLifecycleReport { willEnterForeground() }

    public func trimMemory() -> NativeTrimReport {
        guard let report = try? handle.trimMemory(keepActiveSurface: true) else {
            return NativeTrimReport(freedBytes: 0)
        }
        let trimmedUnits = report.engineScopes
            &+ UInt64(report.evictedSessions)
            &+ UInt64(report.evictedMarkdownSessions)
            &+ UInt64(report.shellStoreClosedReaders)
            &+ (report.conversationsTrimmed ? 1 : 0)
        return NativeTrimReport(
            freedBytes: report.engineScopes,
            trimmedCacheEntries: trimmedUnits,
            reclaimedVolatileBytes: 0
        )
    }
    #else
    public init(conversationsDBPath: String, shellStorePath: String? = nil, penChannel: GoatPenChannel = .release) throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "UniFFINativeClientBridge.init")
    }

    func setParsedInboundFrameHandler(
        _ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ rawJSON: String, _ preParsed: PreParsedJSONObject?) -> Void)?
    ) {
        _ = handler
    }

    @discardableResult
    func runLegacyShellImportIfNeeded(sources: SQLiteHotShellCatalogMetadataProvider.LegacyImportDescriptor) -> Bool {
        _ = sources
        return true
    }
    #endif
}
