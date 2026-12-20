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

    /// Priority lane for inbound Pen WebSocket frames so latency-critical RPC responses
    /// (`read_page`, `artifact_list`, `memory_list_files`, `list_bots`, `error`), `phone_hello`,
    /// `memory_status`, and live thread stream events NEVER queue behind initial multi-host
    /// `card_changed` bursts on the 2-thread `"goat-pen-rs"` Tokio runtime.
    enum InboundFrameLane: Equatable, Sendable {
        case ping
        case urgent
        case bulk
    }

    /// Zero-`JSONSerialization` depth-1 JSON top-level envelope scanner running on the Pen Tokio
    /// callback thread to route inbound JSON text into `.ping`, `.urgent`, or `.bulk` in microseconds
    /// without misreading nested `"type"`/`"reqId"` fields or truncating past 1 KiB.
    enum InboundFrameLaneClassifier {
        private static let urgentFrameTypes: Set<String> = [
            "phone_hello",
            "command_result",
            "page",
            "error",
            "memory_status",
            "thread_event",
            "thread_event_batch",
            "thread_reset",
            "thread_caught_up",
            "item_started",
            "text_append",
            "thread_status",
            "run.started",
            "item.completed",
            "run.finished",
            "outbox_ack",
            "artifact_updated",
            "artifact_changed",
            "phone_alert",
            "notification_dismissed",
            "temporary_web_session_alert",
            "thread_find_matches",
            "vcs_commits",
            "vcs_diff",
            "vcs_patch",
            "vcs_diff_file_contents",
            "checkpoint_restore",
            "checkpoint_redo",
            "card_page",
            "git_action_progress",
            "settings",
            "host_status",
            "phones",
            "terminal_output",
            "terminal_state",
            "preview_frame",
            "live_view_control_changed",
            "computer_use_state",
        ]

        /// Authoritative bulk stream frame types that NEVER carry a top-level RPC `reqId` and must
        /// stay serialized on `bulkQueue` (preserving `cards_reset` -> `card_changed` -> `bot_changed`
        /// -> `cards_caught_up` and multi-part `inbox` part-index ordering).
        private static let bulkFrameTypes: Set<String> = [
            "card_changed",
            "cards_changed",
            "cards_reset",
            "card_removed",
            "bot_changed",
            "bot_removed",
            "bot_upsert",
            "bot_delete",
            "bot_profiles",
            "bot_work_changed",
            "proactive_changed",
            "cards_caught_up",
            "inbox",
            "projects",
            "providers",
            "fleet",
            "fleet_summary",
            "fleet_delta",
        ]

        static func classify(rawJSON: String) -> InboundFrameLane {
            let envelope = scanTopLevelEnvelope(from: rawJSON)
            if let frameType = envelope.type {
                if frameType == "ping" {
                    return .ping
                }
                if urgentFrameTypes.contains(frameType) {
                    return .urgent
                }
                if bulkFrameTypes.contains(frameType) {
                    return .bulk
                }
            }
            if envelope.hasReqID {
                return .urgent
            }
            return .bulk
        }

        /// Depth-aware JSON top-level key scanner: tracks `{`/`}`/`[`/`]` nesting and string escapes
        /// across the entire frame so nested `"type"` or `"reqId"` inside card titles, excerpts, or
        /// inbox decision bodies can NEVER misclassify a frame.
        static func scanTopLevelEnvelope(from rawJSON: String) -> (type: String?, hasReqID: Bool) {
            var copy = rawJSON
            return copy.withUTF8 { bytes -> (type: String?, hasReqID: Bool) in
                let count = bytes.count
                var i = 0
                while i < count && isWhitespace(bytes[i]) { i += 1 }
                guard i < count, bytes[i] == 0x7B else { return (nil, false) } // '{'
                i += 1
                var topLevelType: String?
                var hasReqID = false

                while i < count {
                    while i < count && (isWhitespace(bytes[i]) || bytes[i] == 0x2C) { i += 1 } // whitespace / ','
                    if i >= count || bytes[i] == 0x7D { break } // '}'
                    guard bytes[i] == 0x22 else { return (topLevelType, hasReqID) } // '"'
                    guard let (key, afterKey) = readSimpleString(bytes, from: i) else {
                        return (topLevelType, hasReqID)
                    }
                    i = afterKey
                    while i < count && isWhitespace(bytes[i]) { i += 1 }
                    guard i < count, bytes[i] == 0x3A else { return (topLevelType, hasReqID) } // ':'
                    i += 1
                    while i < count && isWhitespace(bytes[i]) { i += 1 }
                    guard i < count else { break }

                    if key == "type" && topLevelType == nil {
                        if bytes[i] == 0x22, let (val, afterVal) = readSimpleString(bytes, from: i) {
                            topLevelType = val
                            i = afterVal
                            if val == "ping" || urgentFrameTypes.contains(val) || bulkFrameTypes.contains(val) {
                                return (topLevelType, hasReqID)
                            }
                            continue
                        }
                    } else if key == "reqId" && !hasReqID {
                        if bytes[i] == 0x22, let (val, afterVal) = readSimpleString(bytes, from: i) {
                            if !val.isEmpty { hasReqID = true }
                            i = afterVal
                            if topLevelType != nil && hasReqID {
                                return (topLevelType, hasReqID)
                            }
                            continue
                        }
                    }
                    guard let afterValue = skipJSONValue(bytes, from: i) else {
                        return (topLevelType, hasReqID)
                    }
                    i = afterValue
                }
                return (topLevelType, hasReqID)
            }
        }

        private static func readSimpleString(
            _ bytes: UnsafeBufferPointer<UInt8>,
            from quoteIndex: Int
        ) -> (String, Int)? {
            let count = bytes.count
            guard quoteIndex < count, bytes[quoteIndex] == 0x22 else { return nil }
            var i = quoteIndex + 1
            var hasEscape = false
            while i < count {
                let b = bytes[i]
                if b == 0x5C { // '\\'
                    hasEscape = true
                    i += 2
                    continue
                }
                if b == 0x22 { // '"'
                    if !hasEscape {
                        let value = String(decoding: bytes[(quoteIndex + 1)..<i], as: UTF8.self)
                        return (value, i + 1)
                    }
                    // Escaped string (rare for keys/type/reqId): decode via JSONSerialization fragment fallback.
                    let slice = Data(bytes[quoteIndex...i])
                    let decoded = (try? JSONSerialization.jsonObject(with: slice, options: .fragmentsAllowed)) as? String
                    return (decoded ?? "", i + 1)
                }
                i += 1
            }
            return nil
        }

        private static func skipJSONValue(_ bytes: UnsafeBufferPointer<UInt8>, from start: Int) -> Int? {
            let count = bytes.count
            guard start < count else { return nil }
            let first = bytes[start]
            if first == 0x22 { // string
                var i = start + 1
                while i < count {
                    let b = bytes[i]
                    if b == 0x5C { i += 2; continue }
                    if b == 0x22 { return i + 1 }
                    i += 1
                }
                return nil
            }
            if first == 0x7B || first == 0x5B { // '{' or '['
                var depth = 1
                var i = start + 1
                var inString = false
                while i < count && depth > 0 {
                    let b = bytes[i]
                    if inString {
                        if b == 0x5C { i += 2; continue }
                        if b == 0x22 { inString = false }
                    } else {
                        if b == 0x22 {
                            inString = true
                        } else if b == 0x7B || b == 0x5B {
                            depth += 1
                        } else if b == 0x7D || b == 0x5D {
                            depth -= 1
                        }
                    }
                    i += 1
                }
                return depth == 0 ? i : nil
            }
            // Primitive (number, true, false, null)
            var i = start
            while i < count {
                let b = bytes[i]
                if b == 0x2C || b == 0x7D || b == 0x5D || isWhitespace(b) {
                    return i
                }
                i += 1
            }
            return i
        }

        private static func isWhitespace(_ b: UInt8) -> Bool {
            b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D
        }
    }

    /// Epoch-fenced socket lifecycle tracker preventing closed/replaced sockets from ingesting
    /// offloaded frames, preventing `drainChanges` from resurrecting closed sockets, and keeping
    /// `closedSocketOrder` exact across A->B->A socket ID reuse.
    struct SocketFenceTracker: Sendable {
        var attachmentEpochsBySocket: [String: UInt64] = [:]
        var latestAttachmentEpochByEnv: [String: UInt64] = [:]
        var activeSocketByEnv: [String: String] = [:]
        var closedSocketIDs: Set<String> = []
        var closedSocketOrder: [String] = []
        let maxTrackedClosedSockets: Int

        init(maxTrackedClosedSockets: Int = 256) {
            self.maxTrackedClosedSockets = max(1, maxTrackedClosedSockets)
        }

        mutating func recordOpen(environmentID: String, socketID: String, epoch: UInt64, allowReopenFromClosed: Bool) {
            if !allowReopenFromClosed && closedSocketIDs.contains(socketID) {
                return
            }
            let currentLatest = latestAttachmentEpochByEnv[environmentID] ?? 0
            guard epoch >= currentLatest else { return }
            if closedSocketIDs.remove(socketID) != nil {
                closedSocketOrder.removeAll { $0 == socketID }
            }
            attachmentEpochsBySocket[socketID] = epoch
            latestAttachmentEpochByEnv[environmentID] = epoch
            activeSocketByEnv[environmentID] = socketID
        }

        mutating func markClosed(environmentID: String?, socketID: String) {
            attachmentEpochsBySocket.removeValue(forKey: socketID)
            if let environmentID {
                if activeSocketByEnv[environmentID] == socketID {
                    activeSocketByEnv.removeValue(forKey: environmentID)
                }
            } else {
                for (env, active) in activeSocketByEnv where active == socketID {
                    activeSocketByEnv.removeValue(forKey: env)
                }
            }
            if closedSocketIDs.insert(socketID).inserted {
                closedSocketOrder.append(socketID)
                if closedSocketOrder.count > maxTrackedClosedSockets {
                    let evicted = closedSocketOrder.removeFirst()
                    closedSocketIDs.remove(evicted)
                }
            }
        }

        func isStale(environmentID: String, socketID: String, epoch: UInt64) -> Bool {
            if closedSocketIDs.contains(socketID) { return true }
            if let active = activeSocketByEnv[environmentID], active != socketID {
                return true
            }
            if epoch > 0 {
                if let currentEpoch = attachmentEpochsBySocket[socketID], currentEpoch != epoch {
                    return true
                }
                if let latestEnvEpoch = latestAttachmentEpochByEnv[environmentID], epoch < latestEnvEpoch {
                    return true
                }
            }
            return false
        }
    }

    /// Dual-lane asynchronous inbound frame dispatcher moving JSON parsing, Rust `ingestRawFrame`,
    /// and Swift frame projection completely OFF the 2-thread `"goat-pen-rs"` Tokio runtime.
    final class InboundFrameDispatcher: @unchecked Sendable {
        let urgentQueue: DispatchQueue
        let bulkQueue: DispatchQueue

        init(labelPrefix: String = "si.goat.native.bridge.inbound") {
            self.urgentQueue = DispatchQueue(label: "\(labelPrefix).urgent", qos: .userInitiated)
            self.bulkQueue = DispatchQueue(label: "\(labelPrefix).bulk", qos: .utility)
        }

        func enqueue(lane: InboundFrameLane, work: @escaping @Sendable () -> Void) {
            switch lane {
            case .ping, .urgent:
                urgentQueue.async(execute: work)
            case .bulk:
                bulkQueue.async(execute: work)
            }
        }

        func waitUntilIdle() async {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                urgentQueue.async {
                    self.bulkQueue.async {
                        cont.resume()
                    }
                }
            }
        }
    }

    #if canImport(GoatClientCore)
    private final class WakeListenerAdapter: NativeClientWakeListener, @unchecked Sendable {
        private let onWake: @Sendable () -> Void
        init(onWake: @escaping @Sendable () -> Void) { self.onWake = onWake }
        func onNativeChangesAvailable(signal: FfiNativeWakeSignal) throws { onWake() }
    }

    private final class ManagedPenSocketListener: PenSocketListener, @unchecked Sendable {
        private let environmentID: String
        private weak var bridge: UniFFINativeClientBridge?
        private let lock = NSLock()
        private var attachmentEpoch: UInt64 = 0

        init(environmentID: String, bridge: UniFFINativeClientBridge) {
            self.environmentID = environmentID
            self.bridge = bridge
        }

        func onOpen(socketId: String, generation: UInt64, path: PenPathKind) throws {
            guard let bridge else { return }
            let now = UniFFINativeClientBridge.nowMs()
            do {
                let outcome = try bridge.handle.attachSocket(
                    environmentId: environmentID,
                    socketId: socketId,
                    nowMs: now
                )
                lock.withLock { attachmentEpoch = outcome.attachmentEpoch }
                bridge.recordAttachmentEpoch(environmentID: environmentID, socketID: socketId, epoch: outcome.attachmentEpoch)
                GoatCoreLog.info("Pen socket opened env=\(environmentID) socketId=\(socketId) epoch=\(outcome.attachmentEpoch) path=\(path)")
            } catch {
                GoatCoreLog.error("Pen socket onOpen attach failed env=\(environmentID) socketId=\(socketId): \(error)")
            }
        }

        func onTextFrame(socketId: String, generation: UInt64, text: String) throws {
            handleFrame(socketId: socketId, text: text)
        }

        func onBinaryFrame(socketId: String, generation: UInt64, data: Data) throws {
            guard let text = String(data: data, encoding: .utf8), !text.isEmpty else { return }
            handleFrame(socketId: socketId, text: text)
        }

        func onClose(event: PenCloseEvent) throws {
            guard let bridge else { return }
            let epoch = lock.withLock { attachmentEpoch }
            GoatCoreLog.warning(
                "Pen socket closed env=\(environmentID) socketId=\(event.socketId) code=\(event.code) " +
                    "clean=\(event.clean) refusalReason=\(event.refusalReason ?? "none") reason=\(event.reason)"
            )
            bridge.notifySocketCloseDetail(
                environmentID: environmentID,
                socketID: event.socketId,
                code: event.code,
                reason: event.reason,
                refusalReason: event.refusalReason
            )
            bridge.clearAttachmentEpoch(environmentID: environmentID, socketID: event.socketId)
            bridge.ffiLifecycleLock.withLock {
                _ = try? bridge.handle.onSocketClosed(
                    environmentId: environmentID,
                    socketId: event.socketId,
                    attachmentEpoch: epoch,
                    closeCode: event.code,
                    reason: event.reason,
                    nowMs: UniFFINativeClientBridge.nowMs()
                )
            }
        }

        private func handleFrame(socketId: String, text: String) {
            guard let bridge, !text.isEmpty else { return }
            let epoch = lock.withLock { attachmentEpoch }
            guard !bridge.isStaleSocket(environmentID: environmentID, socketID: socketId, epoch: epoch) else { return }
            let lane = UniFFINativeClientBridge.InboundFrameLaneClassifier.classify(rawJSON: text)
            // Keepalives reply inline so host ping deadlines never stall; only short-circuit when
            // `buildPongReplyIfPing` confirms a genuine top-level ping so no frame is ever dropped.
            if lane == .ping {
                if let parsedRoot = LiveGoatCoreClientProjections.parseJSONObject(text),
                   let pong = LiveGoatCoreClientFrames.buildPongReplyIfPing(root: parsedRoot) {
                    try? bridge.sendRawText(socketID: socketId, text: pong)
                    return
                }
            }
            let envID = environmentID
            let effectiveLane: UniFFINativeClientBridge.InboundFrameLane = (lane == .ping) ? .urgent : lane
            bridge.inboundFrameDispatcher.enqueue(lane: effectiveLane) { [weak bridge] in
                guard let bridge else { return }
                guard !bridge.isStaleSocket(environmentID: envID, socketID: socketId, epoch: epoch) else { return }
                // Parse JSON ONCE off Tokio and outside all locks; reuse across RPC error extraction & frames.
                let parsedRoot = LiveGoatCoreClientProjections.parseJSONObject(text)
                if let parsedRoot {
                    bridge.recordInboundRpcErrorIfPresent(parsedRoot)
                }
                let ingested = bridge.ffiLifecycleLock.withLock { () -> Bool in
                    guard !bridge.isStaleSocket(environmentID: envID, socketID: socketId, epoch: epoch) else { return false }
                    _ = try? bridge.handle.ingestRawFrame(
                        environmentId: envID,
                        socketId: socketId,
                        attachmentEpoch: epoch,
                        rawJson: text,
                        nowMs: UniFFINativeClientBridge.nowMs()
                    )
                    return true
                }
                guard ingested, !bridge.isStaleSocket(environmentID: envID, socketID: socketId, epoch: epoch) else { return }
                bridge.notifyInboundFrame(
                    environmentID: envID,
                    socketID: socketId,
                    rawJSON: text,
                    preParsed: parsedRoot.map(PreParsedJSONObject.init)
                )
            }
        }
    }

    let handle: NativeClientHandle
    let pairingService: GoatClientCore.PenPairingService
    let penChannel: GoatPenChannel
    let lock = NSLock()
    /// Serializes `(isStaleSocket + handle.ingestRawFrame)` against `handle.onSocketClosed` so an
    /// offloaded inbound frame can never enter Rust after `onClose` finishes (strict lock order:
    /// `ffiLifecycleLock` -> `lock`).
    let ffiLifecycleLock = NSLock()
    let inboundFrameDispatcher = InboundFrameDispatcher()
    var penHttpMediaStorage: PenHttpMedia?
    private var wakeListeners: [UInt64: WakeListenerAdapter] = [:]
    private var socketFence = SocketFenceTracker()
    private var outboxEnvByClientRequestID: [String: String] = [:]
    private var rpcErrorDetailByRequestID: [String: ExtractedRpcErrorDetail] = [:]
    private var rpcErrorDetailOrder: [String] = []
    private static let maxCachedRpcErrorDetails = 128
    private var inboundFrameHandler: (@Sendable (String, String, String) -> Void)?
    private var parsedInboundFrameHandler: (@Sendable (String, String, String, PreParsedJSONObject?) -> Void)?
    private var socketCloseDetailHandler: (@Sendable (String, String, UInt16, String, String?) -> Void)?
    private var activeSurfaceLabel: String = "workspace"
    private var rpcRequestsSent: UInt64 = 0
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

    private static func nowMs() -> UInt64 {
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

    private func recordAttachmentEpoch(environmentID: String, socketID: String, epoch: UInt64) {
        lock.withLock {
            socketFence.recordOpen(
                environmentID: environmentID,
                socketID: socketID,
                epoch: epoch,
                allowReopenFromClosed: true
            )
        }
    }

    private func clearAttachmentEpoch(environmentID: String, socketID: String) {
        lock.withLock {
            socketFence.markClosed(environmentID: environmentID, socketID: socketID)
        }
    }

    private func isStaleSocket(environmentID: String, socketID: String, epoch: UInt64 = 0) -> Bool {
        lock.withLock {
            socketFence.isStale(environmentID: environmentID, socketID: socketID, epoch: epoch)
        }
    }

    private func notifyInboundFrame(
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

    private func recordInboundRpcErrorIfPresent(_ root: [String: Any]) {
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

    private func notifySocketCloseDetail(
        environmentID: String,
        socketID: String,
        code: UInt16,
        reason: String,
        refusalReason: String?
    ) {
        let handler = lock.withLock { socketCloseDetailHandler }
        handler?(environmentID, socketID, code, reason, refusalReason)
    }

    public func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
        let options = PenOpenOptions(
            socketId: request.socketID,
            generation: request.generation,
            nodeId: request.nodeID,
            remoteNoisePubB64: request.remoteNoisePubB64,
            localNoiseKeyB64: request.localNoiseKeyB64,
            localSignKeyB64: request.localSignKeyB64,
            relays: request.relays,
            fallbackRelays: request.fallbackRelays,
            direct: request.direct,
            service: request.service,
            wsPath: request.wsPath,
            timeoutMs: UInt64(request.timeoutMs)
        )
        let listener = ManagedPenSocketListener(environmentID: environmentID, bridge: self)
        GoatCoreLog.info("Opening Pen socket via PenTransportManager env=\(environmentID) socketId=\(request.socketID) nodeId=\(request.nodeID)")
        try handle.penTransport().openSocket(options: options, listener: listener)
    }

    public func closeManagedSocket(socketID: String, reason: String) {
        lock.withLock {
            socketFence.markClosed(environmentID: nil, socketID: socketID)
        }
        _ = try? handle.penTransport().closeSocket(socketId: socketID, code: 1000, reason: reason)
    }

    private static func mapNativeClientError(_ error: any Error) -> any Error {
        if error is GoatCoreError || error is CancellationError {
            return error
        }
        if GoatCoreError.isTransportBackpressure(error) {
            return GoatCoreError.transportBackpressure
        }
        return GoatCoreError.rpcFailure(message: GoatCoreError.userFacingMessage(for: error))
    }

    public func sendRawText(socketID: String, text: String) throws {
        do {
            try handle.penTransport().sendText(socketId: socketID, text: text)
        } catch {
            throw Self.mapNativeClientError(error)
        }
    }

    public func sendRpcRequest(
        socketID: String,
        environmentID: String,
        method: String,
        paramsJSON: String,
        clientRequestID: String?,
        timeoutMs: UInt64?
    ) throws -> String {
        let epoch = lock.withLock { socketFence.attachmentEpochsBySocket[socketID] ?? 1 }
        let spec = FfiRpcRequestSpec(
            environmentId: environmentID,
            method: canonicalHostWsMethod(method: method),
            paramsJson: paramsJSON,
            timeoutMs: timeoutMs
        )
        let outbound: FfiRpcOutboundFrame
        do {
            outbound = try handle.sendRpcRequest(
                spec: spec,
                socketId: socketID,
                attachmentEpoch: epoch,
                clientRequestId: clientRequestID,
                sendViaPen: true,
                nowMs: Self.nowMs()
            )
        } catch {
            throw Self.mapNativeClientError(error)
        }
        lock.withLock { rpcRequestsSent &+= 1 }
        return outbound.requestId ?? UUID().uuidString
    }

    public func cancelRpcRequest(requestID: String) {
        _ = try? handle.cancelRpcRequest(requestId: requestID)
    }

    public func subscribeTopic(
        socketID: String,
        environmentID: String,
        topic: String,
        paramsJSON: String?,
        cursor: String?
    ) throws {
        let epoch = lock.withLock { socketFence.attachmentEpochsBySocket[socketID] ?? 1 }
        let scopeSuffix = paramsJSON ?? topic
        do {
            let outbound = try handle.rpc().subscribe(
                scopeId: "\(environmentID):\(topic):\(scopeSuffix)",
                socketId: socketID,
                attachmentEpoch: epoch,
                topic: FfiStreamTopic(environmentId: environmentID, topic: topic, cursor: cursor),
                paramsJson: paramsJSON
            )
            try handle.penTransport().sendText(socketId: socketID, text: outbound.payloadJson)
        } catch {
            throw Self.mapNativeClientError(error)
        }
    }

    public func newPhoneIdentity() throws -> PenPhoneIdentityRecord {
        let identity = try penPairingNewIdentity()
        guard let noiseKeyB64 = identity.noiseKeyB64, !noiseKeyB64.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Generated phone identity missing private Noise key.")
        }
        return PenPhoneIdentityRecord(noiseKeyB64: noiseKeyB64, noisePubB64: identity.noisePubB64, signPubB64: identity.signPubB64)
    }

    public func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
        let identity = try penPairingIdentityFromNoiseKey(noiseKeyB64: noiseKeyB64)
        return PenPhoneIdentityRecord(
            noiseKeyB64: identity.noiseKeyB64 ?? noiseKeyB64,
            noisePubB64: identity.noisePubB64,
            signPubB64: identity.signPubB64
        )
    }

    public func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord {
        let dial = PenServiceDial(
            nodeId: request.nodeID,
            remoteNoisePubB64: request.remoteNoisePubB64,
            localNoiseKeyB64: request.localNoiseKeyB64,
            relays: request.relays,
            direct: request.direct,
            service: request.service,
            timeoutMs: UInt64(request.timeoutMs)
        )
        let opened = try pairingService.pairOpen(dial: dial, inviteSecretB64: request.secretB64)
        return PenPairingOpenedRecord(handleID: opened.pairingId, sasCode: opened.code, peerAddress: nil)
    }

    public func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        let resp = try pairingService.pairRequest(
            pairingId: handleID, method: method, path: path, body: bodyText ?? "", timeoutMs: UInt64(timeoutMs)
        )
        return PenPairingHttpResponse(status: resp.status, bodyText: resp.body)
    }

    public func pairClose(handleID: String) {
        pairingService.pairClose(pairingId: handleID)
    }

    public func shellSummary() -> NativeShellSummaryRecord? {
        guard let counts = try? handle.shellCardsSummary() else {
            return nil
        }
        let globalStatusBuckets = counts.byStatus.map {
            ShellCardStatusBucket(key: $0.key, count: $0.count)
        }
        let envBuckets: [ShellCardEnvironmentBuckets]
        if counts.byEnvironment.count == 1, let only = counts.byEnvironment.first {
            envBuckets = [
                ShellCardEnvironmentBuckets(
                    environmentID: only.key,
                    total: only.count,
                    byStatus: globalStatusBuckets
                ),
            ]
        } else {
            let shell = handle.shellCache()
            var mapped: [ShellCardEnvironmentBuckets] = []
            mapped.reserveCapacity(counts.byEnvironment.count)
            for env in counts.byEnvironment {
                let filter = FfiShellCardCountFilter(
                    environmentId: env.key,
                    kind: nil,
                    ownedOnly: false
                )
                guard let envCounts = try? shell.cardsCounts(
                    generation: shell.generation(),
                    class: .required,
                    filter: filter
                ) else {
                    return nil
                }
                let statusBuckets = envCounts.byStatus.map {
                    ShellCardStatusBucket(key: $0.key, count: $0.count)
                }
                mapped.append(ShellCardEnvironmentBuckets(
                    environmentID: env.key,
                    total: env.count,
                    byStatus: statusBuckets
                ))
            }
            envBuckets = mapped
        }
        return Self.buildShellSummary(
            total: counts.total,
            byStatus: globalStatusBuckets,
            byEnvironment: envBuckets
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
        NativeTrimReport(freedBytes: (try? handle.trimMemory(keepActiveSurface: true))?.engineScopes ?? 0)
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
