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

    /// Zero-`JSONSerialization` fast classifier running on the Pen Tokio callback thread to route
    /// inbound JSON text into `.ping`, `.urgent`, or `.bulk` in microseconds.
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
        ]

        static func classify(rawJSON: String) -> InboundFrameLane {
            if let frameType = extractFrameType(from: rawJSON) {
                if frameType == "ping" {
                    return .ping
                }
                if urgentFrameTypes.contains(frameType) {
                    return .urgent
                }
                // Keep `cards_reset`, `card_changed`, `cards_changed`, `card_removed`, `bot_changed`,
                // `bot_removed`, and `cards_caught_up` on the same serial bulk lane so `cards_reset`
                // can never overtake `bot_changed` / `cards_caught_up`.
                if frameType == "card_changed"
                    || frameType == "cards_changed"
                    || frameType == "cards_reset"
                    || frameType == "card_removed"
                    || frameType == "bot_changed"
                    || frameType == "bot_removed"
                    || frameType == "cards_caught_up" {
                    return .bulk
                }
            }
            // Any HostWs reply carrying `"reqId"` (even future read reply types) bypasses bulk queues.
            if rawJSON.contains("\"reqId\"") {
                return .urgent
            }
            return .bulk
        }

        /// Extracts the top-level `"type"` string value using pure UTF-8 scanning (zero JSON allocation).
        static func extractFrameType(from rawJSON: String) -> String? {
            let needle = Array("\"type\"".utf8)
            var copy = rawJSON
            return copy.withUTF8 { bytes -> String? in
                let count = bytes.count
                guard count >= 12 else { return nil }
                // Scan a bounded prefix (1 KiB covers envelope `"type"` on every HostFrame; fall back if needed).
                let limit = min(count, 1024)
                var i = 0
                while i + needle.count < limit {
                    if bytes[i] == needle[0] {
                        var match = true
                        for j in 1..<needle.count where bytes[i + j] != needle[j] {
                            match = false
                            break
                        }
                        if match {
                            var k = i + needle.count
                            while k < count && isWhitespace(bytes[k]) { k += 1 }
                            guard k < count, bytes[k] == 0x3A else { // ':'
                                i += 1
                                continue
                            }
                            k += 1
                            while k < count && isWhitespace(bytes[k]) { k += 1 }
                            guard k < count, bytes[k] == 0x22 else { // '"'
                                return nil
                            }
                            k += 1
                            let start = k
                            while k < count && bytes[k] != 0x22 && bytes[k] != 0x5C { k += 1 }
                            guard k < count, bytes[k] == 0x22, k > start else { return nil }
                            return String(decoding: bytes[start..<k], as: UTF8.self)
                        }
                    }
                    i += 1
                }
                return nil
            }
        }

        private static func isWhitespace(_ b: UInt8) -> Bool {
            b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D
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
            _ = try? bridge.handle.onSocketClosed(
                environmentId: environmentID,
                socketId: event.socketId,
                attachmentEpoch: epoch,
                closeCode: event.code,
                reason: event.reason,
                nowMs: UniFFINativeClientBridge.nowMs()
            )
        }

        private func handleFrame(socketId: String, text: String) {
            guard let bridge, !text.isEmpty else { return }
            guard !bridge.isStaleSocket(environmentID: environmentID, socketID: socketId) else { return }
            let lane = UniFFINativeClientBridge.InboundFrameLaneClassifier.classify(rawJSON: text)
            // Keepalives reply inline so host ping deadlines never stall.
            if lane == .ping {
                if let parsedRoot = LiveGoatCoreClientProjections.parseJSONObject(text),
                   let pong = LiveGoatCoreClientFrames.buildPongReplyIfPing(root: parsedRoot) {
                    try? bridge.sendRawText(socketID: socketId, text: pong)
                }
                return
            }
            // Capture attachment epoch synchronously and return immediately to the 2-thread Tokio worker.
            let epoch = lock.withLock { attachmentEpoch }
            let envID = environmentID
            bridge.inboundFrameDispatcher.enqueue(lane: lane) { [weak bridge] in
                guard let bridge else { return }
                guard !bridge.isStaleSocket(environmentID: envID, socketID: socketId) else { return }
                // Parse JSON ONCE off Tokio and outside all locks; reuse across RPC error extraction & frames.
                let parsedRoot = LiveGoatCoreClientProjections.parseJSONObject(text)
                if let parsedRoot {
                    bridge.recordInboundRpcErrorIfPresent(parsedRoot)
                }
                _ = try? bridge.handle.ingestRawFrame(
                    environmentId: envID,
                    socketId: socketId,
                    attachmentEpoch: epoch,
                    rawJson: text,
                    nowMs: UniFFINativeClientBridge.nowMs()
                )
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
    let inboundFrameDispatcher = InboundFrameDispatcher()
    var penHttpMediaStorage: PenHttpMedia?
    private var wakeListeners: [UInt64: WakeListenerAdapter] = [:]
    private var attachmentEpochsBySocket: [String: UInt64] = [:]
    private var latestAttachmentEpochByEnv: [String: UInt64] = [:]
    private var activeSocketByEnv: [String: String] = [:]
    private var closedSocketIDs: Set<String> = []
    private var closedSocketOrder: [String] = []
    private static let maxTrackedClosedSockets = 256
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
                    let currentLatest = latestAttachmentEpochByEnv[update.environmentID] ?? 0
                    if epoch >= currentLatest {
                        attachmentEpochsBySocket[update.socketID] = epoch
                        latestAttachmentEpochByEnv[update.environmentID] = epoch
                        activeSocketByEnv[update.environmentID] = update.socketID
                    }
                } else {
                    attachmentEpochsBySocket.removeValue(forKey: update.socketID)
                    if activeSocketByEnv[update.environmentID] == update.socketID {
                        activeSocketByEnv.removeValue(forKey: update.environmentID)
                    }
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
            closedSocketIDs.remove(socketID)
            let currentLatest = latestAttachmentEpochByEnv[environmentID] ?? 0
            guard epoch >= currentLatest else { return }
            attachmentEpochsBySocket[socketID] = epoch
            latestAttachmentEpochByEnv[environmentID] = epoch
            activeSocketByEnv[environmentID] = socketID
        }
    }

    private func clearAttachmentEpoch(environmentID: String, socketID: String) {
        lock.withLock {
            _ = attachmentEpochsBySocket.removeValue(forKey: socketID)
            if activeSocketByEnv[environmentID] == socketID {
                activeSocketByEnv.removeValue(forKey: environmentID)
            }
            if closedSocketIDs.insert(socketID).inserted {
                closedSocketOrder.append(socketID)
                if closedSocketOrder.count > Self.maxTrackedClosedSockets {
                    let evicted = closedSocketOrder.removeFirst()
                    closedSocketIDs.remove(evicted)
                }
            }
        }
    }

    private func isStaleSocket(environmentID: String, socketID: String) -> Bool {
        lock.withLock {
            if closedSocketIDs.contains(socketID) { return true }
            guard let active = activeSocketByEnv[environmentID] else { return false }
            return active != socketID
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
        _ = try? handle.penTransport().closeSocket(socketId: socketID, code: 1000, reason: reason)
        lock.withLock { _ = attachmentEpochsBySocket.removeValue(forKey: socketID) }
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
        let epoch = lock.withLock { attachmentEpochsBySocket[socketID] ?? 1 }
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
        let epoch = lock.withLock { attachmentEpochsBySocket[socketID] ?? 1 }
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
                activeSocketID: activeSocketByEnv[envID],
                attachmentEpochsBySocket: attachmentEpochsBySocket,
                latestEpochByEnv: latestAttachmentEpochByEnv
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
