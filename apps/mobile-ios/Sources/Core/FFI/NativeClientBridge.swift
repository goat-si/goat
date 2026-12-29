import Foundation

/// Lock-free FFI boundary metrics mirrored from Rust `FfiBoundaryMetrics` (`crates/goat2-client-ffi`).
public struct FfiBoundaryMetricsSnapshot: Sendable, Equatable, Hashable {
    public let rustInternalEventsTotal: UInt64
    public let ffiDrainBatchesTotal: UInt64
    public let ffiDrainItemsTotal: UInt64
    public let ffiDrainBytesTotal: UInt64
    public let ffiWakeSignalsTotal: UInt64
    public let ffiWakeSignalsCoalesced: UInt64
    public let rpcRequestsSentTotal: UInt64
    public let rpcResponsesReceivedTotal: UInt64
    public let quiesceCount: UInt64
    public let activeOpenConnections: UInt64
    public let activeSurface: String

    public init(
        rustInternalEventsTotal: UInt64 = 0,
        ffiDrainBatchesTotal: UInt64 = 0,
        ffiDrainItemsTotal: UInt64 = 0,
        ffiDrainBytesTotal: UInt64 = 0,
        ffiWakeSignalsTotal: UInt64 = 0,
        ffiWakeSignalsCoalesced: UInt64 = 0,
        rpcRequestsSentTotal: UInt64 = 0,
        rpcResponsesReceivedTotal: UInt64 = 0,
        quiesceCount: UInt64 = 0,
        activeOpenConnections: UInt64 = 0,
        activeSurface: String = "workspace"
    ) {
        self.rustInternalEventsTotal = rustInternalEventsTotal
        self.ffiDrainBatchesTotal = ffiDrainBatchesTotal
        self.ffiDrainItemsTotal = ffiDrainItemsTotal
        self.ffiDrainBytesTotal = ffiDrainBytesTotal
        self.ffiWakeSignalsTotal = ffiWakeSignalsTotal
        self.ffiWakeSignalsCoalesced = ffiWakeSignalsCoalesced
        self.rpcRequestsSentTotal = rpcRequestsSentTotal
        self.rpcResponsesReceivedTotal = rpcResponsesReceivedTotal
        self.quiesceCount = quiesceCount
        self.activeOpenConnections = activeOpenConnections
        self.activeSurface = activeSurface
    }
}

public enum NativeClientSurface: Sendable, Equatable, Hashable {
    case workspace
    case thread(environmentID: String, threadID: String)
    case inbox
    case library
    case background
}

public enum NativeClientChange: Sendable, Equatable {
    case workspaceSnapshotChanged(revision: UInt64)
    case threadDeltaAvailable(
        environmentID: String,
        threadID: String,
        revision: UInt64,
        itemID: String = "",
        offsetUTF16: UInt64 = 0,
        text: String = "",
        isFinal: Bool = false
    )
    case inboxSummaryUpdated(needsYouCount: UInt32)
    case outboxChanged(environmentID: String, scopeID: String)
    case rpcResponseReceived(
        environmentID: String,
        requestID: String,
        ok: Bool,
        resultJSON: String?,
        errorCode: String?,
        errorMessage: String?
    )
    case socketStateChanged(environmentID: String, socketID: String, state: String, detail: String?)
    case hostFrameText(environmentID: String, text: String)
    case unknown(kind: String)
}

public struct NativeChangeBatch: Sendable, Equatable {
    public let changes: [NativeClientChange]
    public let hasMore: Bool
    public let approxBytes: UInt64

    public init(changes: [NativeClientChange], hasMore: Bool, approxBytes: UInt64 = 0) {
        self.changes = changes
        self.hasMore = hasMore
        self.approxBytes = approxBytes
    }
}

public struct NativeQuiesceReport: Sendable, Equatable {
    public let totalOpenConnectionsAfter: UInt32
    public let safeToSuspend: Bool

