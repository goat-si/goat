import Foundation

/// Thread-safe broker for live browser/desktop preview frames, tab ownership, control-lease
/// revocations, host capabilities, and `remoteLiveAccess` modes arriving on the Pen WebSocket.
final class LivePreviewRelayBroker: @unchecked Sendable {
    private struct EnvState {
        var phoneHelloReceived = false
        var capabilities: Set<String> = []
        var canOperate = false
        var liveAccessCapable = false
        var devicesAccess: DeviceLiveAccessMode = .control
        var desktopAccess: DeviceLiveAccessMode = .control
        var browserAccess: DeviceLiveAccessMode = .control
        var emergencyStopped = false
        var sessionGeneration: UInt64 = 0
        var isConnected = false
    }

    private struct TabEntry {
        let owner: RemoteBrowserTabOwner
        let sequence: UInt64
    }

    private struct FrameSubscriber {
        let environmentID: String
        let continuation: AsyncStream<RemoteBrowserFrameEvent>.Continuation
    }

    private struct ControlSubscriber {
        let tabID: String?
        let continuation: AsyncStream<RemoteBrowserControlState?>.Continuation
    }

    private let lock = NSLock()
    private var envStates: [String: EnvState] = [:]
    private var sessionSubscribers: [String: [UUID: AsyncStream<RemoteBrowserSessionState>.Continuation]] = [:]
    private var browserTabsByEnvThread: [String: [String: TabEntry]] = [:]
    private var tabSubscribersByEnvThread: [String: [UUID: AsyncStream<[RemoteBrowserTab]>.Continuation]] = [:]
    private var frameSubscribersBySubID: [String: FrameSubscriber] = [:]
    private var controlSubscribersByKey: [String: [UUID: ControlSubscriber]] = [:]
    private var cachedDevicesByEnv: [String: [String: DeviceSummaryRecord]] = [:]

    private static func envThreadKey(_ environmentID: String, _ rawThreadID: String) -> String {
        "\(environmentID)::\(rawThreadID)"
    }

    private static func controlKey(
        _ environmentID: String,
        _ rawThreadID: String,
        _ surface: RemoteBrowserSurface
    ) -> String {
        let surfaceWire = surface == .browser ? "browser" : "desktop"
        return "\(environmentID)::\(rawThreadID)::\(surfaceWire)"
    }

    // MARK: - Inbound Host Frames

