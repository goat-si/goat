import Foundation
import ObjectiveC

/// Pen roaming and pending-dial cancellation bridge hooks backed by Rust
/// `pen_forget_paths`, `pen_retire_tunnels`, `PenDirectHintCache.note_network_changed`,
/// `PenTransportManager.cancel_open`, and R-18A `NativeClientHandle.managed_socket_info`.
public protocol PenRoamingBridgeProtocol: AnyObject, Sendable {
    func penForgetPaths()
    @discardableResult func penRetireTunnels() -> UInt32
    /// Retires only stale tunnels when supported by the native library, preserving healthy tunnels.
    /// Returns `nil` when only unconditional `penRetireTunnels()` is implemented.
    @discardableResult func penRetireStaleTunnels() -> UInt32?
    func noteDirectHintNetworkChanged()
    /// The phone is on another network. Idle HTTP sessions close, a running transfer ends on its own and is not reused.
    func evictIdleHttpSessions()
    @discardableResult func cancelPendingSocketOpen(socketID: String, generation: UInt64) -> Bool
    func isSocketOnRelay(socketID: String) -> Bool
}

public extension PenRoamingBridgeProtocol {
    @discardableResult func penRetireStaleTunnels() -> UInt32? { nil }
    func isSocketOnRelay(socketID: String) -> Bool { false }
    func evictIdleHttpSessions() {}
}

#if canImport(GoatClientCore)
import GoatClientCore

private final class PendingSocketGenerationTracker: @unchecked Sendable {
    private let lock = NSLock()
    private var generationBySocketID: [String: UInt64] = [:]
    func record(socketID: String, generation: UInt64) { lock.withLock { generationBySocketID[socketID] = generation } }
    @discardableResult func remove(socketID: String) -> UInt64? { lock.withLock { generationBySocketID.removeValue(forKey: socketID) } }
}

private enum PendingSocketGenerationAssociation {
    nonisolated(unsafe) static var key: UInt8 = 0
    static func tracker(for bridge: UniFFINativeClientBridge) -> PendingSocketGenerationTracker {
        bridge.lock.withLock {
            if let existing = objc_getAssociatedObject(bridge, &key) as? PendingSocketGenerationTracker { return existing }
            let created = PendingSocketGenerationTracker()
            objc_setAssociatedObject(bridge, &key, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return created
        }
    }
}

private final class ObservedSocketOpenPathTracker: @unchecked Sendable {
    private let lock = NSLock()
    private var pathByEnv: [String: (socketID: String, path: String)] = [:]

    func record(environmentID: String, socketID: String, path: String) {
        lock.withLock { pathByEnv[environmentID] = (socketID, path) }
    }

    func clear(environmentID: String, socketID: String) {
        lock.withLock {
            if pathByEnv[environmentID]?.socketID == socketID {
                pathByEnv.removeValue(forKey: environmentID)
            }
        }
    }

    func path(for environmentID: String) -> String? {
        lock.withLock { pathByEnv[environmentID]?.path }
    }
}

private enum ObservedSocketOpenPathAssociation {
    nonisolated(unsafe) static var key: UInt8 = 0
    static func tracker(for bridge: UniFFINativeClientBridge) -> ObservedSocketOpenPathTracker {
        bridge.lock.withLock {
            if let existing = objc_getAssociatedObject(bridge, &key) as? ObservedSocketOpenPathTracker { return existing }
            let created = ObservedSocketOpenPathTracker()
            objc_setAssociatedObject(bridge, &key, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return created
        }
    }
}

extension UniFFINativeClientBridge {
    /// Last observed live socket open path (`"DIRECT"` / `"RELAY"`) reported by Rust `ManagedSocketListener.onOpen`.
    public func observedSocketOpenPath(environmentID: String) -> String? {
        ObservedSocketOpenPathAssociation.tracker(for: self).path(for: environmentID)
    }