    public init(totalOpenConnectionsAfter: UInt32, safeToSuspend: Bool) {
        self.totalOpenConnectionsAfter = totalOpenConnectionsAfter
        self.safeToSuspend = safeToSuspend
    }
}

public struct NativeLifecycleReport: Sendable, Equatable {
    public let lifecycleGeneration: UInt64
    public let openConnections: UInt32

    public init(lifecycleGeneration: UInt64, openConnections: UInt32) {
        self.lifecycleGeneration = lifecycleGeneration
        self.openConnections = openConnections
    }
}

public struct NativeTrimReport: Sendable, Equatable {
    public let freedBytes: UInt64
    public let trimmedCacheEntries: UInt64
    public let reclaimedVolatileBytes: UInt64

    public init(
        freedBytes: UInt64,
        trimmedCacheEntries: UInt64 = 0,
        reclaimedVolatileBytes: UInt64 = 0
    ) {
        self.freedBytes = freedBytes
        self.trimmedCacheEntries = trimmedCacheEntries
        self.reclaimedVolatileBytes = reclaimedVolatileBytes
    }

    public var totalReclaimedBytes: UInt64 {
        max(freedBytes, reclaimedVolatileBytes)
    }
}

public struct PenOpenSocketRequest: Sendable, Equatable {
    public let socketID: String
    public let generation: UInt64
    public let nodeID: String
    public let remoteNoisePubB64: String
    public let localNoiseKeyB64: String
    public let localSignKeyB64: String
    public let relays: [String]
    public let fallbackRelays: [String]
    public let direct: [String]
    public let service: String
    public let wsPath: String
    public let timeoutMs: UInt32

    public init(
        socketID: String,
        generation: UInt64 = 1,
        nodeID: String,
        remoteNoisePubB64: String,
        localNoiseKeyB64: String,
        localSignKeyB64: String = "",
        relays: [String],
        fallbackRelays: [String] = [],
        direct: [String] = [],
        service: String = "goat2",
        wsPath: String = "/ws",
        timeoutMs: UInt32 = 15_000
    ) {
        self.socketID = socketID
        self.generation = generation
        self.nodeID = nodeID
        self.remoteNoisePubB64 = remoteNoisePubB64
        self.localNoiseKeyB64 = localNoiseKeyB64
        self.localSignKeyB64 = localSignKeyB64
        self.relays = relays
        self.fallbackRelays = fallbackRelays
        self.direct = direct
        self.service = service
        self.wsPath = wsPath
        self.timeoutMs = timeoutMs
    }
}

public struct PenPhoneIdentityRecord: Sendable, Equatable {
    public let noiseKeyB64: String
    public let noisePubB64: String
    public let signPubB64: String

    public init(noiseKeyB64: String, noisePubB64: String, signPubB64: String) {
        self.noiseKeyB64 = noiseKeyB64
        self.noisePubB64 = noisePubB64
        self.signPubB64 = signPubB64
    }
}

public struct PenPairingDialRequest: Sendable, Equatable {
    public let nodeID: String
    public let remoteNoisePubB64: String
    public let secretB64: String
    public let localNoiseKeyB64: String
    public let relays: [String]
    public let direct: [String]
    public let service: String
    public let timeoutMs: UInt32

    public init(
        nodeID: String,
        remoteNoisePubB64: String,
        secretB64: String,
        localNoiseKeyB64: String,
        relays: [String],
        direct: [String],
        service: String = "goat2",
        timeoutMs: UInt32 = 20_000
    ) {
        self.nodeID = nodeID
        self.remoteNoisePubB64 = remoteNoisePubB64
        self.secretB64 = secretB64
        self.localNoiseKeyB64 = localNoiseKeyB64
        self.relays = relays
        self.direct = direct
        self.service = service
        self.timeoutMs = timeoutMs
    }
}