    func handleFrame(_ frameType: String, root: [String: Any], environmentID: String) {
        switch frameType {
        case "phone_hello":
            let helloObj = root["hello"] as? [String: Any]
            let rawCaps = (helloObj?["capabilities"] as? [String])
                ?? (root["capabilities"] as? [String])
                ?? []
            let caps = Set(rawCaps)
            let hasScopesKey = root.keys.contains("scopes")
            let scopes = root["scopes"] as? [String]
            let canOperate: Bool = if hasScopesKey {
                scopes?.contains("orchestration:operate") ?? false
            } else {
                true
            }
            let (gen, subs): (UInt64, [AsyncStream<RemoteBrowserSessionState>.Continuation]) = lock.withLock {
                var st = envStates[environmentID] ?? EnvState()
                st.phoneHelloReceived = true
                st.capabilities = caps
                st.canOperate = canOperate
                st.liveAccessCapable = caps.contains("live_access/1")
                st.sessionGeneration &+= 1
                if st.sessionGeneration == 0 { st.sessionGeneration = 1 }
                st.isConnected = true
                envStates[environmentID] = st
                return (st.sessionGeneration, Array((sessionSubscribers[environmentID] ?? [:]).values))
            }
            for sub in subs {
                sub.yield(.connected(generation: gen))
            }

        case "settings":
            if let machine = root["machine"], !(machine is NSNull) { return }
            guard let settingsObj = root["settings"] as? [String: Any],
                  let accessObj = settingsObj["remoteLiveAccess"] as? [String: Any] else { return }
            let devices = Self.parseLiveAccessMode(accessObj["devices"])
            let desktop = Self.parseLiveAccessMode(accessObj["desktop"])
            let browser = Self.parseLiveAccessMode(accessObj["browser"])
            lock.withLock {
                var st = envStates[environmentID] ?? EnvState()
                if let devices { st.devicesAccess = devices }
                if let desktop { st.desktopAccess = desktop }
                if let browser { st.browserAccess = browser }
                envStates[environmentID] = st
            }

        case "computer_use_state":
            let stopped = (root["emergencyStopped"] as? Bool) ?? false
            lock.withLock {
                var st = envStates[environmentID] ?? EnvState()
                st.emergencyStopped = stopped
                envStates[environmentID] = st
            }

        case "browser_tab_owner":
            // Strict per-host isolation: ignore relayed remote-machine owner frames on this transport.
            if let machine = root["machine"], !(machine is NSNull) { return }
            guard let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !rawThreadID.isEmpty,
                  let tabID = (root["tabId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !tabID.isEmpty else { return }
            let closed = (root["closed"] as? Bool) ?? false
            let seq = LiveGoatCoreClientProjections.uint64Value(root["sequence"]) ?? 0
            let ownerWire = ((root["owner"] as? String) ?? "").lowercased()
            let owner: RemoteBrowserTabOwner = (ownerWire == "agent") ? .agent : .person
            let key = Self.envThreadKey(environmentID, rawThreadID)
            let (tabs, subs): ([RemoteBrowserTab], [AsyncStream<[RemoteBrowserTab]>.Continuation]) = lock.withLock {
                var map = browserTabsByEnvThread[key] ?? [:]
                if let existing = map[tabID], seq < existing.sequence {
                    return ([], [])
                }
                if closed {
                    map.removeValue(forKey: tabID)
                } else {
                    map[tabID] = TabEntry(owner: owner, sequence: seq)
                }
                browserTabsByEnvThread[key] = map
                let sorted = Self.sortedTabsLocked(map)
                return (sorted, Array((tabSubscribersByEnvThread[key] ?? [:]).values))
            }
            for sub in subs {
                sub.yield(tabs)
            }

        case "browser_tab_owners_caught_up":
            guard let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !rawThreadID.isEmpty else { return }
            let key = Self.envThreadKey(environmentID, rawThreadID)
            let (tabs, subs): ([RemoteBrowserTab], [AsyncStream<[RemoteBrowserTab]>.Continuation]) = lock.withLock {
                let sorted = Self.sortedTabsLocked(browserTabsByEnvThread[key] ?? [:])
                return (sorted, Array((tabSubscribersByEnvThread[key] ?? [:]).values))
            }
            for sub in subs {
                sub.yield(tabs)
            }

        case "preview_frame":
            guard let subID = (root["subId"] as? String), !subID.isEmpty,
                  let eventObj = root["event"] as? [String: Any] else { return }
            let subscriber: FrameSubscriber? = lock.withLock { frameSubscribersBySubID[subID] }
            guard let subscriber, subscriber.environmentID == environmentID else { return }
            if let event = Self.parsePreviewFrameEvent(eventObj, tabID: root["tabId"] as? String) {
                subscriber.continuation.yield(event)
            }

        case "live_view_control_changed":
            if let machine = root["machine"], !(machine is NSNull) { return }
            guard let controlObj = root["control"] as? [String: Any],
                  let rawThreadID = (controlObj["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !rawThreadID.isEmpty,
                  let parsed = Self.parseControlState(controlObj) else { return }
            let surface: RemoteBrowserSurface = ((controlObj["surface"] as? String)?.lowercased() == "desktop")
                ? .desktop : .browser
            let key = Self.controlKey(environmentID, rawThreadID, surface)
            let targets: [AsyncStream<RemoteBrowserControlState?>.Continuation] = lock.withLock {
                (controlSubscribersByKey[key] ?? [:]).values.compactMap { sub in
                    if let subTab = sub.tabID, let stateTab = parsed.tabId, subTab != stateTab {
                        return nil
                    }
                    return sub.continuation
                }
            }
            for cont in targets {
                cont.yield(parsed)
            }

        case "error":
            guard let subID = (root["subId"] as? String), !subID.isEmpty else { return }
            let subscriber: FrameSubscriber? = lock.withLock { frameSubscribersBySubID[subID] }
            guard let subscriber, subscriber.environmentID == environmentID else { return }
            let code = (root["code"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "load_failed"
            subscriber.continuation.yield(.unavailable(reason: code))

        default:
            break
        }
    }

    func handleDisconnected(environmentID: String) {
        let prefix = "\(environmentID)::"
        let (sessionSubs, frameSubs, controlSubs): (
            [AsyncStream<RemoteBrowserSessionState>.Continuation],
            [AsyncStream<RemoteBrowserFrameEvent>.Continuation],
            [AsyncStream<RemoteBrowserControlState?>.Continuation]
        ) = lock.withLock {
            var st = envStates[environmentID] ?? EnvState()
            st.isConnected = false
            envStates[environmentID] = st

            for key in Array(browserTabsByEnvThread.keys) where key.hasPrefix(prefix) {
                browserTabsByEnvThread.removeValue(forKey: key)
            }
            let sSubs = Array((sessionSubscribers[environmentID] ?? [:]).values)
            let fSubs = frameSubscribersBySubID.values
                .filter { $0.environmentID == environmentID }
                .map(\.continuation)
            var cSubs: [AsyncStream<RemoteBrowserControlState?>.Continuation] = []
            for (key, map) in controlSubscribersByKey where key.hasPrefix(prefix) {
                cSubs.append(contentsOf: map.values.map(\.continuation))
            }
            return (sSubs, fSubs, cSubs)
        }
        for sub in sessionSubs { sub.yield(.disconnected) }
        for sub in frameSubs { sub.yield(.unavailable(reason: "disconnected")) }
        for sub in controlSubs { sub.yield(nil) }
    }

    func clearEnvironment(_ environmentID: String) {
        handleDisconnected(environmentID: environmentID)
        lock.withLock {
            envStates.removeValue(forKey: environmentID)
            cachedDevicesByEnv.removeValue(forKey: environmentID)
        }
    }

    // MARK: - Queries & Subscriptions

    func capabilities(for environmentID: String, isConnected: Bool) -> RemoteBrowserCapabilities {
        lock.withLock {
            guard isConnected, let st = envStates[environmentID], st.phoneHelloReceived else {
                return RemoteBrowserCapabilities(wire: [], canOperate: false)
            }
            let hasBrowserFrames = st.capabilities.contains("browser_preview_frames")
                || st.capabilities.contains("preview_frames")
            let hasLiveControl = st.capabilities.contains("live_view_control")
                || st.capabilities.contains("desktop_live_view_control")
            let hasStop = st.capabilities.contains("computer_use_stop")
            return RemoteBrowserCapabilities(
                previewFrames: hasBrowserFrames,
                liveControl: hasLiveControl,
                computerUseStop: hasStop,
                canOperate: st.canOperate
            )
        }
    }

    func browserLiveAccess(for environmentID: String, surface: RemoteBrowserSurface) -> RemoteBrowserLiveAccess {
        lock.withLock {
            guard let st = envStates[environmentID] else { return .watchAndControl }
            let mode = (surface == .browser) ? st.browserAccess : st.desktopAccess
            switch mode {
            case .off: return .off
            case .view: return .viewOnly
            case .control: return .watchAndControl
            }
        }
    }

    func deviceLiveAccess(for environmentID: String, isConnected: Bool) -> DeviceLiveAccessReading {
        lock.withLock {
            guard isConnected else { return .unavailable }
            guard let st = envStates[environmentID], st.phoneHelloReceived else { return .loading }
            guard st.liveAccessCapable else { return .unsupported }
            return .supported(st.devicesAccess)
        }
    }

    func currentSessionGeneration(for environmentID: String) -> UInt64? {
        lock.withLock {
            guard let st = envStates[environmentID], st.isConnected, st.sessionGeneration > 0 else { return nil }
            return st.sessionGeneration
        }
    }

    func browserTabs(environmentID: String, rawThreadID: String) -> [RemoteBrowserTab] {
        lock.withLock {
            Self.sortedTabsLocked(browserTabsByEnvThread[Self.envThreadKey(environmentID, rawThreadID)] ?? [:])
        }
    }

    func recordDeviceSnapshot(environmentID: String, devices: [DeviceSummaryRecord]) {
        lock.withLock {
            var map: [String: DeviceSummaryRecord] = [:]
            for device in devices {
                map[ThreadDevicePreviews.key(hostId: device.hostId, deviceId: device.id)] = device
            }
            cachedDevicesByEnv[environmentID] = map
        }
    }

    func cachedDevice(environmentID: String, deviceKey: String) -> DeviceSummaryRecord? {
        lock.withLock { cachedDevicesByEnv[environmentID]?[deviceKey] }
    }

    func subscribeSessionStates(environmentID: String) -> AsyncStream<RemoteBrowserSessionState> {
        let token = UUID()
        return AsyncStream(bufferingPolicy: .bufferingNewest(8)) { continuation in
            let initial: RemoteBrowserSessionState? = self.lock.withLock {
                var map = self.sessionSubscribers[environmentID] ?? [:]
                map[token] = continuation
                self.sessionSubscribers[environmentID] = map
                guard let st = self.envStates[environmentID] else { return nil }
                return st.isConnected && st.sessionGeneration > 0
                    ? .connected(generation: st.sessionGeneration)
                    : .disconnected
            }
            if let initial {
                continuation.yield(initial)
            }
            continuation.onTermination = { [weak self] _ in
                self?.lock.withLock {
                    self?.sessionSubscribers[environmentID]?.removeValue(forKey: token)
                    if self?.sessionSubscribers[environmentID]?.isEmpty == true {
                        self?.sessionSubscribers.removeValue(forKey: environmentID)
                    }
                }
            }
        }
    }

    func subscribeBrowserTabs(environmentID: String, rawThreadID: String) -> AsyncStream<[RemoteBrowserTab]> {
        let token = UUID()
        let key = Self.envThreadKey(environmentID, rawThreadID)
        return AsyncStream(bufferingPolicy: .bufferingNewest(16)) { continuation in
            let initial: [RemoteBrowserTab] = self.lock.withLock {
                var map = self.tabSubscribersByEnvThread[key] ?? [:]
                map[token] = continuation
                self.tabSubscribersByEnvThread[key] = map
                return Self.sortedTabsLocked(self.browserTabsByEnvThread[key] ?? [:])
            }
            continuation.yield(initial)
            continuation.onTermination = { [weak self] _ in
                self?.lock.withLock {
                    self?.tabSubscribersByEnvThread[key]?.removeValue(forKey: token)
                    if self?.tabSubscribersByEnvThread[key]?.isEmpty == true {
                        self?.tabSubscribersByEnvThread.removeValue(forKey: key)
                    }
                }
            }
        }
    }

    func registerFrameSubscriber(
        subID: String,
        environmentID: String,
        continuation: AsyncStream<RemoteBrowserFrameEvent>.Continuation
    ) {
        lock.withLock {
            frameSubscribersBySubID[subID] = FrameSubscriber(environmentID: environmentID, continuation: continuation)
        }
    }

    func unregisterFrameSubscriber(subID: String) {
        lock.withLock {
            _ = frameSubscribersBySubID.removeValue(forKey: subID)
        }
    }

    func subscribeControlUpdates(
        environmentID: String,
        rawThreadID: String,
        surface: RemoteBrowserSurface,
        tabID: String?
    ) -> AsyncStream<RemoteBrowserControlState?> {
        let token = UUID()
        let key = Self.controlKey(environmentID, rawThreadID, surface)
        return AsyncStream(bufferingPolicy: .bufferingNewest(16)) { continuation in
            self.lock.withLock {
                var map = self.controlSubscribersByKey[key] ?? [:]
                map[token] = ControlSubscriber(tabID: tabID, continuation: continuation)
                self.controlSubscribersByKey[key] = map
            }
            continuation.onTermination = { [weak self] _ in
                self?.lock.withLock {
                    self?.controlSubscribersByKey[key]?.removeValue(forKey: token)
                    if self?.controlSubscribersByKey[key]?.isEmpty == true {
                        self?.controlSubscribersByKey.removeValue(forKey: key)
                    }
                }
            }
        }
    }

    // MARK: - Parsing Helpers

    private static func sortedTabsLocked(_ map: [String: TabEntry]) -> [RemoteBrowserTab] {
        RemoteBrowserTabs.sorted(map.map { RemoteBrowserTab(id: $0.key, owner: $0.value.owner) })
    }

    private static func parseLiveAccessMode(_ raw: Any?) -> DeviceLiveAccessMode? {
        guard let str = (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() else {
            return nil
        }
        return DeviceLiveAccessMode(rawValue: str)
    }

    static func parseControlState(_ obj: [String: Any]) -> RemoteBrowserControlState? {
        guard let controllerStr = obj["controller"] as? String else { return nil }
        let tabID = (obj["tabId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let canOperate = (obj["canOperate"] as? Bool) ?? false
        let generation = LiveGoatCoreClientProjections.uint64Value(obj["generation"]).map(Int.init) ?? 0
        let viewportWidth = LiveGoatCoreClientProjections.uint64Value(obj["viewportWidth"]).map(Int.init)
        let viewportHeight = LiveGoatCoreClientProjections.uint64Value(obj["viewportHeight"]).map(Int.init)
        return RemoteBrowserControlState(
            tabId: tabID,
            controller: RemoteBrowserController(wire: controllerStr),
            canOperate: canOperate,
            generation: generation,
            viewportWidth: viewportWidth,
            viewportHeight: viewportHeight
        )
    }

    static func parsePreviewFrameEvent(_ eventObj: [String: Any], tabID: String?) -> RemoteBrowserFrameEvent? {
        guard let eventType = (eventObj["type"] as? String)?.lowercased() else { return nil }
        switch eventType {
        case "unavailable":
            let reason = (eventObj["reason"] as? String) ?? "load_failed"
            return .unavailable(reason: reason)
        case "frame":
            guard let seq = LiveGoatCoreClientProjections.uint64Value(eventObj["seq"]).map(Int.init),
                  let width = LiveGoatCoreClientProjections.uint64Value(eventObj["width"]).map(Int.init),
                  let height = LiveGoatCoreClientProjections.uint64Value(eventObj["height"]).map(Int.init),
                  let dataB64 = eventObj["data"] as? String,
                  let data = Data(base64Encoded: dataB64) else {
                return nil
            }
            let mime = (eventObj["mime"] as? String) ?? "image/jpeg"
            let viewportWidth = LiveGoatCoreClientProjections.uint64Value(eventObj["viewportWidth"]).map(Int.init)
            let viewportHeight = LiveGoatCoreClientProjections.uint64Value(eventObj["viewportHeight"]).map(Int.init)
            let capturedAt = LiveGoatCoreClientProjections.uint64Value(eventObj["capturedAt"]).map(Int64.init)
            var cursorPoint: RemoteBrowserNormalizedPoint?
            var cursorPhase: String?
            if let cursorState = eventObj["cursorState"] as? [String: Any] {
                cursorPhase = cursorState["phase"] as? String
                if let pos = cursorState["position"] as? [String: Any],
                   let x = (pos["x"] as? NSNumber)?.doubleValue,
                   let y = (pos["y"] as? NSNumber)?.doubleValue {
                    cursorPoint = RemoteBrowserNormalizedPoint(x: x, y: y)
                }
            }
            if cursorPoint == nil, let cursor = eventObj["cursor"] as? [String: Any],
               let x = (cursor["x"] as? NSNumber)?.doubleValue,
               let y = (cursor["y"] as? NSNumber)?.doubleValue {
                cursorPoint = RemoteBrowserNormalizedPoint(x: x, y: y)
            }
            return .frame(RemoteBrowserFrame(
                tabId: (eventObj["tabId"] as? String) ?? tabID,
                seq: seq,
                width: width,
                height: height,
                viewportWidth: viewportWidth,
                viewportHeight: viewportHeight,
                mime: mime,
                data: data,
                capturedAtMs: capturedAt,
                cursor: cursorPoint,
                cursorPhase: cursorPhase
            ))
        default:
            return nil
        }
    }
}

// MARK: - LiveGoatCoreClient Live Preview & Device Preview Relay

extension LiveGoatCoreClient: GoatCoreLivePreviewProviding, GoatCoreLivePreviewCalling {
    public func makeLiveSurfaceClients() -> LiveSurfaceClients {
        LiveSurfaceClients(
            device: LiveDevicePreviewClient(client: self),
            browser: LiveRemoteBrowserService(client: self)
        )
    }

    // MARK: - Browser & Desktop Live View

    public func liveViewCapabilities(environmentID: String?) async throws -> RemoteBrowserCapabilities {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        guard (try? requireAttachedSocket(for: envID)) != nil else {
            throw RemoteBrowserServiceError.disconnected
        }
        return frames.livePreview.capabilities(for: envID, isConnected: true)
    }

    public func liveViewAccess(
        environmentID: String?,
        surface: RemoteBrowserSurface
    ) async throws -> RemoteBrowserLiveAccess {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        guard (try? requireAttachedSocket(for: envID)) != nil else {
            throw RemoteBrowserServiceError.disconnected
        }
        return frames.livePreview.browserLiveAccess(for: envID, surface: surface)
    }

    public func liveViewSessionStates(environmentID: String?) -> AsyncStream<RemoteBrowserSessionState> {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID) else {
            return AsyncStream { continuation in
                continuation.yield(.disconnected)
                continuation.finish()
            }
        }
        return frames.livePreview.subscribeSessionStates(environmentID: envID)
    }

    public func liveViewListBrowserTabs(environmentID: String?, threadID: String) async throws -> [RemoteBrowserTab] {
        let (envID, rawThreadID) = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        _ = try requireLiveViewSocket(for: envID)
        ensureThreadSubscribed(environmentID: envID, rawThreadID: rawThreadID)
        return frames.livePreview.browserTabs(environmentID: envID, rawThreadID: rawThreadID)
    }

    public func liveViewBrowserTabUpdates(environmentID: String?, threadID: String) -> AsyncStream<[RemoteBrowserTab]> {
        guard let (envID, rawThreadID) = try? resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID) else {
            return AsyncStream { $0.finish() }
        }
        ensureThreadSubscribed(environmentID: envID, rawThreadID: rawThreadID)
        return frames.livePreview.subscribeBrowserTabs(environmentID: envID, rawThreadID: rawThreadID)
    }

    public func liveViewSubscribePreviewFrames(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) -> AsyncStream<RemoteBrowserFrameEvent> {
        guard let (envID, rawThreadID) = try? resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID) else {
            return AsyncStream { continuation in
                continuation.yield(.unavailable(reason: "disconnected"))
                continuation.finish()
            }
        }
        let surfaceWire = surface == .browser ? "browser" : "desktop"
        let trimmedTab = tabID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let activeTab = (trimmedTab?.isEmpty == false) ? trimmedTab : nil

        final class ActivePreviewSubBox: @unchecked Sendable {
            private let lock = NSLock()
            private var subID: String?
            private var socketID: String?
            private var generation: UInt64?

            func take() -> (String?, String?) {
                lock.withLock {
                    let out = (subID, socketID)
                    subID = nil
                    socketID = nil
                    generation = nil
                    return out
                }
            }

            func set(subID: String, socketID: String, generation: UInt64?) {
                lock.withLock {
                    self.subID = subID
                    self.socketID = socketID
                    self.generation = generation
                }
            }

            func attachedGeneration() -> UInt64? {
                lock.withLock { generation }
            }
        }

        return AsyncStream(bufferingPolicy: .bufferingNewest(8)) { continuation in
            let subBox = ActivePreviewSubBox()

            let tearDownCurrent: @Sendable () -> Void = { [weak self] in
                let (prevSub, prevSocket) = subBox.take()
                if let prevSub {
                    self?.frames.livePreview.unregisterFrameSubscriber(subID: prevSub)
                    if let prevSocket {
                        let unsub = LiveGoatCoreClientProjections.encodeJSON([
                            "type": "unsubscribe",
                            "subId": prevSub,
                        ])
                        try? self?.bridge.sendRawText(socketID: prevSocket, text: unsub)
                    }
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
                    continuation: continuation
                )
                var frame: [String: Any] = [
                    "type": "subscribe_preview_frames",
                    "subId": subID,
                    "threadId": rawThreadID,
                    "surface": surfaceWire,
                    "maxWidth": 960,
                    "frameIntervalMs": 200,
                ]
                if surface == .browser, let activeTab {
                    frame["tabId"] = activeTab
                }
                let payload = LiveGoatCoreClientProjections.encodeJSON(frame)
                do {
                    try self.bridge.sendRawText(socketID: socketID, text: payload)
                    let gen = expectedGen ?? self.frames.livePreview.currentSessionGeneration(for: envID)
                    subBox.set(subID: subID, socketID: socketID, generation: gen)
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
                        // Only re-attach when this generation has not already been subscribed
                        // (handles both pre-phone_hello initial connect and reconnects).
                        if subBox.attachedGeneration() != gen {
                            attachCurrent(gen)
                        }
                    case .disconnected:
                        tearDownCurrent()
                        continuation.yield(.unavailable(reason: "disconnected"))
                    }
                }
            }

            continuation.onTermination = { _ in
                reconnectTask.cancel()
                tearDownCurrent()
            }
        }
    }

    public func liveViewControlUpdates(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) -> AsyncStream<RemoteBrowserControlState?> {
        guard let (envID, rawThreadID) = try? resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID) else {
            return AsyncStream { $0.finish() }
        }
        return frames.livePreview.subscribeControlUpdates(
            environmentID: envID,
            rawThreadID: rawThreadID,
            surface: surface,
            tabID: tabID
        )
    }

    public func liveViewTakeControl(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) async throws -> RemoteBrowserControlState? {
        let (envID, rawThreadID) = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        var params: [String: Any] = [
            "threadId": rawThreadID,
            "surface": surface == .browser ? "browser" : "desktop",
        ]
        if surface == .browser, let tabID, !tabID.isEmpty {
            params["tabId"] = tabID
        }
        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: "live_view_take_control",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            return Self.extractControlState(from: raw)
        } catch {
            throw Self.mapLiveViewError(error)
        }
    }

    public func liveViewReleaseControl(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) async throws -> RemoteBrowserControlState? {
        let (envID, rawThreadID) = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        var params: [String: Any] = [
            "threadId": rawThreadID,
            "surface": surface == .browser ? "browser" : "desktop",
        ]
        if surface == .browser, let tabID, !tabID.isEmpty {
            params["tabId"] = tabID
        }
        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: "live_view_release_control",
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
        let (envID, rawThreadID) = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        let socketID = try requireLiveViewSocket(for: envID)
        let currentGen = frames.livePreview.currentSessionGeneration(for: envID)
            ?? lock.withLock { socketGenerationByEnv[envID] ?? 1 }
        if let expectedSession = session, expectedSession != currentGen {
            throw RemoteBrowserServiceError.disconnected
        }
        var params: [String: Any] = [
            "threadId": rawThreadID,
            "surface": surface == .browser ? "browser" : "desktop",
            "event": Self.encodeLiveViewInputEvent(event),
        ]
        if surface == .browser, let tabID, !tabID.isEmpty {
            params["tabId"] = tabID
        }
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
        let (envID, rawThreadID) = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        var params: [String: Any] = [
            "threadId": rawThreadID,
            "url": url,
            "openNewTab": false,
        ]
        if let tabID, !tabID.isEmpty {
            params["tabId"] = tabID
        }
        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: "live_view_navigate",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            return Self.extractControlState(from: raw)
        } catch {
            throw Self.mapLiveViewError(error)
        }
    }

    public func liveViewStopComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        reason: String
    ) async throws {
        _ = surface
        let envID = try resolveEnvironmentID(explicit: environmentID)
        let cleaned = reason.trimmingCharacters(in: .whitespacesAndNewlines)
        var params: [String: Any] = [:]
        if !cleaned.isEmpty {
            params["reason"] = String(cleaned.prefix(512))
        }
        do {
            _ = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: "stop_computer_use",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
        } catch {
            throw Self.mapLiveViewError(error)
        }
    }

    // MARK: - Device Preview Relay

    public func devicePreviewLoadSnapshot(
        environmentID: String?,
        threadID: String
    ) async throws -> DeviceServiceSnapshot {
        let (envID, rawThreadID) = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        _ = try requireDeviceSocket(for: envID)

        // 1. Prefer Pen HTTP `/api/device/state` (RN `deviceMethods.ts:384`).
        if let httpObj = try await performDeviceHttpJSON(environmentID: envID, method: "GET", path: "/api/device/state") {
            let snap = Self.parseDeviceServiceSnapshot(httpObj, requestedThreadID: threadID, rawThreadID: rawThreadID)
            frames.livePreview.recordDeviceSnapshot(environmentID: envID, devices: snap.devices)
            return snap
        }

        // 2. Fallback to canonical WS `device_settings { request: { kind: "state" } }`.
        do {
            let raw = try await performCanonicalRPC(
                environmentID: envID,
                method: "device_settings",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": ["kind": "state"]]),
                clientRequestID: UUID().uuidString
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            let payload = (root["deviceSettings"] as? [String: Any]) ?? root
            let snap = Self.parseDeviceServiceSnapshot(payload, requestedThreadID: threadID, rawThreadID: rawThreadID)
            frames.livePreview.recordDeviceSnapshot(environmentID: envID, devices: snap.devices)
            return snap
        } catch {
            throw Self.mapDeviceError(error)
        }
    }

    public func devicePreviewLiveAccess(environmentID: String?) async -> DeviceLiveAccessReading {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID) else {
            return .unavailable
        }
        let connected = (try? requireAttachedSocket(for: envID)) != nil
        return frames.livePreview.deviceLiveAccess(for: envID, isConnected: connected)
    }

    public func devicePreviewOpenStream(
        environmentID: String?,
        deviceKey: String
    ) async throws -> AsyncStream<DeviceStreamEvent> {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        guard let (hostID, deviceID) = Self.parseDeviceKey(deviceKey) else {
            throw DevicePreviewError.deviceNotFound(key: deviceKey)
        }
        let cached = frames.livePreview.cachedDevice(environmentID: envID, deviceKey: deviceKey)
        let isPhysicalIos = (cached?.physical == true && cached?.platform == .ios)

        return AsyncStream(bufferingPolicy: .bufferingNewest(16)) { continuation in
            let pollTask = Task { [weak self] in
                guard let self else { continuation.finish(); return }
                continuation.yield(.status(.connecting))
                var seq: UInt64 = 0
                var hasReceivedFrame = false
                var consecutiveErrors = 0

                while !Task.isCancelled {
                    do {
                        let frame: DevicePreviewFrame
                        if isPhysicalIos {
                            frame = try await self.fetchPhysicalIosFrame(
                                environmentID: envID,
                                deviceID: deviceID,
                                nextSeq: seq &+ 1
                            )
                        } else {
                            frame = try await self.fetchRelayDeviceFrame(
                                environmentID: envID,
                                hostID: hostID,
                                deviceID: deviceID,
                                nextSeq: seq &+ 1
                            )
                        }
                        seq = frame.seq
                        if consecutiveErrors > 0, hasReceivedFrame {
                            continuation.yield(.stalled(nil))
                        }
                        consecutiveErrors = 0
                        if !hasReceivedFrame {
                            hasReceivedFrame = true
                            continuation.yield(.status(.streaming))
                            continuation.yield(.inputConnected(true))
                        }
                        continuation.yield(.frame(frame))
                        try? await Task.sleep(for: .milliseconds(PhysicalIosDeviceEndpoints.pollIntervalMs))
                    } catch let err as DevicePreviewError where err == .unauthorized {
                        continuation.yield(.unauthorized)
                        continuation.finish()
                        return
                    } catch {
                        if Task.isCancelled { break }
                        consecutiveErrors += 1
                        let message = error.localizedDescription
                        if hasReceivedFrame {
                            continuation.yield(.stalled(message))
                        } else if consecutiveErrors >= 2 {
                            continuation.yield(.status(.error(message)))
                            continuation.finish()
                            return
                        }
                        let delayMs = PhysicalIosDeviceEndpoints.retryDelayMs(consecutiveErrors: consecutiveErrors)
                        try? await Task.sleep(for: .milliseconds(delayMs))
                    }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in pollTask.cancel() }
        }
    }

    public func devicePreviewSend(
        environmentID: String?,
        command: DeviceInputCommand,
        deviceKey: String
    ) async throws {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        guard let (hostID, deviceID) = Self.parseDeviceKey(deviceKey) else {
            throw DevicePreviewError.deviceNotFound(key: deviceKey)
        }
        let cached = frames.livePreview.cachedDevice(environmentID: envID, deviceKey: deviceKey)
        if cached?.physical == true && cached?.platform == .ios {
            guard let act = PhysicalIosActCommand(command) else { return }
            struct ActBody: Encodable { let command: PhysicalIosActCommand }
            let encoded = try JSONEncoder().encode(ActBody(command: act))
            let bodyText = String(decoding: encoded, as: UTF8.self)
            let path = "/api/device/physical-ios/\(PhysicalIosDeviceEndpoints.encodeURIComponent(deviceID))/act"
            let req = try makePenHttpRequest(
                environmentID: envID,
                method: "POST",
                path: path,
                headers: ["content-type": "application/json"],
                bodyText: bodyText,
                timeoutMs: UInt64(PhysicalIosDeviceEndpoints.screenshotTimeoutMs)
            )
            let resp = try await bridge.penHttpFetchData(request: req, maxBytes: 1_048_576)
            if resp.status == 401 || resp.status == 403 {
                throw DevicePreviewError.unauthorized
            }
            guard (200..<300).contains(resp.status) else {
                throw DevicePreviewError.transport(Self.extractHttpErrorMessage(resp.data, status: resp.status))
            }
            return
        }

        guard let relayInput = Self.encodePhoneRelayInput(command) else {
            switch command {
            case .touch(.begin, _), .touch(.move, _):
                return
            case .key(_, isDown: false):
                return
            case .button(.rotate):
                throw DevicePreviewError.transport("Device rotation is not supported over remote phone relay.")
            default:
                throw DevicePreviewError.transport("This input is not supported over remote phone relay.")
            }
        }
        var requestObj: [String: Any] = [
            "kind": "phoneInput",
            "deviceId": deviceID,
            "input": relayInput,
        ]
        if !hostID.isEmpty {
            requestObj["hostId"] = hostID
        }
        do {
            _ = try await performCanonicalRPC(
                environmentID: envID,
                method: "device_settings",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": requestObj]),
                clientRequestID: UUID().uuidString
            )
        } catch {
            throw Self.mapDeviceError(error)
        }
    }

    public func devicePreviewShutdown(environmentID: String?, deviceKey: String) async throws {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        guard let (hostID, deviceID) = Self.parseDeviceKey(deviceKey) else {
            throw DevicePreviewError.deviceNotFound(key: deviceKey)
        }
        let bodyText = LiveGoatCoreClientProjections.encodeJSON([
            "hostId": hostID,
            "deviceId": deviceID,
        ])
        let req = try makePenHttpRequest(
            environmentID: envID,
            method: "POST",
            path: "/api/device/shutdown",
            headers: ["content-type": "application/json"],
            bodyText: bodyText,
            timeoutMs: 15_000
        )
        let resp = try await bridge.penHttpFetchData(request: req, maxBytes: 1_048_576)
        if resp.status == 401 || resp.status == 403 {
            throw DevicePreviewError.unauthorized
        }
        guard (200..<300).contains(resp.status) else {
            throw DevicePreviewError.transport(Self.extractHttpErrorMessage(resp.data, status: resp.status))
        }
    }

    public func devicePreviewRetryHost(environmentID: String?, hostID: String) async throws {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        if let _ = try await performDeviceHttpJSON(
            environmentID: envID,
            method: "POST",
            path: "/api/device/list",
            jsonBody: ["retryHostId": hostID]
        ) {
            return
        }
        var reqObj: [String: Any] = ["kind": "list"]
        if !hostID.isEmpty { reqObj["retryHostId"] = hostID }
        do {
            _ = try await performCanonicalRPC(
                environmentID: envID,
                method: "device_settings",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": reqObj]),
                clientRequestID: UUID().uuidString
            )
        } catch {
            throw Self.mapDeviceError(error)
        }
    }

    public func devicePreviewInspectTools(environmentID: String?) async throws {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        if let _ = try await performDeviceHttpJSON(
            environmentID: envID,
            method: "POST",
            path: "/api/device/list",
            jsonBody: ["inspectOnly": true]
        ) {
            return
        }
        do {
            _ = try await performCanonicalRPC(
                environmentID: envID,
                method: "device_settings",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": ["kind": "list", "inspectOnly": true]]),
                clientRequestID: UUID().uuidString
            )
        } catch {
            throw Self.mapDeviceError(error)
        }
    }

    // MARK: - Private Helpers

    private func resolveLivePreviewTarget(
        explicitEnvironmentID: String?,
        threadID: String
    ) throws -> (environmentID: String, rawThreadID: String) {
        let trimmedExplicit = explicitEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let parsed = HostScopedThreadID.parse(threadID) {
            let env = (trimmedExplicit?.isEmpty == false) ? trimmedExplicit! : parsed.environmentID
            return (env, parsed.threadID)
        }
        let env = try resolveEnvironmentID(explicit: trimmedExplicit)
        return (env, HostScopedThreadID.rawThreadID(from: threadID))
    }

    private func requireLiveViewSocket(for environmentID: String) throws -> String {
        do {
            return try requireAttachedSocket(for: environmentID)
        } catch {
            throw RemoteBrowserServiceError.disconnected
        }
    }

    private func requireDeviceSocket(for environmentID: String) throws -> String {
        do {
            return try requireAttachedSocket(for: environmentID)
        } catch {
            throw DevicePreviewError.transport("Machine is not connected.")
        }
    }

    private func fetchPhysicalIosFrame(
        environmentID: String,
        deviceID: String,
        nextSeq: UInt64
    ) async throws -> DevicePreviewFrame {
        let path = "/api/device/physical-ios/\(PhysicalIosDeviceEndpoints.encodeURIComponent(deviceID))/screenshot"
        let req = try makePenHttpRequest(
            environmentID: environmentID,
            method: "GET",
            path: path,
            timeoutMs: UInt64(PhysicalIosDeviceEndpoints.screenshotTimeoutMs)
        )
        let resp = try await bridge.penHttpFetchData(request: req, maxBytes: 10 * 1024 * 1024)
        if resp.status == 401 || resp.status == 403 {
            throw DevicePreviewError.unauthorized
        }
        guard (200..<300).contains(resp.status), !resp.data.isEmpty else {
            throw DevicePreviewError.transport(Self.extractHttpErrorMessage(resp.data, status: resp.status))
        }
        let dims = PhysicalIosDeviceEndpoints.imageDimensions(resp.data) ?? (width: 390, height: 844)
        return DevicePreviewFrame(seq: nextSeq, width: dims.width, height: dims.height, imageData: resp.data)
    }

    private func fetchRelayDeviceFrame(
        environmentID: String,
        hostID: String,
        deviceID: String,
        nextSeq: UInt64
    ) async throws -> DevicePreviewFrame {
        var reqObj: [String: Any] = [
            "kind": "phoneFrame",
            "deviceId": deviceID,
        ]
        if !hostID.isEmpty { reqObj["hostId"] = hostID }
        let raw: String?
        do {
            raw = try await performCanonicalRPC(
                environmentID: environmentID,
                method: "device_settings",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": reqObj]),
                clientRequestID: UUID().uuidString
            )
        } catch {
            throw Self.mapDeviceError(error)
        }
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let payload = (root["deviceSettings"] as? [String: Any]) ?? root
        let frameObj = (payload["frame"] as? [String: Any]) ?? payload
        guard let b64 = (frameObj["dataBase64"] as? String)
            ?? (frameObj["data"] as? String)
            ?? (frameObj["imageBase64"] as? String),
              let data = Data(base64Encoded: b64),
              !data.isEmpty else {
            if let reason = (payload["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !reason.isEmpty {
                throw DevicePreviewError.transport("Device preview unavailable (\(reason)).")
            }
            if (payload["secureScreen"] as? Bool) == true {
                throw DevicePreviewError.transport("Device screen is protected or locked.")
            }
            throw DevicePreviewError.transport("Device frame was empty.")
        }
        let dims = PhysicalIosDeviceEndpoints.imageDimensions(data)
        let width = LiveGoatCoreClientProjections.uint64Value(frameObj["width"]).map(Int.init) ?? dims?.width ?? 390
        let height = LiveGoatCoreClientProjections.uint64Value(frameObj["height"]).map(Int.init) ?? dims?.height ?? 844
        return DevicePreviewFrame(seq: nextSeq, width: width, height: height, imageData: data)
    }

    /// Returns parsed JSON dictionary when the Pen HTTP device endpoint responds 2xx,
    /// `nil` when the endpoint is not mounted (404/405/501) so callers can fall back to `device_settings`,
    /// or throws `DevicePreviewError` on auth/5xx failures.
    private func performDeviceHttpJSON(
        environmentID: String,
        method: String,
        path: String,
        jsonBody: [String: Any]? = nil
    ) async throws -> [String: Any]? {
        let bodyText = jsonBody.map { LiveGoatCoreClientProjections.encodeJSON($0) }
        let headers = bodyText != nil ? ["content-type": "application/json", "accept": "application/json"] : ["accept": "application/json"]
        guard let req = try? makePenHttpRequest(
            environmentID: environmentID,
            method: method,
            path: path,
            headers: headers,
            bodyText: bodyText,
            timeoutMs: 10_000
        ) else {
            return nil
        }
        guard let resp = try? await bridge.penHttpFetchData(request: req, maxBytes: 4 * 1024 * 1024) else {
            return nil
        }
        if resp.status == 404 || resp.status == 405 || resp.status == 501 {
            return nil
        }
        if resp.status == 401 || resp.status == 403 {
            throw DevicePreviewError.unauthorized
        }
        guard (200..<300).contains(resp.status) else {
            throw DevicePreviewError.transport(Self.extractHttpErrorMessage(resp.data, status: resp.status))
        }
        guard let text = String(data: resp.data, encoding: .utf8),
              let obj = LiveGoatCoreClientProjections.parseJSONObject(text) else {
            return [:]
        }
        return obj
    }

    static func encodeLiveViewInputEvent(_ event: RemoteBrowserInputEvent) -> [String: Any] {
        switch event {
        case let .mouse(action, x, y, button, buttons, clickCount, modifiers):
            return [
                "type": "mouse",
                "action": action.rawValue,
                "x": x,
                "y": y,
                "button": button.rawValue,
                "buttons": buttons,
                "clickCount": clickCount,
                "modifiers": modifiers,
            ]
        case let .wheel(x, y, deltaX, deltaY, modifiers):
            return [
                "type": "wheel",
                "x": x,
                "y": y,
                "deltaX": deltaX,
                "deltaY": deltaY,
                "modifiers": modifiers,
            ]
        case let .text(value):
            return [
                "type": "text",
                "text": value,
            ]
        case let .history(direction):
            return [
                "type": "history",
                "direction": direction.rawValue,
            ]
        case let .reload(ignoreCache):
            var obj: [String: Any] = ["type": "reload"]
            if let ignoreCache { obj["ignoreCache"] = ignoreCache }
            return obj
        }
    }

    static func encodePhoneRelayInput(_ command: DeviceInputCommand) -> [String: Any]? {
        func scale(_ v: Double) -> Int {
            min(10_000, max(0, Int((v * 10_000.0).rounded())))
        }
        switch command {
        case .tap(let pt):
            return ["type": "tap", "x": scale(pt.x), "y": scale(pt.y)]
        case let .swipe(from, to, durationMs):
            return [
                "type": "swipe",
                "x1": scale(from.x),
                "y1": scale(from.y),
                "x2": scale(to.x),
                "y2": scale(to.y),
                "durationMs": min(5_000, max(1, durationMs)),
            ]
        case .button(let btn):
            let wireName: String? = switch btn {
            case .home: "home"
            case .appSwitcher: "appSwitcher"
            case .back: "back"
            case .rotate: nil
            }
            guard let wireName else { return nil }
            return ["type": "button", "name": wireName]
        case .touch(let phase, let pt):
            // PhoneRelayInput is atomic per request: tap on end, releaseHid on cancel; begin/move don't hold remote HID.
            switch phase {
            case .end:
                return ["type": "tap", "x": scale(pt.x), "y": scale(pt.y)]
            case .begin, .move:
                return nil
            }
        case .key(let press, let isDown):
            guard isDown else { return nil }
            if let domKey = domKeyName(for: press) {
                return ["type": "pressKey", "key": domKey]
            }
            return nil
        }
    }

    private static func domKeyName(for press: DeviceKeyPress) -> String? {
        switch press.hidUsage {
        case 0x28: return "Enter"
        case 0x29: return "Escape"
        case 0x2A: return "Backspace"
        case 0x2B: return "Tab"
        case 0x2C: return "Space"
        case 0x4F: return "ArrowRight"
        case 0x50: return "ArrowLeft"
        case 0x51: return "ArrowDown"
        case 0x52: return "ArrowUp"
        default:
            let chars = press.characters
            if chars.count == 1, let scalar = chars.unicodeScalars.first, scalar.value >= 0x20, scalar.value <= 0x7E {
                return chars
            }
            return nil
        }
    }

    static func parseDeviceKey(_ deviceKey: String) -> (hostID: String, deviceID: String)? {
        guard let data = deviceKey.data(using: .utf8),
              let pair = try? JSONDecoder().decode([String].self, from: data),
              pair.count == 2,
              !pair[1].isEmpty else {
            return nil
        }
        return (pair[0], pair[1])
    }

    static func parseDeviceServiceSnapshot(
        _ obj: [String: Any],
        requestedThreadID: String,
        rawThreadID: String
    ) -> DeviceServiceSnapshot {
        let rawHosts = (obj["hosts"] as? [[String: Any]]) ?? []
        let hosts: [DeviceHostRecord] = rawHosts.compactMap { h in
            guard let id = (h["id"] as? String), !id.isEmpty else { return nil }
            let label = (h["label"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? id
            let tools = (h["tools"] as? [String: Any]).flatMap(Self.parseToolVersions)
            return DeviceHostRecord(
                id: id,
                label: label,
                tools: tools,
                toolInspectionError: h["toolInspectionError"] as? String
            )
        }
        var hostStatuses: [String: DeviceHostStatusRecord] = [:]
        if let rawStatuses = obj["hostStatuses"] as? [String: Any] {
            for (k, v) in rawStatuses {
                if let statusObj = v as? [String: Any],
                   let sStr = (statusObj["status"] as? String)?.lowercased(),
                   let status = DeviceHostStatus(rawValue: sStr) {
                    hostStatuses[k] = DeviceHostStatusRecord(status: status, detail: statusObj["detail"] as? String)
                } else if let sStr = (v as? String)?.lowercased(),
                          let status = DeviceHostStatus(rawValue: sStr) {
                    hostStatuses[k] = DeviceHostStatusRecord(status: status)
                }
            }
        }
        let rawDevices = (obj["devices"] as? [[String: Any]]) ?? []
        let devices: [DeviceSummaryRecord] = rawDevices.compactMap { d in
            guard let hostID = d["hostId"] as? String,
                  let id = d["id"] as? String, !id.isEmpty,
                  let platStr = (d["platform"] as? String)?.lowercased(),
                  let platform = DevicePreviewPlatform(rawValue: platStr) else { return nil }
            return DeviceSummaryRecord(
                hostId: hostID,
                id: id,
                platform: platform,
                name: (d["name"] as? String) ?? "",
                version: (d["version"] as? String) ?? "",
                booted: (d["booted"] as? Bool) ?? false,
                physical: (d["physical"] as? Bool) ?? false
            )
        }
        let rawSessions = (obj["sessions"] as? [[String: Any]]) ?? []
        let sessions: [DeviceSessionRecord] = rawSessions.compactMap { s in
            guard let sThreadID = s["threadId"] as? String,
                  let hostID = s["hostId"] as? String,
                  let deviceID = s["deviceId"] as? String,
                  let platStr = (s["platform"] as? String)?.lowercased(),
                  let platform = DevicePreviewPlatform(rawValue: platStr) else { return nil }
            // Align host raw thread ID with caller's (possibly host-scoped) thread ID so
            // `ThreadDevicePreviews.previews` and `ThreadFloatingControlLogic.devicePreviewCount` match cleanly.
            let matchedThreadID = (sThreadID == rawThreadID || sThreadID == requestedThreadID)
                ? requestedThreadID
                : sThreadID
            return DeviceSessionRecord(
                threadId: matchedThreadID,
                hostId: hostID,
                deviceId: deviceID,
                platform: platform,
                openedAt: (s["openedAt"] as? String) ?? ""
            )
        }
        return DeviceServiceSnapshot(
            hosts: hosts,
            hostStatuses: hostStatuses,
            devices: devices,
            sessions: sessions,
            supportsHostRetry: true,
            supportsToolInspection: true
        )
    }

    private static func parseToolVersions(_ obj: [String: Any]) -> DeviceToolVersions? {
        func parseOne(_ raw: Any?) -> DeviceToolVersion {
            let d = raw as? [String: Any]
            return DeviceToolVersion(
                requiredVersion: (d?["requiredVersion"] as? String) ?? "",
                installedVersions: (d?["installedVersions"] as? [String]) ?? [],
                runningVersion: d?["runningVersion"] as? String
            )
        }
        return DeviceToolVersions(hub: parseOne(obj["hub"]), agent: parseOne(obj["agent"]))
    }

    private static func extractControlState(from raw: String?) -> RemoteBrowserControlState? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return nil }
        let controlObj = (root["liveViewControl"] as? [String: Any]) ?? root
        return LivePreviewRelayBroker.parseControlState(controlObj)
    }

    private static func extractHttpErrorMessage(_ data: Data, status: Int) -> String {
        if let text = String(data: data, encoding: .utf8),
           let obj = LiveGoatCoreClientProjections.parseJSONObject(text) {
            if let err = (obj["error"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !err.isEmpty {
                return err
            }
            if let msg = (obj["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !msg.isEmpty {
                return msg
            }
        }
        return "Device request failed (HTTP \(status))."
    }

    static func mapLiveViewError(_ error: any Error) -> RemoteBrowserServiceError {
        if let existing = error as? RemoteBrowserServiceError { return existing }
        if let structured = error as? LiveStructuredRPCError {
            return .refused(reason: structured.reason, message: structured.message)
        }
        if case GoatCoreError.environmentOffline = error { return .disconnected }
        let msg = error.localizedDescription
        let lower = msg.lowercased()
        for reason in [
            "live_access_off",
            "live_access_view_only",
            "live_access_revoked",
            "permission_denied",
            "not_authorized",
            "not_available",
            "not_in_control",
            "unsupported",
        ] {
            if lower.contains(reason) {
                return .refused(reason: reason, message: msg)
            }
        }
        if lower.contains("offline") || lower.contains("not connected") || lower.contains("socket") {
            return .disconnected
        }
        return .failed(msg)
    }

    private static func mapDeviceError(_ error: any Error) -> DevicePreviewError {
        if let existing = error as? DevicePreviewError { return existing }
        let msg = error.localizedDescription
        let lower = msg.lowercased()
        if lower.contains("unauthorized") || lower.contains("401") || lower.contains("403") {
            return .unauthorized
        }
        return .transport(msg)
    }
}