    /// R-18A `ManagedSocketListener` replacing the legacy 170-line `PenSocketListener`:
    /// Rust `InternalPenSocketBridge` handles `offer_zstd_for_socket` (+ GSB1), `attach_socket`,
    /// inline `ping`->`pong`, zero-ping-pong `ingest_raw_frame_with_peek`, `on_socket_closed`,
    /// and `managed_socket_info` internally; Swift only tracks socket fence & forwards passthrough
    /// frames to `LiveGoatCoreClientFrames` off Tokio with ZERO duplicate `ingestRawFrame`.
    private final class ManagedSocketBridgeListener: ManagedSocketListener, @unchecked Sendable {
        private weak var bridge: UniFFINativeClientBridge?
        init(bridge: UniFFINativeClientBridge) { self.bridge = bridge }

        func onOpen(event: FfiManagedSocketOpenEvent) throws {
            autoreleasepool {
                guard let bridge else { return }
                PendingSocketGenerationAssociation.tracker(for: bridge).remove(socketID: event.socketId)
                let path = switch event.path {
                case .direct: "DIRECT"
                case .relay: "RELAY"
                case .unknown: "UNKNOWN"
                }
                ObservedSocketOpenPathAssociation.tracker(for: bridge).record(
                    environmentID: event.environmentId,
                    socketID: event.socketId,
                    path: path
                )
                bridge.ffiLifecycleLock.withLock {
                    bridge.recordAttachmentEpoch(
                        environmentID: event.environmentId,
                        socketID: event.socketId,
                        epoch: event.attachmentEpoch
                    )
                }
                GoatCoreLog.info("Pen managed socket opened env=\(event.environmentId) socketId=\(event.socketId) epoch=\(event.attachmentEpoch) path=\(event.path)")
            }
        }

        func onClose(event: FfiManagedSocketCloseEvent) throws {
            autoreleasepool {
                guard let bridge else { return }
                PendingSocketGenerationAssociation.tracker(for: bridge).remove(socketID: event.socketId)
                ObservedSocketOpenPathAssociation.tracker(for: bridge).clear(
                    environmentID: event.environmentId,
                    socketID: event.socketId
                )
                GoatCoreLog.warning(
                    "Pen managed socket closed env=\(event.environmentId) socketId=\(event.socketId) code=\(event.code) " +
                        "clean=\(event.clean) refusalReason=\(event.refusalReason ?? "none") reason=\(event.reason)"
                )
                bridge.notifySocketCloseDetail(
                    environmentID: event.environmentId,
                    socketID: event.socketId,
                    code: event.code,
                    reason: event.reason,
                    refusalReason: event.refusalReason
                )
                bridge.clearAttachmentEpoch(environmentID: event.environmentId, socketID: event.socketId)
            }
        }