public struct PenPairingOpenedRecord: Sendable, Equatable {
    public let handleID: String
    public let sasCode: String
    public let peerAddress: String?
    /// The 32 bytes behind the six digits. The proof of the approval key is made over them.
    public let sasB64: String?

    public init(handleID: String, sasCode: String, peerAddress: String? = nil, sasB64: String? = nil) {
        self.handleID = handleID
        self.sasCode = sasCode
        self.peerAddress = peerAddress
        self.sasB64 = sasB64
    }
}

public struct PenPairingHttpResponse: Sendable, Equatable {
    public let status: UInt16
    public let bodyText: String

    public init(status: UInt16, bodyText: String) {
        self.status = status
        self.bodyText = bodyText
    }
}

public struct NativeShellCardRecord: Sendable, Equatable {
    public let environmentID: String
    public let threadID: String
    public let title: String
    public let projectName: String
    public let previewText: String
    public let status: String
    public let running: Bool
    public let needsYou: Bool
    public let archived: Bool
    public let pinned: Bool
    public let ownedAgent: Bool
    public let unreadCount: Int
    public let updatedAtMs: Int64
    public let botSession: Bool?
    public let botID: String?
    public let botWorkKind: String?
    public let launchedBy: String?, launchedByVia: String?, launchedByEnvironmentID: String?
    public let lineageParentThreadID: String?
    public let lineageRelationship: String?
    public let sideChatOfThreadID: String?
    /// Who started the thread and what it started, with machines named as the host names them.
    var fold: LiveThreadCardFoldMetadata?, externalJobID: String?, place: ThreadPlace?

    public init(
        environmentID: String,
        threadID: String,
        title: String,
        projectName: String,
        previewText: String,
        status: String,
        running: Bool,
        needsYou: Bool,
        archived: Bool,
        pinned: Bool,
        ownedAgent: Bool,
        unreadCount: Int,
        updatedAtMs: Int64,
        botSession: Bool? = nil,
        botID: String? = nil,
        botWorkKind: String? = nil,
        launchedBy: String? = nil,
        launchedByVia: String? = nil,
        launchedByEnvironmentID: String? = nil,
        lineageParentThreadID: String? = nil,
        lineageRelationship: String? = nil,
        sideChatOfThreadID: String? = nil
    ) {
        self.environmentID = environmentID
        self.threadID = threadID
        self.title = title
        self.projectName = projectName
        self.previewText = previewText
        self.status = status
        self.running = running
        self.needsYou = needsYou
        self.archived = archived
        self.pinned = pinned
        self.ownedAgent = ownedAgent
        self.unreadCount = unreadCount
        self.updatedAtMs = updatedAtMs
        self.botSession = botSession
        self.botID = botID
        self.botWorkKind = botWorkKind
        self.launchedBy = launchedBy
        self.launchedByVia = launchedByVia
        self.launchedByEnvironmentID = launchedByEnvironmentID
        self.lineageParentThreadID = lineageParentThreadID
        self.lineageRelationship = lineageRelationship
        self.sideChatOfThreadID = sideChatOfThreadID
    }
}

public extension NativeShellCardRecord {
    var isHiddenLineageChild: Bool {
        ThreadSummary.isHiddenLineageChild(
            sideChatOfThreadID: sideChatOfThreadID,
            lineageRelationship: lineageRelationship,
            botWorkKind: botWorkKind
        )
    }

    var isFoldedLaunchedChild: Bool {
        ThreadSummary.isFoldedLaunchedChild(
            isPinned: pinned,
            launchedBy: launchedBy,
            launchedByVia: launchedByVia,
            launchedByEnvironmentID: launchedByEnvironmentID,
            sideChatOfThreadID: sideChatOfThreadID,
            lineageRelationship: lineageRelationship,
            botWorkKind: botWorkKind
        )
    }

    var isTopLevelRoot: Bool {
        !isHiddenLineageChild && !isFoldedLaunchedChild
    }

