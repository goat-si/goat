import Foundation
import ObjectiveC

/// Optional Pen roaming and pending-dial cancellation bridge hooks backed by Rust
/// `pen_forget_paths`, `pen_retire_tunnels`, `PenDirectHintCache.note_network_changed`,
/// `PenTransportManager.cancel_open`, and `PenTransportManager.socket_path`.
public protocol PenRoamingBridgeProtocol: AnyObject, Sendable {
    func penForgetPaths()
    @discardableResult func penRetireTunnels() -> UInt32
    func noteDirectHintNetworkChanged()
    @discardableResult func cancelPendingSocketOpen(socketID: String, generation: UInt64) -> Bool
    func isSocketOnRelay(socketID: String) -> Bool
}

public extension PenRoamingBridgeProtocol {
    func isSocketOnRelay(socketID: String) -> Bool {
        _ = socketID
        return false
    }
}

#if canImport(GoatClientCore)
import GoatClientCore

private final class PendingSocketGenerationTracker: @unchecked Sendable {
    private let lock = NSLock()
    private var generationBySocketID: [String: UInt64] = [:]

    func record(socketID: String, generation: UInt64) {
        lock.withLock { generationBySocketID[socketID] = generation }
    }

    @discardableResult
    func remove(socketID: String) -> UInt64? {
        lock.withLock { generationBySocketID.removeValue(forKey: socketID) }
    }
}

private enum PendingSocketGenerationAssociation {
    nonisolated(unsafe) static var key: UInt8 = 0

    static func tracker(for bridge: UniFFINativeClientBridge) -> PendingSocketGenerationTracker {
        bridge.lock.withLock {
            if let existing = objc_getAssociatedObject(bridge, &key) as? PendingSocketGenerationTracker {
                return existing
            }
            let created = PendingSocketGenerationTracker()
            objc_setAssociatedObject(bridge, &key, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return created
        }
    }
}

extension UniFFINativeClientBridge {
    private final class ManagedPenSocketListener: PenSocketListener, @unchecked Sendable {
        private let environmentID: String
        private let wsPath: String
        private weak var bridge: UniFFINativeClientBridge?
        private let lock = NSLock()
        private var attachmentEpoch: UInt64 = 0

        init(environmentID: String, wsPath: String, bridge: UniFFINativeClientBridge) {
            self.environmentID = environmentID
            self.wsPath = wsPath
            self.bridge = bridge
        }

        func onOpen(socketId: String, generation: UInt64, path: PenPathKind) throws {
            autoreleasepool {
                guard let bridge else { return }
                PendingSocketGenerationAssociation.tracker(for: bridge).remove(socketID: socketId)
                let now = UniFFINativeClientBridge.nowMs()
                // Offer `client_ws.zstd/1` (+ pinned dictionary, RN parity) BEFORE `attachSocket` wakes
                // `drainQueue` -> `subscribe_cards`, so `transport_negotiate` is deterministically frame #0
                // in `slot.outbound` (Rust transitions `slot.phase` to `Active` prior to invoking `onOpen`).
                let zstdOffered = UniFFINativeClientBridge.negotiateClientWsZstdOnOpen(
                    socketID: socketId,
                    epoch: generation,
                    wsPath: wsPath
                ) { sockID, reqID, includeSchemaBinary in
                    try bridge.handle.penTransport().offerClientWsZstd(
                        socketId: sockID,
                        reqId: reqID,
                        includeSchemaBinary: includeSchemaBinary
                    )
                }
                do {
                    // Serialize `attachSocket` + `recordAttachmentEpoch` under `ffiLifecycleLock` so
                    // `drainQueue` / `subscribeTopic` can never observe the open event with stale epoch 1 (`P0-5`).
                    let outcome = try bridge.ffiLifecycleLock.withLock { () -> FfiRpcAttachOutcome in
                        let attached = try bridge.handle.attachSocket(
                            environmentId: environmentID,
                            socketId: socketId,
                            nowMs: now
                        )
                        lock.withLock { attachmentEpoch = attached.attachmentEpoch }
                        bridge.recordAttachmentEpoch(
                            environmentID: environmentID,
                            socketID: socketId,
                            epoch: attached.attachmentEpoch
                        )
                        return attached
                    }
                    GoatCoreLog.info("Pen socket opened env=\(environmentID) socketId=\(socketId) epoch=\(outcome.attachmentEpoch) path=\(path) zstdOffered=\(zstdOffered)")
                } catch {
                    GoatCoreLog.error("Pen socket onOpen attach failed env=\(environmentID) socketId=\(socketId): \(error)")
                }
            }
        }

        func onTextFrame(socketId: String, generation: UInt64, text: String) throws {
            autoreleasepool {
                handleFrame(socketId: socketId, text: text)
            }
        }

        func onBinaryFrame(socketId: String, generation: UInt64, data: Data) throws {
            autoreleasepool {
                guard let text = String(data: data, encoding: .utf8), !text.isEmpty else { return }
                handleFrame(socketId: socketId, text: text)
            }
        }

