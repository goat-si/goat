import Foundation

/// Thread-safe broker for live browser/desktop preview frames, tab ownership, control-lease
/// revocations, host capabilities, and `remoteLiveAccess` modes, backed by Rust `LiveViewStoreHandle`.
final class LivePreviewRelayBroker: @unchecked Sendable {
    private struct EnvState {
        var phoneHelloReceived = false
        var helloEnvelopePresent = false
        var capabilities: Set<String> = []
        var canOperate = false
        var liveAccessCapable = false
        var devicesAccess: DeviceLiveAccessMode = .control
        var desktopAccess: DeviceLiveAccessMode = .control
        var browserAccess: DeviceLiveAccessMode = .control
        var emergencyStopped = false
        var sessionGeneration: UInt64 = 0
        var isConnected = false
        /// The socket that brought the last hello.
        var helloSocketID = ""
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
    private var storesByEnv: [String: RustLiveViewStoreBridge] = [:]
    private var sessionSubscribers: [String: [UUID: AsyncStream<RemoteBrowserSessionState>.Continuation]] = [:]
    private var browserTabsByEnvThread: [String: LiveBrowserTabList] = [:]
    /// The thread each tab list came on. The host's lag notice names only the subscription.
    private var tabListKeyBySubID: [String: String] = [:]
    private var tabSubscribersByEnvThread: [String: [UUID: AsyncStream<[RemoteBrowserTab]>.Continuation]] = [:]
    private var frameSubscribersBySubID: [String: FrameSubscriber] = [:]
    private var controlSubscribersByKey: [String: [UUID: ControlSubscriber]] = [:]
    private var cachedDevicesByEnv: [String: [String: DeviceSummaryRecord]] = [:]
    private var touchSynthesizer = DeviceTouchGestureSynthesizer()
    private var orientationByEnvDevice: [String: String] = [:]
    private var hubSessionsByEnvDevice: [String: DeviceHubActiveSession] = [:]
    private var customHubSocketOpener: (@Sendable (_ environmentID: String, _ wsPath: String) async throws -> any DeviceHubSocketChannel)?

    func store(for environmentID: String) -> RustLiveViewStoreBridge {
        lock.withLock {
            if let existing = storesByEnv[environmentID] { return existing }
            let created = RustLiveViewStoreBridge(environmentID: environmentID)
            storesByEnv[environmentID] = created
            return created
        }
    }

    private static func envThreadKey(_ environmentID: String, _ rawThreadID: String, remoteNodeID: String? = nil) -> String {
        let remote = remoteNodeID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return "\(environmentID)::\(remote)::\(rawThreadID)"
    }

    private static func controlKey(
        _ environmentID: String,
        _ rawThreadID: String,
        _ surface: RemoteBrowserSurface,
        remoteNodeID: String? = nil
    ) -> String {
        let remote = remoteNodeID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return "\(environmentID)::\(remote)::\(rawThreadID)::\(surface == .browser ? "browser" : "desktop")"
    }