    func isVisibleBrowseRoot(inEnvironmentID environmentID: String?) -> Bool {
        if isTopLevelRoot {
            return true
        }
        guard let environmentID, !environmentID.isEmpty,
              isFoldedLaunchedChild,
              let launcherEnv = launchedByEnvironmentID, !launcherEnv.isEmpty else {
            return false
        }
        return launcherEnv != environmentID
    }
}

public struct NativeShellCardPageResult: Sendable, Equatable {
    public let cards: [NativeShellCardRecord]
    public let hasMore: Bool
    public let totalRoots: Int?

    public init(cards: [NativeShellCardRecord], hasMore: Bool, totalRoots: Int? = nil) {
        self.cards = cards
        self.hasMore = hasMore
        self.totalRoots = totalRoots
    }
}

public struct NativeActivityItemRecord: Sendable, Equatable {
    public let id: String
    public let environmentID: String
    public let threadID: String
    public let title: String
    public let summary: String
    public let bucket: String
    public let reason: String?
    public let unread: Bool
    public let snoozedUntilMs: Int64?
    public let updatedAtMs: Int64

    public init(
        id: String,
        environmentID: String,
        threadID: String,
        title: String,
        summary: String,
        bucket: String,
        reason: String?,
        unread: Bool,
        snoozedUntilMs: Int64?,
        updatedAtMs: Int64
    ) {
        self.id = id
        self.environmentID = environmentID
        self.threadID = threadID
        self.title = title
        self.summary = summary
        self.bucket = bucket
        self.reason = reason
        self.unread = unread
        self.snoozedUntilMs = snoozedUntilMs
        self.updatedAtMs = updatedAtMs
    }
}

public struct NativeShellMachineCountRecord: Sendable, Equatable {
    public let machineID: String
    public let totalCards: UInt64
    public let archivedCards: UInt64
    public let runningCards: UInt64
    public let needsYouCards: UInt64
    public let latestUpdatedAtMs: Int64?
    public let rootCards: UInt64?

    public init(
        machineID: String,
        totalCards: UInt64,
        archivedCards: UInt64,
        runningCards: UInt64,
        needsYouCards: UInt64,
        latestUpdatedAtMs: Int64? = nil,
        rootCards: UInt64? = nil
    ) {
        self.machineID = machineID
        self.totalCards = totalCards
        self.archivedCards = archivedCards
        self.runningCards = runningCards
        self.needsYouCards = needsYouCards
        self.latestUpdatedAtMs = latestUpdatedAtMs
        self.rootCards = rootCards
    }
}

public struct NativeShellSummaryRecord: Sendable, Equatable {
    public let totalCards: UInt64
    public let archivedCards: UInt64
    public let totalRunning: UInt64
    public let totalNeedsYou: UInt64
    public let machines: [NativeShellMachineCountRecord]
    public let totalRoots: UInt64?

    public init(
        totalCards: UInt64 = 0,
        archivedCards: UInt64 = 0,
        totalRunning: UInt64 = 0,
        totalNeedsYou: UInt64 = 0,
        machines: [NativeShellMachineCountRecord] = [],
        totalRoots: UInt64? = nil
    ) {
        self.totalCards = totalCards
        self.archivedCards = archivedCards
        self.totalRunning = totalRunning
        self.totalNeedsYou = totalNeedsYou
        self.machines = machines
        self.totalRoots = totalRoots
    }
}

public enum NativeOutboxKind: String, Sendable, Equatable {
    case threadMessage
    case offlineApproval
}

public struct NativeOutboxEntryRecord: Sendable, Equatable {
    public let entryID: String
    public let clientRequestID: String
    public let environmentID: String
    public let scopeID: String
    public let kind: NativeOutboxKind
    public let payloadJSON: String
    public let status: String
    public let lastError: String?
    public let createdAtMs: UInt64
    public let attachmentPathCount: Int