        func onPassthroughFrame(frame: FfiManagedPassthroughFrame) throws {
            autoreleasepool {
                guard let bridge, !frame.rawJson.isEmpty else { return }
                guard !bridge.isStaleSocket(
                    environmentID: frame.environmentId,
                    socketID: frame.socketId,
                    epoch: frame.attachmentEpoch
                ) else { return }
                let classified = UniFFINativeClientBridge.InboundFrameLaneClassifier.classifyEnvelope(rawJSON: frame.rawJson)
                if classified.lane == .transportControl {
                    if classified.frameType == "transport_negotiated" {
                        let line = UniFFINativeClientBridge.formatTransportNegotiatedLog(
                            environmentID: frame.environmentId,
                            socketID: frame.socketId,
                            rawJSON: frame.rawJson
                        )
                        GoatCoreLog.info(line)
                        LiveTransportGrants.shared.note(socketID: frame.socketId, negotiationLog: line)
                    }
                    return
                }
                let envID = frame.environmentId
                let sockID = frame.socketId
                let epoch = frame.attachmentEpoch
                let rawJSON = frame.rawJson
                if classified.lane == .bulk {
                    bridge.inboundFrameDispatcher.enqueueBulk(
                        environmentID: envID,
                        socketID: sockID,
                        attachmentEpoch: epoch,
                        frameType: classified.frameType ?? frame.frameType,
                        rawJSON: rawJSON,
                        isStale: { [weak bridge] sEnv, sSock, sEpoch in
                            bridge?.isStaleSocket(environmentID: sEnv, socketID: sSock, epoch: sEpoch) ?? true
                        },
                        deliver: { [weak bridge] delivery in
                            guard let bridge else { return }
                            if let dict = delivery.preParsed?.dict { bridge.recordInboundRpcErrorIfPresent(dict) }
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
                        guard let bridge, !bridge.isStaleSocket(environmentID: envID, socketID: sockID, epoch: epoch) else { return }
                        let parsed = LiveGoatCoreClientProjections.parseJSONObject(rawJSON)
                        if let parsed { bridge.recordInboundRpcErrorIfPresent(parsed) }
                        guard !bridge.isStaleSocket(environmentID: envID, socketID: sockID, epoch: epoch) else { return }
                        bridge.notifyInboundFrame(
                            environmentID: envID,
                            socketID: sockID,
                            rawJSON: rawJSON,
                            preParsed: parsed.map(PreParsedJSONObject.init)
                        )
                    }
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
        var managedOptions = defaultManagedSocketOptions()
        managedOptions.passthroughMode = .allNonPing
        managedOptions.includeSchemaBinary = includeSchemaBinary
        managedOptions.autoReplyPing = true
        let listener = ManagedSocketBridgeListener(bridge: self)
        PendingSocketGenerationAssociation.tracker(for: self).record(socketID: request.socketID, generation: request.generation)
        GoatCoreLog.info("Opening managed Pen socket (R-18A auto-GSB1=\(includeSchemaBinary)) env=\(environmentID) socketId=\(request.socketID)")
        do {
            try handle.openManagedSocketWithOptions(
                environmentId: environmentID,
                options: options,
                managedOptions: managedOptions,
                listener: listener,
                nowMs: Self.nowMs()
            )
        } catch {
            PendingSocketGenerationAssociation.tracker(for: self).remove(socketID: request.socketID)
            throw Self.mapNativeClientError(error)
        }
    }

    public func closeManagedSocket(socketID: String, reason: String) {
        let pendingGen = PendingSocketGenerationAssociation.tracker(for: self).remove(socketID: socketID)
        if reason == "superseded-pending", cancelPendingSocketOpen(socketID: socketID, generation: pendingGen ?? 0) {
            return
        }
        ffiLifecycleLock.withLock { lock.withLock { socketFence.markClosed(environmentID: nil, socketID: socketID) } }
        _ = try? handle.penTransport().closeSocket(socketId: socketID, code: 1000, reason: reason)
    }

    private static func mapNativeClientError(_ error: any Error) -> any Error {
        if error is GoatCoreError || error is CancellationError { return error }
        if GoatCoreError.isTransportBackpressure(error) { return GoatCoreError.transportBackpressure }
        // English, because other code sorts these errors by its words. Korean was always made here.
        let locale = GoatL10n.isKoreanLocale() ? GoatL10n.activeLocale : Locale(identifier: "en")
        return GoatCoreError.rpcFailure(message: GoatCoreError.userFacingMessage(for: error, locale: locale))
    }

    /// Delegates through R-18A `NativeClientHandle::send_text` for transparent auto-GSB1 S0 framing.
    public func sendRawText(socketID: String, text: String) throws {
        do { try handle.sendText(socketId: socketID, text: text) }
        catch { throw Self.mapNativeClientError(error) }
    }

    func resolvedAttachmentEpoch(environmentID: String, socketID: String) -> UInt64 {
        if let direct = lock.withLock({ socketFence.attachmentEpochsBySocket[socketID] }), direct > 0 { return direct }
        return ffiLifecycleLock.withLock {
            lock.withLock { Self.resolvedSocketAttachmentEpoch(environmentID: environmentID, socketID: socketID, fence: socketFence) }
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
        let scopeID = Self.boundedSubscriptionScopeID(environmentID: environmentID, topic: topic, paramsJSON: paramsJSON)
        do {
            let outbound = try handle.rpc().subscribe(
                scopeId: scopeID,
                socketId: socketID,
                attachmentEpoch: epoch,
                topic: FfiStreamTopic(environmentId: environmentID, topic: topic, cursor: cursor),
                paramsJson: paramsJSON
            )
            if topic == "subscribe_thread" { noteThreadSubscription(outbound.subscriptionId, scopeID: scopeID) }
            try handle.sendText(socketId: socketID, text: outbound.payloadJson)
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
            nodeId: request.nodeID, remoteNoisePubB64: request.remoteNoisePubB64, localNoiseKeyB64: request.localNoiseKeyB64,
            relays: request.relays, direct: request.direct, service: request.service, timeoutMs: UInt64(request.timeoutMs)
        )
        let opened = try pairingService.pairOpen(dial: dial, inviteSecretB64: request.secretB64)
        return PenPairingOpenedRecord(handleID: opened.pairingId, sasCode: opened.code, peerAddress: nil, sasB64: opened.sasB64)
    }

    public func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        let resp = try pairingService.pairRequest(pairingId: handleID, method: method, path: path, body: bodyText ?? "", timeoutMs: UInt64(timeoutMs))
        return PenPairingHttpResponse(status: resp.status, bodyText: resp.body)
    }

    public func pairClose(handleID: String) { pairingService.pairClose(pairingId: handleID) }
    public func syncSupervisorHomeHost(_ environmentID: String?) {
        do { try handle.supervisor().setHomeHost(environmentId: environmentID) }
        catch { GoatCoreLog.warning("SupervisorHandle.setHomeHost failed: \(error)") }
    }
    public func syncSupervisorFocusHost(_ environmentID: String?, nowMs: UInt64) {
        do { try handle.supervisor().focusHost(environmentId: environmentID, nowMs: nowMs) }
        catch { GoatCoreLog.warning("SupervisorHandle.focusHost failed: \(error)") }
    }
    public func syncSupervisorDisconnectHost(_ environmentID: String) {
        do { try handle.supervisor().requestDisconnect(environmentId: environmentID) }
        catch { GoatCoreLog.warning("SupervisorHandle.requestDisconnect(\(environmentID)) failed: \(error)") }
    }
    public func syncSupervisorTick(nowMs: UInt64) {
        do { try handle.supervisor().tick(nowMs: nowMs) }
        catch { GoatCoreLog.warning("SupervisorHandle.tick failed: \(error)") }
    }
}

extension UniFFINativeClientBridge: PenRoamingBridgeProtocol {
    public func penForgetPaths() { GoatClientCore.penForgetPaths() }
    @discardableResult public func penRetireTunnels() -> UInt32 { GoatClientCore.penRetireTunnels() }
    @discardableResult public func penRetireStaleTunnels() -> UInt32? { GoatClientCore.penRetireStaleTunnels().tunnelsRetired }
    public func evictIdleHttpSessions() { _ = lock.withLock { penHttpMediaStorage }?.evict() }
    public func noteDirectHintNetworkChanged() { handle.penTransport().directHintCache()?.noteNetworkChanged() }

    @discardableResult
    public func cancelPendingSocketOpen(socketID: String, generation: UInt64) -> Bool {
        PendingSocketGenerationAssociation.tracker(for: self).remove(socketID: socketID)
        ffiLifecycleLock.withLock { lock.withLock { socketFence.markClosed(environmentID: nil, socketID: socketID) } }
        return (try? handle.penTransport().cancelOpen(socketId: socketID, generation: generation)) ?? false
    }

    public func isSocketOnRelay(socketID: String) -> Bool {
        if let info = try? handle.managedSocketInfo(socketId: socketID) { return info.path == .relay }
        return handle.penTransport().socketPath(socketId: socketID) == .relay
    }
}
#else
extension UniFFINativeClientBridge: PenRoamingBridgeProtocol {
    public func penForgetPaths() {}
    @discardableResult public func penRetireTunnels() -> UInt32 { 0 }
    @discardableResult public func penRetireStaleTunnels() -> UInt32? { nil }
    public func noteDirectHintNetworkChanged() {}
    @discardableResult public func cancelPendingSocketOpen(socketID: String, generation: UInt64) -> Bool { false }
    public func isSocketOnRelay(socketID: String) -> Bool { false }
}
#endif