    private static func parseRemoteNodeID(from root: [String: Any]) -> String? {
        guard let machine = root["machine"] as? [String: Any],
              let nodeID = (machine["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !nodeID.isEmpty else { return nil }
        return nodeID
    }

    // MARK: - Inbound Host Frames

    func handleFrame(
        _ frameType: String, root: [String: Any], environmentID: String, socketID: String = "", routed: NormalizedHostFrameEvent? = nil
    ) {
        switch frameType {
        case "phone_hello":
            // Another socket takes over. What was open on the old one ends first, because its close may be heard only later.
            let old = lock.withLock { envStates[environmentID].flatMap { $0.isConnected ? $0.helloSocketID : nil } } ?? ""
            if !socketID.isEmpty, !old.isEmpty, old != socketID { handleDisconnected(environmentID: environmentID, socketID: old) }
            let helloObj = root["hello"] as? [String: Any]
            let rawCaps = (helloObj?["capabilities"] as? [String]) ?? (root["capabilities"] as? [String]) ?? []
            let caps = Set(rawCaps)
            let canOperate = root.keys.contains("scopes")
                ? ((root["scopes"] as? [String])?.contains("orchestration:operate") ?? false)
                : true
            let (gen, subs): (UInt64, [AsyncStream<RemoteBrowserSessionState>.Continuation]) = lock.withLock {
                var st = envStates[environmentID] ?? EnvState()
                st.phoneHelloReceived = true
                st.helloEnvelopePresent = (helloObj != nil)
                st.capabilities = caps
                st.canOperate = canOperate
                st.liveAccessCapable = caps.contains("live_access/1")
                st.sessionGeneration &+= 1
                if st.sessionGeneration == 0 { st.sessionGeneration = 1 }
                st.isConnected = true
                st.helloSocketID = socketID
                envStates[environmentID] = st
                return (st.sessionGeneration, Array((sessionSubscribers[environmentID] ?? [:]).values))
            }
            for sub in subs { sub.yield(.connected(generation: gen)) }

        case "settings":
            if let machine = root["machine"], !(machine is NSNull) { return }
            guard let settingsObj = root["settings"] as? [String: Any],
                  let accessObj = settingsObj["remoteLiveAccess"] as? [String: Any] else { return }
            let devices = Self.parseLiveAccessMode(accessObj["devices"])
            let desktop = Self.parseLiveAccessMode(accessObj["desktop"])
            let browser = Self.parseLiveAccessMode(accessObj["browser"])
            let sessionsToSync: [DeviceHubActiveSession] = lock.withLock {
                var st = envStates[environmentID] ?? EnvState()
                if let devices { st.devicesAccess = devices }
                if let desktop { st.desktopAccess = desktop }
                if let browser { st.browserAccess = browser }
                envStates[environmentID] = st
                let prefix = "\(environmentID)::"
                return hubSessionsByEnvDevice.filter { $0.key.hasPrefix(prefix) }.map(\.value)
            }
            if let devices {
                let mode: RustLiveViewAccessMode = switch devices { case .off: .off; case .view: .viewOnly; case .control: .control }
                for hub in sessionsToSync { hub.setAccessMode(mode) }
            }

        case "computer_use_state":
            let stopped = (root["emergencyStopped"] as? Bool) ?? false
            lock.withLock {
                var st = envStates[environmentID] ?? EnvState()
                st.emergencyStopped = stopped
                envStates[environmentID] = st
            }

        case "browser_tab_owner":
            let remoteNodeID = Self.parseRemoteNodeID(from: root)
            if root["machine"] != nil, !(root["machine"] is NSNull), remoteNodeID == nil { return }
            guard let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !rawThreadID.isEmpty,
                  let tabID = (root["tabId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !tabID.isEmpty else { return }
            let closed = (root["closed"] as? Bool) ?? false
            let seq = LiveGoatCoreClientProjections.uint64Value(root["sequence"]) ?? 0
            let owner = (root["owner"] as? String).flatMap { RemoteBrowserTabOwner(rawValue: $0.lowercased()) } ?? .unknown
            let key = Self.envThreadKey(environmentID, rawThreadID, remoteNodeID: remoteNodeID)
            let subID = Self.tabListSubID(environmentID, root["subId"])
            updateTabs(key) { list in
                self.tabListKeyBySubID[subID] = key
                return list.apply(tabID: tabID, owner: owner, sequence: seq, closed: closed, subID: subID)
            }

        case "browser_tab_owners_caught_up":
            let remoteNodeID = Self.parseRemoteNodeID(from: root)
            if root["machine"] != nil, !(root["machine"] is NSNull), remoteNodeID == nil { return }
            guard let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !rawThreadID.isEmpty else { return }
            let key = Self.envThreadKey(environmentID, rawThreadID, remoteNodeID: remoteNodeID)
            let subID = Self.tabListSubID(environmentID, root["subId"])
            let isComplete = (routed == nil ? root["tabsComplete"] as? Bool : routed?.tabsComplete) == true
            updateTabs(key) { list in
                self.tabListKeyBySubID[subID] = key
                list.finishRefresh(subID: subID, isComplete: isComplete)
                return true
            }

        case "thread_reset":
            restartTabRefresh(environmentID: environmentID, subID: root["subId"])

        case "preview_frame":
            guard let subID = (root["subId"] as? String), !subID.isEmpty,
                  let eventObj = root["event"] as? [String: Any] else { return }
            let subscriber: FrameSubscriber? = lock.withLock { frameSubscribersBySubID[subID] }
            guard let subscriber, subscriber.environmentID == environmentID else { return }
            if let event = Self.parsePreviewFrameEvent(eventObj, tabID: root["tabId"] as? String) {
                let liveStore = store(for: environmentID)
                switch event {
                case .frame(let f):
                    _ = liveStore.ingestFrameTelemetry(
                        sessionID: subID,
                        seq: UInt64(max(0, f.seq)),
                        frameWidth: UInt32(max(0, f.width)),
                        frameHeight: UInt32(max(0, f.height)),
                        viewportWidth: UInt32(max(0, f.viewportWidth ?? f.width)),
                        viewportHeight: UInt32(max(0, f.viewportHeight ?? f.height)),
                        capturedAtMs: UInt64(max(0, f.capturedAtMs ?? 0)),
                        ageMs: 0
                    )
                case .unavailable(let reason):
                    liveStore.setPrivacyCurtain(sessionID: subID, engagedReason: Self.curtainReason(for: reason))
                }
                subscriber.continuation.yield(event)
            }

        case "live_view_control_changed":
            let remoteNodeID = Self.parseRemoteNodeID(from: root)
            if root["machine"] != nil, !(root["machine"] is NSNull), remoteNodeID == nil { return }
            guard let controlObj = root["control"] as? [String: Any],
                  let rawThreadID = (controlObj["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !rawThreadID.isEmpty,
                  let parsed = Self.parseControlState(controlObj) else { return }
            let surface: RemoteBrowserSurface = ((controlObj["surface"] as? String)?.lowercased() == "desktop") ? .desktop : .browser
            let key = Self.controlKey(environmentID, rawThreadID, surface, remoteNodeID: remoteNodeID)
            let targets: [AsyncStream<RemoteBrowserControlState?>.Continuation] = lock.withLock {
                (controlSubscribersByKey[key] ?? [:]).values.compactMap { sub in
                    if let subTab = sub.tabID, let stateTab = parsed.tabId, subTab != stateTab { return nil }
                    return sub.continuation
                }
            }
            for cont in targets { cont.yield(parsed) }

        case "error":
            guard let subID = (root["subId"] as? String), !subID.isEmpty else { return }
            if root["code"] as? String == "owner_stream_lagged" {
                restartTabRefresh(environmentID: environmentID, subID: subID)
                return
            }
            let subscriber: FrameSubscriber? = lock.withLock { frameSubscribersBySubID[subID] }
            guard let subscriber, subscriber.environmentID == environmentID else { return }
            let code = (root["code"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "load_failed"
            store(for: environmentID).setSessionStatus(sessionID: subID, status: .error)
            subscriber.continuation.yield(.unavailable(reason: code))

        default:
            break
        }
    }

    private static func tabListSubID(_ environmentID: String, _ subID: Any?) -> String {
        "\(environmentID)::\((subID as? String) ?? "")"
    }

    /// Tells the thread's listeners when `change` returns true. An old record of a tab changes nothing on screen, but it still
    /// names the tab in its list.
    private func updateTabs(_ key: String, _ change: (inout LiveBrowserTabList) -> Bool) {
        let (tabs, subs): ([RemoteBrowserTab], [AsyncStream<[RemoteBrowserTab]>.Continuation]) = lock.withLock {
            var list = browserTabsByEnvThread[key] ?? LiveBrowserTabList()
            let isShown = change(&list)
            browserTabsByEnvThread[key] = list
            guard isShown else { return ([], []) }
            return (list.tabs, Array((tabSubscribersByEnvThread[key] ?? [:]).values))
        }
        for sub in subs { sub.yield(tabs) }
    }

    private func restartTabRefresh(environmentID: String, subID: Any?) {
        let subID = Self.tabListSubID(environmentID, subID)
        lock.withLock {
            guard let key = tabListKeyBySubID[subID] else { return }
            browserTabsByEnvThread[key]?.restartRefresh(subID: subID)
        }
    }

    /// The host accepted a close from this phone.
    func noteTabClosed(environmentID: String, rawThreadID: String, remoteNodeID: String?, tabID: String) {
        updateTabs(Self.envThreadKey(environmentID, rawThreadID, remoteNodeID: remoteNodeID)) { list in
            list.closeHere(tabID)
            return true
        }
    }

    /// Does nothing for a socket whose place another one took. Without a socket it ends whatever is open.
    func handleDisconnected(environmentID: String, socketID: String = "") {
        let prefix = "\(environmentID)::"
        let ended: (
            [AsyncStream<RemoteBrowserSessionState>.Continuation],
            [AsyncStream<RemoteBrowserFrameEvent>.Continuation],
            [AsyncStream<RemoteBrowserControlState?>.Continuation],
            [DeviceHubActiveSession]
        )? = lock.withLock {
            var st = envStates[environmentID] ?? EnvState()
            if !socketID.isEmpty, !st.helloSocketID.isEmpty, st.helloSocketID != socketID { return nil }
            st.isConnected = false
            envStates[environmentID] = st
            for key in Array(browserTabsByEnvThread.keys) where key.hasPrefix(prefix) {
                browserTabsByEnvThread[key]?.disconnect()
            }
            tabListKeyBySubID = tabListKeyBySubID.filter { !$0.key.hasPrefix(prefix) }
            var detachedHubs: [DeviceHubActiveSession] = []
            for key in Array(hubSessionsByEnvDevice.keys) where key.hasPrefix(prefix) {
                if let removed = hubSessionsByEnvDevice.removeValue(forKey: key) {
                    removed.markClosed()
                    detachedHubs.append(removed)
                }
            }
            let sSubs = Array((sessionSubscribers[environmentID] ?? [:]).values)
            let fSubs = frameSubscribersBySubID.values.filter { $0.environmentID == environmentID }.map(\.continuation)
            let cSubs = controlSubscribersByKey.filter { $0.key.hasPrefix(prefix) }.flatMap { $0.value.values.map(\.continuation) }
            return (sSubs, fSubs, cSubs, detachedHubs)
        }
        guard let (sessionSubs, frameSubs, controlSubs, hubSessions) = ended else { return }
        for sub in sessionSubs { sub.yield(.disconnected) }
        for sub in frameSubs { sub.yield(.unavailable(reason: "disconnected")) }
        for sub in controlSubs { sub.yield(nil) }
        for hub in hubSessions {
            Task { await hub.close(reason: "environment_disconnected") }
        }
    }

    func clearEnvironment(_ environmentID: String) {
        handleDisconnected(environmentID: environmentID)
        let prefix = "\(environmentID)::"
        lock.withLock {
            envStates.removeValue(forKey: environmentID)
            browserTabsByEnvThread = browserTabsByEnvThread.filter { !$0.key.hasPrefix(prefix) }
            storesByEnv.removeValue(forKey: environmentID)
            cachedDevicesByEnv.removeValue(forKey: environmentID)
            touchSynthesizer.clearPrefix(prefix)
            for key in Array(orientationByEnvDevice.keys) where key.hasPrefix(prefix) {
                orientationByEnvDevice.removeValue(forKey: key)
            }
        }
    }

    func synthesizeTouch(
        environmentID: String, deviceKey: String, phase: DeviceTouchPhase, point: DeviceNormalizedPoint,
        nowMs: UInt64 = UInt64(Date().timeIntervalSince1970 * 1_000)
    ) -> DeviceInputCommand? {
        lock.withLock { touchSynthesizer.ingest(key: "\(environmentID)::\(deviceKey)", phase: phase, point: point, nowMs: nowMs) }
    }

    func nextDeviceOrientation(environmentID: String, deviceKey: String) -> String {
        lock.withLock { DeviceHubWire.nextOrientation(after: orientationByEnvDevice["\(environmentID)::\(deviceKey)"] ?? DeviceHubWire.iosOrientations[0]) }
    }

    func recordDeviceOrientation(environmentID: String, deviceKey: String, orientation: String) {
        lock.withLock { orientationByEnvDevice["\(environmentID)::\(deviceKey)"] = orientation }
    }

    func setDeviceHubSocketOpener(_ opener: (@Sendable (_ environmentID: String, _ wsPath: String) async throws -> any DeviceHubSocketChannel)?) {
        lock.withLock { customHubSocketOpener = opener }
    }

    func deviceHubSocketOpener() -> (@Sendable (_ environmentID: String, _ wsPath: String) async throws -> any DeviceHubSocketChannel)? {
        lock.withLock { customHubSocketOpener }
    }

    @discardableResult
    func registerHubSession(environmentID: String, deviceKey: String, session: DeviceHubActiveSession) -> DeviceHubActiveSession? {
        lock.withLock {
            let key = "\(environmentID)::\(deviceKey)"
            let previous = hubSessionsByEnvDevice[key]
            hubSessionsByEnvDevice[key] = session
            return previous
        }
    }

    func activeHubSession(environmentID: String, deviceKey: String) -> DeviceHubActiveSession? {
        lock.withLock { hubSessionsByEnvDevice["\(environmentID)::\(deviceKey)"] }
    }

    func unregisterHubSession(environmentID: String, deviceKey: String, sessionID: UUID? = nil) {
        lock.withLock {
            let key = "\(environmentID)::\(deviceKey)"
            if let sessionID, hubSessionsByEnvDevice[key]?.id != sessionID { return }
            hubSessionsByEnvDevice.removeValue(forKey: key)
        }
    }

    // MARK: - Queries & Subscriptions

    func capabilities(for environmentID: String, isConnected: Bool) -> RemoteBrowserCapabilities {
        lock.withLock {
            guard isConnected, let st = envStates[environmentID], st.phoneHelloReceived else {
                return RemoteBrowserCapabilities(wire: [], canOperate: false)
            }
            return RemoteBrowserCapabilities(
                previewFrames: st.capabilities.contains("browser_preview_frames") || st.capabilities.contains("preview_frames"),
                liveControl: st.capabilities.contains("live_view_control") || st.capabilities.contains("desktop_live_view_control"),
                computerUseStop: st.capabilities.contains("computer_use_stop"),
                canOperate: st.canOperate
            )
        }
    }

    func browserLiveAccess(for environmentID: String, surface: RemoteBrowserSurface) -> RemoteBrowserLiveAccess {
        lock.withLock {
            guard let st = envStates[environmentID] else { return .watchAndControl }
            switch (surface == .browser) ? st.browserAccess : st.desktopAccess {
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
            return st.liveAccessCapable ? .supported(st.devicesAccess) : .unsupported
        }
    }

    func hasCapability(_ capability: String, for environmentID: String) -> Bool {
        lock.withLock { (envStates[environmentID]?.phoneHelloReceived == true) && (envStates[environmentID]?.capabilities.contains(capability) == true) }
    }

    func allowsPhoneProviderAuth(for environmentID: String) -> Bool {
        lock.withLock {
            guard let st = envStates[environmentID], st.phoneHelloReceived else { return false }
            return st.helloEnvelopePresent ? st.capabilities.contains("provider_auth") : true
        }
    }

    func currentSessionGeneration(for environmentID: String) -> UInt64? {
        lock.withLock {
            guard let st = envStates[environmentID], st.isConnected, st.sessionGeneration > 0 else { return nil }
            return st.sessionGeneration
        }
    }

    func computerUseEmergencyStopped(for environmentID: String) -> Bool {
        lock.withLock { envStates[environmentID]?.emergencyStopped ?? false }
    }

    func setComputerUseEmergencyStopped(_ stopped: Bool, for environmentID: String) {
        lock.withLock {
            var st = envStates[environmentID] ?? EnvState()
            st.emergencyStopped = stopped
            envStates[environmentID] = st
        }
    }

    func browserTabs(environmentID: String, rawThreadID: String, remoteNodeID: String? = nil) -> [RemoteBrowserTab] {
        lock.withLock { browserTabsByEnvThread[Self.envThreadKey(environmentID, rawThreadID, remoteNodeID: remoteNodeID)]?.tabs ?? [] }
    }

    func recordDeviceSnapshot(environmentID: String, devices: [DeviceSummaryRecord]) {
        lock.withLock {
            cachedDevicesByEnv[environmentID] = Dictionary(
                uniqueKeysWithValues: devices.map { (ThreadDevicePreviews.key(hostId: $0.hostId, deviceId: $0.id), $0) }
            )
        }
    }

    func cachedDevice(environmentID: String, deviceKey: String) -> DeviceSummaryRecord? {
        lock.withLock { cachedDevicesByEnv[environmentID]?[deviceKey] }
    }

    func subscribeSessionStates(environmentID: String) -> AsyncStream<RemoteBrowserSessionState> {
        let token = UUID()
        return AsyncStream(bufferingPolicy: .bufferingNewest(8)) { continuation in
            let initial: RemoteBrowserSessionState? = self.lock.withLock {
                self.sessionSubscribers[environmentID, default: [:]][token] = continuation
                guard let st = self.envStates[environmentID] else { return nil }
                return st.isConnected && st.sessionGeneration > 0 ? .connected(generation: st.sessionGeneration) : .disconnected
            }
            if let initial { continuation.yield(initial) }
            continuation.onTermination = { [weak self] _ in
                self?.lock.withLock {
                    self?.sessionSubscribers[environmentID]?.removeValue(forKey: token)
                    if self?.sessionSubscribers[environmentID]?.isEmpty == true { self?.sessionSubscribers.removeValue(forKey: environmentID) }
                }
            }
        }
    }

    func subscribeBrowserTabs(
        environmentID: String,
        rawThreadID: String,
        remoteNodeID: String? = nil
    ) -> AsyncStream<[RemoteBrowserTab]> {
        let token = UUID()
        let key = Self.envThreadKey(environmentID, rawThreadID, remoteNodeID: remoteNodeID)
        return AsyncStream(bufferingPolicy: .bufferingNewest(16)) { continuation in
            let initial: [RemoteBrowserTab] = self.lock.withLock {
                self.tabSubscribersByEnvThread[key, default: [:]][token] = continuation
                return self.browserTabsByEnvThread[key]?.tabs ?? []
            }
            continuation.yield(initial)
            continuation.onTermination = { [weak self] _ in
                self?.lock.withLock {
                    self?.tabSubscribersByEnvThread[key]?.removeValue(forKey: token)
                    if self?.tabSubscribersByEnvThread[key]?.isEmpty == true { self?.tabSubscribersByEnvThread.removeValue(forKey: key) }
                }
            }
        }
    }

    func registerFrameSubscriber(
        subID: String,
        environmentID: String,
        surface: RemoteBrowserSurface = .browser,
        targetID: String = "default",
        continuation: AsyncStream<RemoteBrowserFrameEvent>.Continuation
    ) {
        lock.withLock {
            frameSubscribersBySubID[subID] = FrameSubscriber(environmentID: environmentID, continuation: continuation)
        }
        let access: RustLiveViewAccessMode = switch browserLiveAccess(for: environmentID, surface: surface) {
        case .off: .off
        case .viewOnly: .viewOnly
        case .watchAndControl: .control
        }
        let liveStore = store(for: environmentID)
        _ = liveStore.openSession(
            sessionID: subID,
            targetKind: surface == .browser ? .browserTab : .desktopApp,
            targetID: targetID.isEmpty ? "default" : targetID,
            accessMode: access
        )
        liveStore.setSessionStatus(sessionID: subID, status: .streaming)
    }

    func unregisterFrameSubscriber(subID: String) {
        let removed: FrameSubscriber? = lock.withLock { frameSubscribersBySubID.removeValue(forKey: subID) }
        if let removed {
            _ = store(for: removed.environmentID).closeSession(sessionID: subID)
        }
    }

    func subscribeControlUpdates(
        environmentID: String,
        rawThreadID: String,
        surface: RemoteBrowserSurface,
        tabID: String?,
        remoteNodeID: String? = nil
    ) -> AsyncStream<RemoteBrowserControlState?> {
        let token = UUID()
        let key = Self.controlKey(environmentID, rawThreadID, surface, remoteNodeID: remoteNodeID)
        return AsyncStream(bufferingPolicy: .bufferingNewest(16)) { continuation in
            self.lock.withLock {
                self.controlSubscribersByKey[key, default: [:]][token] = ControlSubscriber(tabID: tabID, continuation: continuation)
            }
            continuation.onTermination = { [weak self] _ in
                self?.lock.withLock {
                    self?.controlSubscribersByKey[key]?.removeValue(forKey: token)
                    if self?.controlSubscribersByKey[key]?.isEmpty == true { self?.controlSubscribersByKey.removeValue(forKey: key) }
                }
            }
        }
    }

    // MARK: - Parsing Helpers

    private static func parseLiveAccessMode(_ raw: Any?) -> DeviceLiveAccessMode? {
        (raw as? String).flatMap { DeviceLiveAccessMode(rawValue: $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) }
    }

    private static func curtainReason(for wire: String) -> RustLiveViewCurtainReason {
        switch wire.lowercased() {
        case "secure_field": return .secureField
        case "screen_locked": return .screenLocked
        case "private_window": return .privateWindow
        case "app_not_approved": return .appNotApproved
        case "permission_missing": return .permissionMissing
        case "live_access_off": return .accessOff
        default: return .unknown
        }
    }

    static func parseControlState(_ obj: [String: Any]) -> RemoteBrowserControlState? {
        guard let controllerStr = obj["controller"] as? String else { return nil }
        return RemoteBrowserControlState(
            tabId: (obj["tabId"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            controller: RemoteBrowserController(wire: controllerStr),
            canOperate: (obj["canOperate"] as? Bool) ?? false,
            generation: LiveGoatCoreClientProjections.uint64Value(obj["generation"]).map(Int.init) ?? 0,
            viewportWidth: LiveGoatCoreClientProjections.uint64Value(obj["viewportWidth"]).map(Int.init),
            viewportHeight: LiveGoatCoreClientProjections.uint64Value(obj["viewportHeight"]).map(Int.init)
        )
    }

    static func parsePreviewFrameEvent(_ eventObj: [String: Any], tabID: String?) -> RemoteBrowserFrameEvent? {
        guard let eventType = (eventObj["type"] as? String)?.lowercased() else { return nil }
        if eventType == "unavailable" {
            return .unavailable(reason: (eventObj["reason"] as? String) ?? "load_failed")
        }
        guard eventType == "frame",
              let seq = LiveGoatCoreClientProjections.uint64Value(eventObj["seq"]).map(Int.init),
              let width = LiveGoatCoreClientProjections.uint64Value(eventObj["width"]).map(Int.init),
              let height = LiveGoatCoreClientProjections.uint64Value(eventObj["height"]).map(Int.init),
              let dataB64 = eventObj["data"] as? String,
              let data = Data(base64Encoded: dataB64) else { return nil }
        let extractPoint: ([String: Any]?) -> RemoteBrowserNormalizedPoint? = { obj in
            guard let obj else { return nil }
            if let fx = (obj["fx"] as? NSNumber)?.doubleValue, let fy = (obj["fy"] as? NSNumber)?.doubleValue, fx.isFinite, fy.isFinite {
                return RemoteBrowserNormalizedPoint(x: min(1, max(0, fx)), y: min(1, max(0, fy)))
            }
            if let x = (obj["x"] as? NSNumber)?.doubleValue, let y = (obj["y"] as? NSNumber)?.doubleValue, x.isFinite, y.isFinite {
                return RemoteBrowserNormalizedPoint(x: min(1, max(0, x)), y: min(1, max(0, y)))
            }
            return nil
        }
        let cursorState = eventObj["cursorState"] as? [String: Any]
        let cursor = eventObj["cursor"] as? [String: Any]
        let cursorPhase = (cursorState?["phase"] as? String) ?? (cursor?["phase"] as? String)
        let phaseHidden = cursorPhase.map { $0.lowercased() == "hidden" || $0.lowercased() == "yielded" } ?? false
        let cursorPoint: RemoteBrowserNormalizedPoint? = phaseHidden ? nil : (
            extractPoint(cursorState?["point"] as? [String: Any])
                ?? extractPoint(cursorState?["position"] as? [String: Any])
                ?? extractPoint(cursorState)
                ?? extractPoint(cursor?["point"] as? [String: Any])
                ?? extractPoint(cursor?["position"] as? [String: Any])
                ?? extractPoint(cursor)
        )
        return .frame(RemoteBrowserFrame(
            tabId: (eventObj["tabId"] as? String) ?? tabID,
            seq: seq, width: width, height: height,
            viewportWidth: LiveGoatCoreClientProjections.uint64Value(eventObj["viewportWidth"]).map(Int.init),
            viewportHeight: LiveGoatCoreClientProjections.uint64Value(eventObj["viewportHeight"]).map(Int.init),
            mime: (eventObj["mime"] as? String) ?? "image/jpeg",
            data: data,
            capturedAtMs: LiveGoatCoreClientProjections.uint64Value(eventObj["capturedAt"]).map(Int64.init),
            cursor: cursorPoint,
            cursorPhase: cursorPhase
        ))
    }
}