    public init(
        entryID: String,
        clientRequestID: String,
        environmentID: String,
        scopeID: String,
        kind: NativeOutboxKind,
        payloadJSON: String,
        status: String,
        lastError: String? = nil,
        createdAtMs: UInt64 = 0,
        attachmentPathCount: Int = 0
    ) {
        self.entryID = entryID
        self.clientRequestID = clientRequestID
        self.environmentID = environmentID
        self.scopeID = scopeID
        self.kind = kind
        self.payloadJSON = payloadJSON
        self.status = status
        self.lastError = lastError
        self.createdAtMs = createdAtMs
        self.attachmentPathCount = attachmentPathCount
    }
}

/// Pure-Swift `Sendable` seam over M1-INT `NativeClientHandle` + `PenPairingService`.
/// Implemented by `UniFFINativeClientBridge` when `GoatClientCore` is linked, and by fakes in unit tests.
public protocol NativeClientBridgeProtocol: AnyObject, Sendable {
    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64
    func unsubscribeWake(token: UInt64)
    func drainChanges(maxItems: UInt32) -> NativeChangeBatch
    func setActiveSurface(_ surface: NativeClientSurface)
    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot

    // Transport & RPC
    func canonicalMethodName(_ method: String) -> String
    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws
    func observedSocketOpenPath(environmentID: String) -> String?
    func closeManagedSocket(socketID: String, reason: String)
    func sendRawText(socketID: String, text: String) throws
    func sendRpcRequest(
        socketID: String,
        environmentID: String,
        method: String,
        paramsJSON: String,
        clientRequestID: String?,
        timeoutMs: UInt64?
    ) throws -> String
    func cancelRpcRequest(requestID: String)
    func subscribeTopic(
        socketID: String,
        environmentID: String,
        topic: String,
        paramsJSON: String?,
        cursor: String?
    ) throws

    // Pen Pairing
    func newPhoneIdentity() throws -> PenPhoneIdentityRecord
    func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord
    func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord
    func pairHttp(
        handleID: String,
        method: String,
        path: String,
        bodyText: String?,
        timeoutMs: UInt32
    ) throws -> PenPairingHttpResponse
    func pairClose(handleID: String)

    // Hot Shell, Activity Inbox, Thread Streaming & Send-First Outbox
    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord]
    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord]
    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String?
    func enqueueOutbox(
        entryID: String,
        clientRequestID: String,
        environmentID: String,
        scopeID: String,
        kind: NativeOutboxKind,
        payloadJSON: String,
        attachmentPaths: [String]
    ) throws -> NativeOutboxEntryRecord
    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord]
    /// True while native wake events already publish pending creation changes for this bridge.
    var publishesPendingOutboxChanges: Bool { get }
    func ackOutboxDelivered(clientRequestID: String) throws
    func cancelOutbox(entryID: String) throws -> Bool
    func retryOutbox(entryID: String) throws -> Bool

    // Dual-SQLite 0xdead10cc Lifecycle
    func pauseWrites() -> NativeLifecycleReport
    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport
    func willEnterForeground() -> NativeLifecycleReport
    func didBecomeActive() -> NativeLifecycleReport
    func trimMemory() -> NativeTrimReport

    // Optional real-hub extensions (default implementations keep existing test doubles compiling)
    func compiledRelays() -> [String]
    func shellSummary() -> NativeShellSummaryRecord?
    func queryShellCardsPage(environmentID: String?, rootOnly: Bool, limit: UInt32) throws -> NativeShellCardPageResult
    func setInboundFrameHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ rawJSON: String) -> Void)?)
    func setSocketCloseDetailHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ code: UInt16, _ reason: String, _ refusalReason: String?) -> Void)?)
    func penHttpUpload(
        request: PenHttpUploadRequest,
        progress: @escaping @Sendable (_ bytesSent: UInt64, _ totalBytes: UInt64) -> Void
    ) async throws -> PenHttpUploadResponse
    func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse
    func penHttpUploadBytes(request: PenHttpRequest, body: Data) async throws -> PenHttpUploadResponse
    func penHttpFetchData(request: PenHttpRequest, maxBytes: UInt64) async throws -> PenHttpBinaryResponse
    func registerPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        platform: String,
        pushToken: String,
        environment: String,
        entitlement: String,
        timeoutMs: UInt64
    ) throws
    func unregisterPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
        timeoutMs: UInt64
    ) throws
    func syncSupervisorHomeHost(_ environmentID: String?)
    func syncSupervisorFocusHost(_ environmentID: String?, nowMs: UInt64)
    func syncSupervisorDisconnectHost(_ environmentID: String)
    func syncSupervisorTick(nowMs: UInt64)
}