        func onClose(event: PenCloseEvent) throws {
            autoreleasepool {
                guard let bridge else { return }
                PendingSocketGenerationAssociation.tracker(for: bridge).remove(socketID: event.socketId)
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
        }

        private func handleFrame(socketId: String, text: String) {
            guard let bridge, !text.isEmpty else { return }
            let epoch = lock.withLock { attachmentEpoch }
            guard !bridge.isStaleSocket(environmentID: environmentID, socketID: socketId, epoch: epoch) else { return }
            let classified = UniFFINativeClientBridge.InboundFrameLaneClassifier.classifyEnvelope(rawJSON: text)
            if classified.lane == .transportControl {
                // Rust `PenTransportManager` already applied `transport_negotiated` synchronously
                // before invoking `onTextFrame`; log secret-free outcome and swallow cleanly.
                if classified.frameType == "transport_negotiated" {
                    GoatCoreLog.info(
                        UniFFINativeClientBridge.formatTransportNegotiatedLog(
                            environmentID: environmentID,
                            socketID: socketId,
                            rawJSON: text
                        )
                    )
                } else if classified.frameType == "error" {
                    GoatCoreLog.info("Transport zstd negotiation declined by host env=\(environmentID) socketId=\(socketId) reqId=\(classified.reqID ?? "")")
                }
                return
            }
            // Keepalives reply inline so host ping deadlines never stall; only short-circuit when
            // `buildPongReplyIfPing` confirms a genuine top-level ping so no frame is ever dropped.
            if classified.lane == .ping {
                if let parsedRoot = LiveGoatCoreClientProjections.parseJSONObject(text),
                   let pong = LiveGoatCoreClientFrames.buildPongReplyIfPing(root: parsedRoot) {
                    try? bridge.sendRawText(socketID: socketId, text: pong)
                    return
                }
            }
            let envID = environmentID
            if classified.lane == .bulk {
                bridge.inboundFrameDispatcher.enqueueBulk(
                    environmentID: envID,
                    socketID: socketId,
                    attachmentEpoch: epoch,
                    frameType: classified.frameType ?? "",
                    rawJSON: text,
                    isStale: { [weak bridge] staleEnv, staleSock, staleEpoch in
                        guard let bridge else { return true }
                        return bridge.isStaleSocket(environmentID: staleEnv, socketID: staleSock, epoch: staleEpoch)
                    },
                    deliver: { [weak bridge] delivery in
                        guard let bridge else { return }
                        if let dict = delivery.preParsed?.dict {
                            bridge.recordInboundRpcErrorIfPresent(dict)
                        }
                        guard !bridge.isStaleSocket(
                            environmentID: delivery.environmentID,
                            socketID: delivery.socketID,
                            epoch: delivery.attachmentEpoch
                        ) else { return }
                        // Run off `ffiLifecycleLock`: `NativeClientHandle` is internally `Send + Sync`
                        // and epoch-fenced in Rust, so bulk SQLite/FTS5 upserts never stall urgent RPCs or `onOpen`.
                        _ = try? bridge.handle.ingestRawFrame(
                            environmentId: delivery.environmentID,
                            socketId: delivery.socketID,
                            attachmentEpoch: delivery.attachmentEpoch,
                            rawJson: delivery.rawJSON,
                            nowMs: UniFFINativeClientBridge.nowMs()
                        )
                        guard !bridge.isStaleSocket(
                            environmentID: delivery.environmentID,
                            socketID: delivery.socketID,
                            epoch: delivery.attachmentEpoch
                        ) else { return }
                        bridge.notifyInboundFrame(
                            environmentID: delivery.environmentID,
                            socketID: delivery.socketID,
                            rawJSON: delivery.rawJSON,
                            preParsed: delivery.preParsed
                        )
                    }
                )
                return
            }
            bridge.inboundFrameDispatcher.enqueue(lane: .urgent) { [weak bridge] in
                autoreleasepool {
                    guard let bridge else { return }
                    guard !bridge.isStaleSocket(environmentID: envID, socketID: socketId, epoch: epoch) else { return }
                    // Parse JSON ONCE off Tokio and outside all locks; reuse across RPC error extraction & frames.
                    let parsedRoot = LiveGoatCoreClientProjections.parseJSONObject(text)
                    if let parsedRoot {
                        bridge.recordInboundRpcErrorIfPresent(parsedRoot)
                    }
                    guard !bridge.isStaleSocket(environmentID: envID, socketID: socketId, epoch: epoch) else { return }
                    // Run off `ffiLifecycleLock`: `NativeClientHandle` is internally `Send + Sync`
                    // and epoch-fenced in Rust so urgent RPC replies never wait on bulk SQLite/FTS5 writes.
                    _ = try? bridge.handle.ingestRawFrame(
                        environmentId: envID,
                        socketId: socketId,
                        attachmentEpoch: epoch,
                        rawJson: text,
                        nowMs: UniFFINativeClientBridge.nowMs()
                    )
                    guard !bridge.isStaleSocket(environmentID: envID, socketID: socketId, epoch: epoch) else { return }
                    bridge.notifyInboundFrame(
                        environmentID: envID,
                        socketID: socketId,
                        rawJSON: text,
                        preParsed: parsedRoot.map(PreParsedJSONObject.init)
                    )
                }
            }
        }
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
        let listener = ManagedPenSocketListener(environmentID: environmentID, wsPath: request.wsPath, bridge: self)
        PendingSocketGenerationAssociation.tracker(for: self).record(
            socketID: request.socketID,
            generation: request.generation
        )
        GoatCoreLog.info("Opening Pen socket via PenTransportManager env=\(environmentID) socketId=\(request.socketID) nodeId=\(request.nodeID)")
        do {
            try handle.penTransport().openSocket(options: options, listener: listener)
        } catch {
            PendingSocketGenerationAssociation.tracker(for: self).remove(socketID: request.socketID)
            throw error
        }
    }

