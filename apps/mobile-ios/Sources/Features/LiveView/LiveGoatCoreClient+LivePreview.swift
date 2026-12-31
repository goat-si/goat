import Foundation

// MARK: - LiveGoatCoreClient Browser & Desktop Live View Relay

extension LiveGoatCoreClient: GoatCoreLivePreviewProviding, GoatCoreLivePreviewCalling {
    public func makeLiveSurfaceClients() -> LiveSurfaceClients {
        LiveSurfaceClients(
            device: LiveDevicePreviewClient(client: self),
            browser: LiveRemoteBrowserService(client: self)
        )
    }

    public func liveViewCapabilities(environmentID: String?) async throws -> RemoteBrowserCapabilities {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID)
        _ = try requireLiveViewSocket(for: envID)
        return frames.livePreview.capabilities(for: envID, isConnected: true)
    }

    public func liveViewAccess(environmentID: String?, surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID)
        _ = try requireLiveViewSocket(for: envID)
        return frames.livePreview.browserLiveAccess(for: envID, surface: surface)
    }

    public func liveViewSessionStates(environmentID: String?) -> AsyncStream<RemoteBrowserSessionState> {
        guard let envID = try? resolveLivePreviewTransportEnvironmentID(explicit: environmentID) else {
            return AsyncStream { $0.yield(.disconnected); $0.finish() }
        }
        return frames.livePreview.subscribeSessionStates(environmentID: envID)
    }

    public func liveViewListBrowserTabs(environmentID: String?, threadID: String) async throws -> [RemoteBrowserTab] {
        let target = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        _ = try requireLiveViewSocket(for: target.transportEnvironmentID)
        ensureLivePreviewThreadSubscribed(target: target)
        return frames.livePreview.browserTabs(
            environmentID: target.transportEnvironmentID,
            rawThreadID: target.rawThreadID,
            remoteNodeID: target.remoteMachine?.nodeID
        )
    }

    public func liveViewBrowserTabUpdates(environmentID: String?, threadID: String) -> AsyncStream<[RemoteBrowserTab]> {
        guard let target = try? resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID) else {
            return AsyncStream { $0.finish() }
        }
        ensureLivePreviewThreadSubscribed(target: target)
        return frames.livePreview.subscribeBrowserTabs(
            environmentID: target.transportEnvironmentID,
            rawThreadID: target.rawThreadID,
            remoteNodeID: target.remoteMachine?.nodeID
        )
    }

    public func liveViewSubscribePreviewFrames(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?,
        maxFps: Int?
    ) -> AsyncStream<RemoteBrowserFrameEvent> {
        guard let target = try? resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID) else {
            return AsyncStream { $0.yield(.unavailable(reason: "disconnected")); $0.finish() }
        }
        let envID = target.transportEnvironmentID
        let rawThreadID = target.rawThreadID
        let remoteMachine = target.remoteMachine
        let activeTab = tabID?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty

        final class ActivePreviewSubBox: @unchecked Sendable {
            private let lock = NSLock()
            private var subID: String?
            private var socketID: String?
            private var generation: UInt64?

            func take() -> (String?, String?) {
                lock.withLock {
                    defer { subID = nil; socketID = nil; generation = nil }
                    return (subID, socketID)
                }
            }
            func set(subID: String, socketID: String, generation: UInt64?) {
                lock.withLock { self.subID = subID; self.socketID = socketID; self.generation = generation }
            }
            func attachedGeneration() -> UInt64? { lock.withLock { generation } }
        }

        // A fast stream keeps only the newest picture, so a slow phone skips pictures and stays on time.
        return AsyncStream(bufferingPolicy: .bufferingNewest(maxFps == nil ? 8 : 1)) { continuation in
            let subBox = ActivePreviewSubBox()
            let tearDownCurrent: @Sendable () -> Void = { [weak self] in
                let (prevSub, prevSocket) = subBox.take()
                guard let prevSub else { return }
                self?.frames.livePreview.unregisterFrameSubscriber(subID: prevSub)
                if let prevSocket {
                    let unsub = LiveGoatCoreClientProjections.encodeJSON(["type": "unsubscribe", "subId": prevSub])
                    try? self?.bridge.sendRawText(socketID: prevSocket, text: unsub)
                }
            }
            let attachCurrent: @Sendable (UInt64?) -> Void = { [weak self] expectedGen in
                guard let self else { return }
                tearDownCurrent()
                guard let socketID = try? self.requireAttachedSocket(for: envID) else {
                    continuation.yield(.unavailable(reason: "disconnected"))
                    return
                }
                let subID = "sub-preview-\(UUID().uuidString)"
                self.frames.livePreview.registerFrameSubscriber(
                    subID: subID,
                    environmentID: envID,
                    surface: surface,
                    targetID: activeTab ?? rawThreadID,
                    continuation: continuation
                )
                var frame: [String: Any] = [
                    "type": "subscribe_preview_frames",
                    "subId": subID,
                    "threadId": rawThreadID,
                    "surface": surface == .browser ? "browser" : "desktop",
                    "maxWidth": 960,
                    "frameIntervalMs": 200,
                ]
                if let remoteMachine { frame["machine"] = remoteMachine.wireObject }
                if surface == .browser, let activeTab { frame["tabId"] = activeTab }
                if let maxFps { frame["frameCap"] = ["maxFps": maxFps] }
                do {
                    try self.bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(frame))
                    subBox.set(subID: subID, socketID: socketID, generation: expectedGen ?? self.frames.livePreview.currentSessionGeneration(for: envID))
                } catch {
                    self.frames.livePreview.unregisterFrameSubscriber(subID: subID)
                    continuation.yield(.unavailable(reason: "disconnected"))
                }
            }

            attachCurrent(self.frames.livePreview.currentSessionGeneration(for: envID))
            let sessionStream = self.frames.livePreview.subscribeSessionStates(environmentID: envID)
            let reconnectTask = Task {
                for await state in sessionStream {
                    if Task.isCancelled { break }
                    switch state {
                    case .connected(let gen):
                        if subBox.attachedGeneration() != gen { attachCurrent(gen) }
                    case .disconnected:
                        tearDownCurrent()
                        continuation.yield(.unavailable(reason: "disconnected"))
                    }
                }
            }
            continuation.onTermination = { _ in reconnectTask.cancel(); tearDownCurrent() }
        }
    }

    public func liveViewControlUpdates(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) -> AsyncStream<RemoteBrowserControlState?> {
        guard let target = try? resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID) else {
            return AsyncStream { $0.finish() }
        }
        return frames.livePreview.subscribeControlUpdates(
            environmentID: target.transportEnvironmentID,
            rawThreadID: target.rawThreadID,
            surface: surface,
            tabID: tabID,
            remoteNodeID: target.remoteMachine?.nodeID
        )
    }

    public func liveViewTakeControl(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) async throws -> RemoteBrowserControlState? {
        try await performLiveViewControlRPC(
            environmentID: environmentID, surface: surface, threadID: threadID, tabID: tabID, method: "live_view_take_control"
        )
    }

    public func liveViewReleaseControl(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) async throws -> RemoteBrowserControlState? {
        try await performLiveViewControlRPC(
            environmentID: environmentID, surface: surface, threadID: threadID, tabID: tabID, method: "live_view_release_control"
        )
    }

    private func performLiveViewControlRPC(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?,
        method: String
    ) async throws -> RemoteBrowserControlState? {
        let target = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        var params: [String: Any] = ["threadId": target.rawThreadID, "surface": surface == .browser ? "browser" : "desktop"]
        if let machineWire = target.remoteMachine?.wireObject { params["machine"] = machineWire }
        if surface == .browser, let tabID, !tabID.isEmpty { params["tabId"] = tabID }
        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: target.transportEnvironmentID,
                method: method,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            return Self.extractControlState(from: raw)
        } catch {
            throw Self.mapLiveViewError(error)
        }
    }

    @discardableResult
    public func liveViewSendInput(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?,
        event: RemoteBrowserInputEvent,
        session: UInt64?
    ) async throws -> UInt64 {
        let target = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        let envID = target.transportEnvironmentID
        let socketID = try requireLiveViewSocket(for: envID)
        let currentGen = frames.livePreview.currentSessionGeneration(for: envID)
            ?? lock.withLock { socketGenerationByEnv[envID] ?? 1 }
        if let expectedSession = session, expectedSession != currentGen {
            throw RemoteBrowserServiceError.disconnected
        }
        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "surface": surface == .browser ? "browser" : "desktop",
            "event": Self.encodeLiveViewInputEvent(event),
        ]
        if let machineWire = target.remoteMachine?.wireObject { params["machine"] = machineWire }
        if surface == .browser, let tabID, !tabID.isEmpty { params["tabId"] = tabID }
        do {
            // `ClientFrame::LiveViewInput` takes `reqId` ONLY (NO `clientRequestId` per schema).
            _ = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: "live_view_input",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: nil,
                expectedSocketID: socketID
            )
            return currentGen
        } catch {
            throw Self.mapLiveViewError(error)
        }
    }

    public func liveViewNavigate(
        environmentID: String?,
        threadID: String,
        tabID: String?,
        url: String
    ) async throws -> RemoteBrowserControlState? {
        try await performLiveViewNavigate(environmentID: environmentID, threadID: threadID, tabID: tabID, url: url, openNewTab: false)
    }

    func performLiveViewNavigate(
        environmentID: String?, threadID: String, tabID: String?, url: String, openNewTab: Bool
    ) async throws -> RemoteBrowserControlState? {
        let target = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        var params: [String: Any] = ["threadId": target.rawThreadID, "url": url, "openNewTab": openNewTab]
        if let machineWire = target.remoteMachine?.wireObject { params["machine"] = machineWire }
        if let tabID, !tabID.isEmpty { params["tabId"] = tabID }
        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: target.transportEnvironmentID,
                method: "live_view_navigate",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            return Self.extractControlState(from: raw)
        } catch {
            throw Self.mapLiveViewError(error)
        }
    }

    public func liveViewStopComputerUse(environmentID: String?, surface: RemoteBrowserSurface, reason: String) async throws {
        try await liveViewStopComputerUse(environmentID: environmentID, surface: surface, threadID: nil, reason: reason)
    }

    public func liveViewStopComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String?,
        reason: String
    ) async throws {
        _ = surface
        let (transportEnvID, remoteMachineWire): (String, [String: Any]?)
        if let threadID, !threadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let target = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
            (transportEnvID, remoteMachineWire) = (target.transportEnvironmentID, target.remoteMachine?.wireObject)
        } else {
            let resolved = try resolveLivePreviewEnvironmentOnly(explicit: environmentID)
            (transportEnvID, remoteMachineWire) = (resolved.transportEnvironmentID, resolved.remoteMachine?.wireObject)
        }
        var params: [String: Any] = [:]
        let cleaned = reason.trimmingCharacters(in: .whitespacesAndNewlines)
        if !cleaned.isEmpty { params["reason"] = String(cleaned.prefix(512)) }
        if let remoteMachineWire { params["machine"] = remoteMachineWire }
        do {
            _ = try await performCanonicalRPCWithStructuredError(
                environmentID: transportEnvID,
                method: "stop_computer_use",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
        } catch {
            throw Self.mapLiveViewError(error)
        }
    }

    // MARK: - Target Resolution & Encoding Helpers

    struct LivePreviewTarget: Sendable {
        let transportEnvironmentID: String
        let rawThreadID: String
        let remoteMachine: RemoteMachineWireTarget?
    }

    func resolveLivePreviewTransportEnvironmentID(explicit: String?) throws -> String {
        try resolveLivePreviewEnvironmentOnly(explicit: explicit).transportEnvironmentID
    }

    func resolveLivePreviewEnvironmentOnly(
        explicit: String?
    ) throws -> (transportEnvironmentID: String, remoteMachine: RemoteMachineWireTarget?) {
        let trimmed = explicit?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let trimmed, !trimmed.isEmpty,
           lock.withLock({ pairedMachines[trimmed] == nil }),
           let peer = frames.catalog.fleetPeer(nodeID: trimmed) {
            return (peer.transportEnvironmentID, RemoteMachineWireTarget(nodeID: peer.nodeID, name: Self.sanitizedMediaMachineName(peer.label, fallback: peer.nodeID)))
        }
        return (try resolveEnvironmentID(explicit: trimmed), nil)
    }

    func resolveLivePreviewTarget(explicitEnvironmentID: String?, threadID: String) throws -> LivePreviewTarget {
        let trimmedExplicit = explicitEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let remoteParsed = LiveSurfaceThreadIds.parseRemoteMachineThread(threadID) {
            let scopedHint = HostScopedThreadID.parse(threadID)?.environmentID
            if let peer = frames.catalog.fleetPeer(nodeID: remoteParsed.nodeId) {
                return LivePreviewTarget(
                    transportEnvironmentID: peer.transportEnvironmentID,
                    rawThreadID: remoteParsed.rawThreadId,
                    remoteMachine: RemoteMachineWireTarget(nodeID: peer.nodeID, name: Self.sanitizedMediaMachineName(peer.label, fallback: peer.nodeID))
                )
            }
            let preferred = [trimmedExplicit, scopedHint].compactMap { $0 }.first { candidate in
                !candidate.isEmpty && lock.withLock { pairedMachines[candidate] != nil }
            }
            return LivePreviewTarget(
                transportEnvironmentID: try resolveEnvironmentID(explicit: preferred),
                rawThreadID: remoteParsed.rawThreadId,
                remoteMachine: RemoteMachineWireTarget(nodeID: remoteParsed.nodeId, name: Self.sanitizedMediaMachineName(remoteParsed.nodeId, fallback: remoteParsed.nodeId))
            )
        }
        if let card = frames.threadList.lifecycleRecord(forScopedID: threadID) {
            let remote = card.remoteMachineNodeID.map { RemoteMachineWireTarget(nodeID: $0, name: Self.sanitizedMediaMachineName(card.remoteMachineName ?? $0, fallback: $0)) }
            return LivePreviewTarget(transportEnvironmentID: card.transportEnvironmentID, rawThreadID: card.rawThreadID, remoteMachine: remote)
        }
        if let parsed = HostScopedThreadID.parse(threadID) {
            let candidate = (trimmedExplicit?.isEmpty == false) ? trimmedExplicit! : parsed.environmentID
            let resolved = try resolveLivePreviewEnvironmentOnly(explicit: candidate)
            return LivePreviewTarget(transportEnvironmentID: resolved.transportEnvironmentID, rawThreadID: parsed.threadID, remoteMachine: resolved.remoteMachine)
        }
        let resolved = try resolveLivePreviewEnvironmentOnly(explicit: trimmedExplicit)
        let raw = HostScopedThreadID.rawThreadID(from: threadID)
        let scoped = HostScopedThreadID.format(environmentID: resolved.transportEnvironmentID, threadID: raw)
        if resolved.remoteMachine == nil,
           let card = frames.threadList.lifecycleRecord(forScopedID: scoped),
           let remoteNode = card.remoteMachineNodeID {
            return LivePreviewTarget(
                transportEnvironmentID: card.transportEnvironmentID,
                rawThreadID: card.rawThreadID,
                remoteMachine: RemoteMachineWireTarget(nodeID: remoteNode, name: Self.sanitizedMediaMachineName(card.remoteMachineName ?? remoteNode, fallback: remoteNode))
            )
        }
        return LivePreviewTarget(transportEnvironmentID: resolved.transportEnvironmentID, rawThreadID: raw, remoteMachine: resolved.remoteMachine)
    }

    private func ensureLivePreviewThreadSubscribed(target: LivePreviewTarget) {
        // One subscription per thread, shared with its screen, which reads the first page before it.
        ensureThreadSubscribed(
            environmentID: target.transportEnvironmentID, rawThreadID: target.rawThreadID, remoteMachineWire: target.remoteMachine?.wireObject
        )
    }

    private func requireLiveViewSocket(for environmentID: String) throws -> String {
        do { return try requireAttachedSocket(for: environmentID) }
        catch { throw RemoteBrowserServiceError.disconnected }
    }

    static func encodeLiveViewInputEvent(_ event: RemoteBrowserInputEvent) -> [String: Any] {
        switch event {
        case let .mouse(action, x, y, button, buttons, clickCount, modifiers):
            return ["type": "mouse", "action": action.rawValue, "x": x, "y": y, "button": button.rawValue, "buttons": buttons, "clickCount": clickCount, "modifiers": modifiers]
        case let .wheel(x, y, deltaX, deltaY, modifiers):
            return ["type": "wheel", "x": x, "y": y, "deltaX": deltaX, "deltaY": deltaY, "modifiers": modifiers]
        case let .key(action, key):
            var obj: [String: Any] = [
                "type": "key", "action": action.rawValue, "key": key.rawValue, "code": key.rawValue, "keyCode": key.keyCode, "modifiers": 0,
            ]
            if action == .down, let text = key.text { obj["text"] = text }
            return obj
        case let .text(value): return ["type": "text", "text": value]
        case let .history(direction): return ["type": "history", "direction": direction.rawValue]
        case let .reload(ignoreCache):
            var obj: [String: Any] = ["type": "reload"]
            if let ignoreCache { obj["ignoreCache"] = ignoreCache }
            return obj
        }
    }

    private static func extractControlState(from raw: String?) -> RemoteBrowserControlState? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return nil }
        return LivePreviewRelayBroker.parseControlState((root["liveViewControl"] as? [String: Any]) ?? root)
    }

    static func mapLiveViewError(_ error: any Error) -> RemoteBrowserServiceError {
        if let existing = error as? RemoteBrowserServiceError { return existing }
        if let structured = error as? LiveStructuredRPCError { return .refused(reason: structured.reason, message: structured.message) }
        if case GoatCoreError.environmentOffline = error { return .disconnected }
        let msg = error.localizedDescription
        let lower = error.englishDescription.lowercased()
        for reason in ["live_access_off", "live_access_view_only", "live_access_revoked", "permission_denied", "not_authorized", "not_available", "not_in_control", "unsupported"] where lower.contains(reason) {
            return .refused(reason: reason, message: msg)
        }
        return (lower.contains("offline") || lower.contains("not connected") || lower.contains("socket")) ? .disconnected : .failed(msg)
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