public extension NativeClientBridgeProtocol {
    var publishesPendingOutboxChanges: Bool { false }
    func cancelRpcRequest(requestID: String) {}
    func compiledRelays() -> [String] { PairingLinkParser.defaultPenRelays }
    func shellSummary() -> NativeShellSummaryRecord? { nil }
    func syncSupervisorHomeHost(_ environmentID: String?) {}
    func syncSupervisorFocusHost(_ environmentID: String?, nowMs: UInt64) {}
    func syncSupervisorDisconnectHost(_ environmentID: String) {}
    func syncSupervisorTick(nowMs: UInt64) {}
    func queryShellCardsPage(environmentID: String?, rootOnly: Bool, limit: UInt32) throws -> NativeShellCardPageResult {
        let target = max(1, Int(limit))
        let fetchLimit = rootOnly ? UInt32(clamping: max(min(target, 1_000_000) * 4, 200)) : UInt32(clamping: target)
        let rawCards = try queryShellCards(environmentID: environmentID, limit: fetchLimit)
        let summaryRoots: Int? = shellSummary().flatMap { summary in
            if let environmentID, !environmentID.isEmpty {
                return summary.machines.first(where: { $0.machineID == environmentID })?.rootCards.map { Int(clamping: $0) }
            }
            return summary.totalRoots.map { Int(clamping: $0) }
        }
        guard rootOnly else {
            let sliced = Array(rawCards.prefix(target))
            return NativeShellCardPageResult(
                cards: sliced,
                hasMore: rawCards.count > sliced.count,
                totalRoots: nil
            )
        }
        let visibleRoots = rawCards.filter { card in
            !card.archived && card.isVisibleBrowseRoot(inEnvironmentID: environmentID)
        }
        let sliced = Array(visibleRoots.prefix(target))
        let hasMoreFromSummary = summaryRoots.map { $0 > sliced.count } ?? false
        let hasMore = visibleRoots.count > sliced.count || hasMoreFromSummary
        let resolvedTotalRoots: Int?
        if let summaryRoots {
            if summaryRoots > sliced.count {
                resolvedTotalRoots = summaryRoots
            } else if !hasMore {
                resolvedTotalRoots = max(summaryRoots, sliced.count)
            } else {
                resolvedTotalRoots = nil
            }
        } else {
            resolvedTotalRoots = nil
        }
        return NativeShellCardPageResult(
            cards: sliced,
            hasMore: hasMore,
            totalRoots: resolvedTotalRoots
        )
    }
    func setInboundFrameHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ rawJSON: String) -> Void)?) {}
    func setSocketCloseDetailHandler(_ handler: (@Sendable (_ environmentID: String, _ socketID: String, _ code: UInt16, _ reason: String, _ refusalReason: String?) -> Void)?) {}
    func penHttpUpload(
        request: PenHttpUploadRequest,
        progress: @escaping @Sendable (_ bytesSent: UInt64, _ totalBytes: UInt64) -> Void
    ) async throws -> PenHttpUploadResponse {
        throw GoatCoreError.coreBindingNotAttached(operation: "penHttpUpload")
    }
    func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse {
        throw GoatCoreError.coreBindingNotAttached(operation: "penHttpRequest")
    }
    func penHttpUploadBytes(request: PenHttpRequest, body: Data) async throws -> PenHttpUploadResponse {
        throw GoatCoreError.coreBindingNotAttached(operation: "penHttpUploadBytes")
    }
    func penHttpFetchData(request: PenHttpRequest, maxBytes: UInt64) async throws -> PenHttpBinaryResponse {
        throw GoatCoreError.coreBindingNotAttached(operation: "penHttpFetchData")
    }
    func registerPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        platform: String,
        pushToken: String,
        environment: String,
        entitlement: String,
        timeoutMs: UInt64
    ) throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "registerPushDevice")
    }
    func unregisterPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
        timeoutMs: UInt64
    ) throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "unregisterPushDevice")
    }
}