    public func closeManagedSocket(socketID: String, reason: String) {
        let pendingGen = PendingSocketGenerationAssociation.tracker(for: self).remove(socketID: socketID)
        if reason == "superseded-pending" {
            if cancelPendingSocketOpen(socketID: socketID, generation: pendingGen ?? 0) {
                return
            }
        }
        ffiLifecycleLock.withLock {
            lock.withLock {
                socketFence.markClosed(environmentID: nil, socketID: socketID)
            }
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

    func resolvedAttachmentEpoch(environmentID: String, socketID: String) -> UInt64 {
        if let direct = lock.withLock({ socketFence.attachmentEpochsBySocket[socketID] }), direct > 0 {
            return direct
        }
        // Synchronize with any in-flight `onOpen` (`attachSocket` + `recordAttachmentEpoch`) under `ffiLifecycleLock`.
        return ffiLifecycleLock.withLock {
            lock.withLock {
                Self.resolvedSocketAttachmentEpoch(environmentID: environmentID, socketID: socketID, fence: socketFence)
            }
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
        let epoch = resolvedAttachmentEpoch(environmentID: environmentID, socketID: socketID)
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
        let epoch = resolvedAttachmentEpoch(environmentID: environmentID, socketID: socketID)
        let scopeID = Self.boundedSubscriptionScopeID(
            environmentID: environmentID,
            topic: topic,
            paramsJSON: paramsJSON
        )
        do {
            let outbound = try handle.rpc().subscribe(
                scopeId: scopeID,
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

    public func syncSupervisorHomeHost(_ environmentID: String?) {
        _ = try? handle.supervisor().setHomeHost(environmentId: environmentID)
    }

    public func syncSupervisorFocusHost(_ environmentID: String?, nowMs: UInt64) {
        _ = try? handle.supervisor().focusHost(environmentId: environmentID, nowMs: nowMs)
    }

    public func syncSupervisorDisconnectHost(_ environmentID: String) {
        _ = try? handle.supervisor().requestDisconnect(environmentId: environmentID)
    }

    public func syncSupervisorTick(nowMs: UInt64) {
        _ = try? handle.supervisor().tick(nowMs: nowMs)
    }
}

extension UniFFINativeClientBridge: PenRoamingBridgeProtocol {
    public func penForgetPaths() {
        GoatClientCore.penForgetPaths()
    }

    @discardableResult
    public func penRetireTunnels() -> UInt32 {
        GoatClientCore.penRetireTunnels()
    }

    public func noteDirectHintNetworkChanged() {
        handle.penTransport().directHintCache()?.noteNetworkChanged()
    }

    @discardableResult
    public func cancelPendingSocketOpen(socketID: String, generation: UInt64) -> Bool {
        PendingSocketGenerationAssociation.tracker(for: self).remove(socketID: socketID)
        ffiLifecycleLock.withLock {
            lock.withLock {
                socketFence.markClosed(environmentID: nil, socketID: socketID)
            }
        }
        return (try? handle.penTransport().cancelOpen(socketId: socketID, generation: generation)) ?? false
    }

    public func isSocketOnRelay(socketID: String) -> Bool {
        handle.penTransport().socketPath(socketId: socketID) == .relay
    }
}
#else
extension UniFFINativeClientBridge: PenRoamingBridgeProtocol {
    public func penForgetPaths() {}

    @discardableResult
    public func penRetireTunnels() -> UInt32 { 0 }

    public func noteDirectHintNetworkChanged() {}

    @discardableResult
    public func cancelPendingSocketOpen(socketID: String, generation: UInt64) -> Bool {
        _ = (socketID, generation)
        return false
    }

    public func isSocketOnRelay(socketID: String) -> Bool {
        _ = socketID
        return false
    }
}
#endif