/// Bridges `NativeClientBridgeProtocol` to `SerialSuspensionCoordinator` for dual-SQLite `0xdead10cc` quiesce.
/// Fails closed: if quiesce throws or reports `!safeToSuspend`, `openConnectionCount` remains `>= 1`.
public final class NativeClientSuspensionParticipant: SuspensionQuiesceParticipant, @unchecked Sendable {
    private let bridge: any NativeClientBridgeProtocol
    private let lock = NSLock()
    private var lastOpenConnections: Int = 0
    private var activeSurfaceBeforeBackground: NativeClientSurface = .workspace
    private var backgroundStateChangedHandler: (@Sendable (Bool) -> Void)?

    public init(bridge: any NativeClientBridgeProtocol) {
        self.bridge = bridge
    }

    func setBackgroundStateChangedHandler(_ handler: (@Sendable (Bool) -> Void)?) {
        lock.withLock { backgroundStateChangedHandler = handler }
    }

    public func recordForegroundSurface(_ surface: NativeClientSurface) {
        guard surface != .background else { return }
        lock.withLock {
            activeSurfaceBeforeBackground = surface
        }
    }

    public var openConnectionCount: Int {
        lock.withLock { lastOpenConnections }
    }

    public func pauseWrites() {
        let report = bridge.pauseWrites()
        lock.withLock {
            lastOpenConnections = Int(report.openConnections)
        }
    }

    public func quiesceAndClose(generation: UInt64, deadlineMs: Int) {
        bridge.setActiveSurface(.background)
        let bgHandler = lock.withLock { backgroundStateChangedHandler }
        bgHandler?(true)
        let clampedMs = UInt32(max(0, deadlineMs))
        do {
            let report = try bridge.quiesceAndClose(generation: generation, deadlineMs: clampedMs)
            lock.withLock {
                if report.safeToSuspend {
                    lastOpenConnections = Int(report.totalOpenConnectionsAfter)
                } else {
                    lastOpenConnections = max(1, Int(report.totalOpenConnectionsAfter))
                }
            }
        } catch {
            // Fail closed on quiesce failure so the coordinator never falsely reports quiescent.
            lock.withLock {
                lastOpenConnections = max(1, lastOpenConnections)
            }
        }
    }

    public func willEnterForeground() {
        let report = bridge.willEnterForeground()
        let bgHandler = lock.withLock { () -> (@Sendable (Bool) -> Void)? in
            lastOpenConnections = Int(report.openConnections)
            return backgroundStateChangedHandler
        }
        bgHandler?(false)
    }

    public func didBecomeActive() {
        let report = bridge.didBecomeActive()
        let (restoredSurface, bgHandler) = lock.withLock { () -> (NativeClientSurface, (@Sendable (Bool) -> Void)?) in
            lastOpenConnections = Int(report.openConnections)
            return (activeSurfaceBeforeBackground, backgroundStateChangedHandler)
        }
        bgHandler?(false)
        bridge.setActiveSurface(restoredSurface)
    }
}

public extension NativeClientBridgeProtocol {
    func observedSocketOpenPath(environmentID: String) -> String? { nil }
}
