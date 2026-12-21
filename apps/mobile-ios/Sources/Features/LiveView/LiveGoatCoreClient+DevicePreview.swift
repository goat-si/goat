import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - LiveGoatCoreClient Device Preview Relay

extension LiveGoatCoreClient {
    public func devicePreviewLoadSnapshot(environmentID: String?, threadID: String) async throws -> DeviceServiceSnapshot {
        let target = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        let envID = target.transportEnvironmentID
        _ = try requireDeviceSocket(for: envID)
        if let httpObj = try await performDeviceHttpJSON(environmentID: envID, method: "GET", path: "/api/device/state") {
            let snap = Self.parseDeviceServiceSnapshot(httpObj, requestedThreadID: threadID, rawThreadID: target.rawThreadID)
            frames.livePreview.recordDeviceSnapshot(environmentID: envID, devices: snap.devices)
            return snap
        }
        throw DevicePreviewError.transport("Device preview is not available on this paired phone connection.")
    }

    public func devicePreviewLiveAccess(environmentID: String?) async -> DeviceLiveAccessReading {
        guard let envID = try? resolveLivePreviewTransportEnvironmentID(explicit: environmentID) else { return .unavailable }
        return frames.livePreview.deviceLiveAccess(for: envID, isConnected: (try? requireAttachedSocket(for: envID)) != nil)
    }

    public func devicePreviewOpenStream(environmentID: String?, deviceKey: String) async throws -> AsyncStream<DeviceStreamEvent> {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        guard let (hostID, deviceID) = Self.parseDeviceKey(deviceKey) else {
            throw DevicePreviewError.deviceNotFound(key: deviceKey)
        }
        let cached = frames.livePreview.cachedDevice(environmentID: envID, deviceKey: deviceKey)
        let isPhysicalIos = (cached?.physical == true && cached?.platform == .ios)
        let platform = cached?.platform ?? .ios

        return AsyncStream(bufferingPolicy: .bufferingNewest(16)) { continuation in
            let streamState = DeviceHubStreamStateBox()
            let hubTask: Task<Void, Never>? = isPhysicalIos ? nil : Task { [weak self] in
                guard let self else { return }
                await self.runDeviceHubSocketLoop(
                    environmentID: envID,
                    hostID: hostID,
                    deviceID: deviceID,
                    deviceKey: deviceKey,
                    platform: platform,
                    streamState: streamState,
                    continuation: continuation
                )
            }
            let pollTask = Task { [weak self] in
                guard let self else { continuation.finish(); return }
                continuation.yield(.status(.connecting))
                var hasReceivedFrame = false
                var consecutiveErrors = 0
                let pollIntervalMs = isPhysicalIos
                    ? PhysicalIosDeviceEndpoints.pollIntervalMs
                    : DeviceHubProxyEndpoints.hubScreenshotPollIntervalMs
                while !Task.isCancelled {
                    // When the live hub WebSocket is delivering video frames directly, skip redundant HTTP polling.
                    if !isPhysicalIos, streamState.hasLiveVideoFrames {
                        hasReceivedFrame = true
                        consecutiveErrors = 0
                        try? await Task.sleep(for: .milliseconds(pollIntervalMs))
                        continue
                    }
                    do {
                        let nextSeq = streamState.nextSeq()
                        let frame: DevicePreviewFrame
                        if isPhysicalIos {
                            frame = try await self.fetchPhysicalIosFrame(environmentID: envID, deviceID: deviceID, nextSeq: nextSeq)
                        } else if let hubFrame = try await self.fetchDeviceHubProxyFrame(
                            environmentID: envID, hostID: hostID, deviceID: deviceID, platform: platform, nextSeq: nextSeq
                        ) {
                            frame = hubFrame
                        } else if streamState.hasOpenHubSession || streamState.isHubProbePending {
                            // Never let an HTTP 404 kill a live WS-only stream while the hub WS is open or connecting.
                            try? await Task.sleep(for: .milliseconds(pollIntervalMs))
                            continue
                        } else {
                            throw DevicePreviewError.transport("Device streaming is not available on this paired phone connection.")
                        }
                        if consecutiveErrors > 0, hasReceivedFrame { continuation.yield(.stalled(nil)) }
                        consecutiveErrors = 0
                        if !hasReceivedFrame {
                            hasReceivedFrame = true
                            continuation.yield(.status(.streaming))
                            if isPhysicalIos {
                                continuation.yield(.inputConnected(true))
                            } else if streamState.markHttpFrameReceivedAndClaimFallbackInput() {
                                continuation.yield(.inputConnected(true))
                            }
                        }
                        continuation.yield(.frame(frame))
                        try? await Task.sleep(for: .milliseconds(pollIntervalMs))
                    } catch let err as DevicePreviewError where err == .unauthorized {
                        continuation.yield(.unauthorized)
                        continuation.finish()
                        return
                    } catch {
                        if Task.isCancelled { break }
                        // While a live hub WS session is open, HTTP screenshot errors must not terminate the WS stream.
                        if !isPhysicalIos, streamState.hasOpenHubSession {
                            try? await Task.sleep(for: .milliseconds(pollIntervalMs))
                            continue
                        }
                        consecutiveErrors += 1
                        let message = error.localizedDescription
                        if hasReceivedFrame {
                            continuation.yield(.stalled(message))
                        } else if consecutiveErrors >= 2 {
                            continuation.yield(.status(.error(message)))
                            continuation.finish()
                            return
                        }
                        try? await Task.sleep(for: .milliseconds(PhysicalIosDeviceEndpoints.retryDelayMs(consecutiveErrors: consecutiveErrors)))
                    }
                }
                continuation.finish()
            }
            continuation.onTermination = { [weak self] _ in
                pollTask.cancel()
                hubTask?.cancel()
                guard let self, !isPhysicalIos else { return }
                // Unregister & close ONLY this stream's own hub session (never clobbering a replacement stream).
                if let owned = streamState.takeOwnedSession() {
                    self.frames.livePreview.unregisterHubSession(environmentID: envID, deviceKey: deviceKey, sessionID: owned.id)
                    Task { await owned.close(reason: "stream_terminated") }
                }
            }
        }
    }

    public func devicePreviewSend(environmentID: String?, command: DeviceInputCommand, deviceKey: String) async throws {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        guard let (hostID, deviceID) = Self.parseDeviceKey(deviceKey) else {
            throw DevicePreviewError.deviceNotFound(key: deviceKey)
        }
        let cached = frames.livePreview.cachedDevice(environmentID: envID, deviceKey: deviceKey)
        let platform = cached?.platform ?? .ios
        if cached?.physical == true && platform == .ios {
            guard let act = PhysicalIosActCommand(command) else { return }
            struct ActBody: Encodable { let command: PhysicalIosActCommand }
            let bodyText = String(decoding: try JSONEncoder().encode(ActBody(command: act)), as: UTF8.self)
            let path = "/api/device/physical-ios/\(PhysicalIosDeviceEndpoints.encodeURIComponent(deviceID))/act"
            try await sendDevicePost(environmentID: envID, path: path, bodyText: bodyText, timeoutMs: UInt64(PhysicalIosDeviceEndpoints.screenshotTimeoutMs))
            return
        }

        // Priority 1: Live simulator/emulator hub WebSocket (`serve-sim/helper/ws`, `serve-emu/ws`,
        // or `/ws/device-stream`), matching RN `device-stream.browser.ts` / `stream.ts`.
        if let activeSession = frames.livePreview.activeHubSession(environmentID: envID, deviceKey: deviceKey) {
            if activeSession.hasExplicitInputRestriction {
                throw DevicePreviewError.transport("The device's input is not available.")
            }
            if activeSession.isInputReady {
                let nextOrientation: String? = (command == .button(.rotate) && platform == .ios)
                    ? frames.livePreview.nextDeviceOrientation(environmentID: envID, deviceKey: deviceKey)
                    : nil
                do {
                    if try await activeSession.send(command, nextOrientation: nextOrientation) {
                        if let nextOrientation, platform == .ios {
                            frames.livePreview.recordDeviceOrientation(environmentID: envID, deviceKey: deviceKey, orientation: nextOrientation)
                        }
                        return
                    }
                } catch {
                    // Socket closed or rejected mid-send: detach stale session and fall through to HTTP fallback.
                    frames.livePreview.unregisterHubSession(environmentID: envID, deviceKey: deviceKey, sessionID: activeSession.id)
                    await activeSession.close(reason: "send_failed")
                }
            }
        }

        // Priority 2: HTTP orientation action (`/api/device/action`).
        if case .button(.rotate) = command {
            let nextOrientation = frames.livePreview.nextDeviceOrientation(environmentID: envID, deviceKey: deviceKey)
            let body = DeviceHubProxyEndpoints.setOrientationBody(hostId: hostID, deviceId: deviceID, orientation: nextOrientation)
            if let _ = try await performDeviceHttpJSON(environmentID: envID, method: "POST", path: DeviceHubProxyEndpoints.actionPath, jsonBody: body) {
                frames.livePreview.recordDeviceOrientation(environmentID: envID, deviceKey: deviceKey, orientation: nextOrientation)
                return
            }
            throw DevicePreviewError.transport("Device rotation is not supported over remote phone relay.")
        }

        // Priority 3: Pen HTTP simulator/emulator phone-relay input (`/api/device/input`) with canonical
        // `PhoneRelayInput` schema. Synthesizes live touch phases into atomic tap/swipe so drag gestures
        // survive request-based transport, and fails closed on 404 without calling `LocalUiOnly` RPCs.
        let effectiveCommand: DeviceInputCommand
        if case .touch(let phase, let pt) = command {
            guard let synthesized = frames.livePreview.synthesizeTouch(environmentID: envID, deviceKey: deviceKey, phase: phase, point: pt) else { return }
            effectiveCommand = synthesized
        } else {
            effectiveCommand = command
        }
        switch effectiveCommand {
        case .touch(.begin, _), .touch(.move, _), .key(_, isDown: false):
            return
        case .button(.back) where platform == .ios:
            return
        case .button(.rotate):
            throw DevicePreviewError.transport("Device rotation is not supported over remote phone relay.")
        default:
            guard let relayInput = Self.encodePhoneRelayInput(effectiveCommand) else { return }
            let body = DeviceHubProxyEndpoints.phoneRelayInputBody(
                hostId: hostID,
                deviceId: deviceID,
                platform: platform,
                input: relayInput
            )
            if (try await performDeviceHttpJSON(
                environmentID: envID,
                method: "POST",
                path: DeviceHubProxyEndpoints.inputPath,
                jsonBody: body
            )) != nil {
                return
            }
            throw DevicePreviewError.transport("Device input is not available on this paired phone connection.")
        }
    }

    // MARK: - Live Hub WebSocket Lifecycle

    private func runDeviceHubSocketLoop(
        environmentID: String,
        hostID: String,
        deviceID: String,
        deviceKey: String,
        platform: DevicePreviewPlatform,
        streamState: DeviceHubStreamStateBox,
        continuation: AsyncStream<DeviceStreamEvent>.Continuation
    ) async {
        // Production `PenTransportManager` only permits binary frames on `/ws/speech/*`, so for iOS
        // simulators on real Pen sockets we target the text-JSON `/ws/device-stream` route (and for
        // Android emulators `serve-emu/ws`, which is already text-JSON). Custom/binary openers use
        // the standard hub paths.
        let hasCustomOpener = frames.livePreview.deviceHubSocketOpener() != nil
        let wsPath: String = if !hasCustomOpener, platform == .ios {
            DeviceHubProxyEndpoints.unifiedDeviceStreamWebSocketPath(platform: platform, deviceId: deviceID, hostId: hostID)
        } else {
            DeviceHubProxyEndpoints.hubWebSocketPath(platform: platform, deviceId: deviceID, hostId: hostID)
        }
        let encoding = DeviceHubWireEncoding.forPath(wsPath, platform: platform)

        var everOpened = false
        var retryAttempt = 0
        let maxRetries = 4

        while !Task.isCancelled {
            let channel: any DeviceHubSocketChannel
            do {
                channel = try await openDeviceHubSocket(environmentID: environmentID, wsPath: wsPath)
            } catch let err as DevicePreviewError where err == .unauthorized {
                streamState.markHubProbeSettled()
                continuation.yield(.unauthorized)
                continuation.finish()
                return
            } catch {
                streamState.markHubProbeSettled()
                if !everOpened, streamState.claimFallbackInputIfHttpReady() {
                    continuation.yield(.inputConnected(true))
                }
                // Initial dial failure (e.g., 404 on a host without WS mounted): fall back cleanly to HTTP polling.
                guard everOpened, retryAttempt < maxRetries, !Task.isCancelled else { return }
                retryAttempt += 1
                let delayMs = min(8_000, 1_000 * (1 << (retryAttempt - 1)))
                try? await Task.sleep(for: .milliseconds(delayMs))
                continue
            }

            if Task.isCancelled {
                await channel.close(reason: "cancelled_after_open")
                return
            }

            everOpened = true
            let session = DeviceHubActiveSession(platform: platform, encoding: encoding, channel: channel)
            streamState.setOwnedSession(session)
            streamState.markHubProbeSettled()
            let previous = frames.livePreview.registerHubSession(environmentID: environmentID, deviceKey: deviceKey, session: session)
            if let previous { await previous.close(reason: "replaced_by_new_stream") }

            if encoding != .iosServeSimBinary, let connected = session.applyExplicitInputConnected(true) {
                continuation.yield(.inputConnected(connected))
            }

            var closedUnauthorized = false
            var sawHealthyInbound = false
            eventLoop: for await event in channel.events {
                if Task.isCancelled { break }
                switch event {
                case .opened:
                    if encoding != .iosServeSimBinary, let connected = session.applyExplicitInputConnected(true) {
                        continuation.yield(.inputConnected(connected))
                    }
                case .binary(let data):
                    if let decoded = DeviceHubStreamCodec.decodeInboundBinary(data, platform: platform) {
                        sawHealthyInbound = true
                        handleDeviceHubInbound(
                            decoded,
                            session: session,
                            environmentID: environmentID,
                            deviceKey: deviceKey,
                            streamState: streamState,
                            continuation: continuation
                        )
                    }
                case .text(let text):
                    if let decoded = DeviceHubStreamCodec.decodeInboundText(text) {
                        if case .unauthorized = decoded {
                            closedUnauthorized = true
                        } else {
                            sawHealthyInbound = true
                        }
                        handleDeviceHubInbound(
                            decoded,
                            session: session,
                            environmentID: environmentID,
                            deviceKey: deviceKey,
                            streamState: streamState,
                            continuation: continuation
                        )
                        if closedUnauthorized { break eventLoop }
                    }
                case .closed(let code, _):
                    session.markClosed()
                    if code == 1008 || code == 4401 {
                        closedUnauthorized = true
                        continuation.yield(.unauthorized)
                        continuation.finish()
                    }
                    break eventLoop
                }
            }

            streamState.clearOwnedSession(ifMatches: session.id)
            frames.livePreview.unregisterHubSession(environmentID: environmentID, deviceKey: deviceKey, sessionID: session.id)
            await session.close(reason: "hub_loop_ended")

            if Task.isCancelled || closedUnauthorized { return }
            if sawHealthyInbound { retryAttempt = 0 }
            continuation.yield(.inputConnected(false))
            guard retryAttempt < maxRetries else { return }
            retryAttempt += 1
            let delayMs = min(8_000, 1_000 * (1 << (retryAttempt - 1)))
            try? await Task.sleep(for: .milliseconds(delayMs))
        }
    }

    private func handleDeviceHubInbound(
        _ decoded: DeviceHubInboundEvent,
        session: DeviceHubActiveSession,
        environmentID: String,
        deviceKey: String,
        streamState: DeviceHubStreamStateBox,
        continuation: AsyncStream<DeviceStreamEvent>.Continuation
    ) {
        switch decoded {
        case .screenConfig(let config):
            frames.livePreview.recordDeviceOrientation(environmentID: environmentID, deviceKey: deviceKey, orientation: config.orientation)
            if let connected = session.applyScreenConfig(config) {
                continuation.yield(.inputConnected(connected))
            }
        case .inputAdmitted:
            if let connected = session.applyIosInputAdmitted() {
                continuation.yield(.inputConnected(connected))
            }
        case .inputConnected(let connected):
            if let changed = session.applyExplicitInputConnected(connected) {
                continuation.yield(.inputConnected(changed))
            }
        case .status(let status):
            continuation.yield(.status(status))
        case let .rawFrame(width, height, data):
            let firstWsFrame = !session.hasLiveVideoFrames
            session.markWsFramesActive()
            if firstWsFrame {
                continuation.yield(.status(.streaming))
            }
            continuation.yield(.frame(DevicePreviewFrame(seq: streamState.nextSeq(), width: width, height: height, imageData: data)))
        case .unauthorized:
            continuation.yield(.unauthorized)
            continuation.finish()
        }
    }

    private func openDeviceHubSocket(environmentID: String, wsPath: String) async throws -> any DeviceHubSocketChannel {
        if let customOpener = frames.livePreview.deviceHubSocketOpener() {
            return try await customOpener(environmentID, wsPath)
        }
        #if canImport(GoatClientCore)
        guard bridge is UniFFINativeClientBridge,
              let machine = lock.withLock({ pairedMachines[environmentID] }) else {
            throw DevicePreviewError.transport("Device hub WebSocket requires an attached Pen transport.")
        }
        let phoneIdentity = try LiveGoatCoreClientPairing.loadPhoneIdentity(for: machine, bridge: bridge, store: machineStore)
        let resolvedRelays = LiveGoatCoreClientPairing.resolvedRelays(
            relays: machine.relays,
            direct: machine.direct,
            compiledRelays: bridge.compiledRelays()
        )
        var config = defaultPenTransportConfig()
        config.channel = identity.penChannel == .dev ? .dev : .release
        let transport = try PenTransportManager(config: config)
        let socketID = "device-hub-\(UUID().uuidString)"
        let channel = PenDeviceHubSocketChannel(transport: transport, socketID: socketID)
        let options = PenOpenOptions(
            socketId: socketID,
            generation: 1,
            nodeId: machine.nodeID,
            remoteNoisePubB64: machine.remoteNoisePubB64,
            localNoiseKeyB64: phoneIdentity.noiseKeyB64,
            localSignKeyB64: "",
            relays: resolvedRelays.relays,
            fallbackRelays: resolvedRelays.fallbackRelays,
            direct: machine.direct,
            service: "goat2",
            wsPath: wsPath,
            timeoutMs: 5_000
        )
        do {
            try transport.openSocket(options: options, listener: channel)
            try await channel.waitUntilOpen()
        } catch {
            await channel.close(reason: "open_failed")
            throw error
        }
        return channel
        #else
        throw DevicePreviewError.transport("Device hub WebSocket requires the GoatClientCore Pen runtime.")
        #endif
    }

    public func devicePreviewShutdown(environmentID: String?, deviceKey: String) async throws {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        guard let (hostID, deviceID) = Self.parseDeviceKey(deviceKey) else {
            throw DevicePreviewError.deviceNotFound(key: deviceKey)
        }
        let body = LiveGoatCoreClientProjections.encodeJSON(["hostId": hostID, "deviceId": deviceID])
        try await sendDevicePost(environmentID: envID, path: "/api/device/shutdown", bodyText: body, timeoutMs: 15_000)
    }

    public func devicePreviewRetryHost(environmentID: String?, hostID: String) async throws {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        guard (try await performDeviceHttpJSON(environmentID: envID, method: "POST", path: "/api/device/list", jsonBody: ["retryHostId": hostID])) != nil else {
            throw DevicePreviewError.transport("Device host retry is not available on this paired phone connection.")
        }
    }

    public func devicePreviewInspectTools(environmentID: String?) async throws {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        guard (try await performDeviceHttpJSON(environmentID: envID, method: "POST", path: "/api/device/list", jsonBody: ["inspectOnly": true])) != nil else {
            throw DevicePreviewError.transport("Device tool inspection is not available on this paired phone connection.")
        }
    }

    // MARK: - Device HTTP & Parsing Helpers

    private func requireDeviceSocket(for environmentID: String) throws -> String {
        do { return try requireAttachedSocket(for: environmentID) }
        catch { throw DevicePreviewError.transport("Machine is not connected.") }
    }

    private func sendDevicePost(environmentID: String, path: String, bodyText: String, timeoutMs: UInt64) async throws {
        let req = try makePenHttpRequest(environmentID: environmentID, method: "POST", path: path, headers: ["content-type": "application/json"], bodyText: bodyText, timeoutMs: timeoutMs)
        let resp = try await bridge.penHttpRequest(request: req)
        if resp.status == 401 || resp.status == 403 { throw DevicePreviewError.unauthorized }
        guard (200..<300).contains(resp.status) else {
            throw DevicePreviewError.transport(Self.extractHttpErrorMessage(Data(resp.body.utf8), status: resp.status))
        }
    }

    private func fetchDeviceHubProxyFrame(
        environmentID: String, hostID: String, deviceID: String, platform: DevicePreviewPlatform, nextSeq: UInt64
    ) async throws -> DevicePreviewFrame? {
        let path = DeviceHubProxyEndpoints.screenshotPath(platform: platform, deviceId: deviceID, hostId: hostID)
        guard let req = try? makePenHttpRequest(environmentID: environmentID, method: "GET", path: path, timeoutMs: UInt64(PhysicalIosDeviceEndpoints.screenshotTimeoutMs)),
              let resp = try? await bridge.penHttpFetchData(request: req, maxBytes: 10 * 1024 * 1024) else { return nil }
        if resp.status == 404 || resp.status == 405 || resp.status == 501 { return nil }
        if resp.status == 401 || resp.status == 403 { throw DevicePreviewError.unauthorized }
        guard (200..<300).contains(resp.status), !resp.data.isEmpty else {
            throw DevicePreviewError.transport(Self.extractHttpErrorMessage(resp.data, status: resp.status))
        }
        let dims = PhysicalIosDeviceEndpoints.imageDimensions(resp.data) ?? (width: 390, height: 844)
        return DevicePreviewFrame(seq: nextSeq, width: dims.width, height: dims.height, imageData: resp.data)
    }

    private func fetchPhysicalIosFrame(environmentID: String, deviceID: String, nextSeq: UInt64) async throws -> DevicePreviewFrame {
        let path = "/api/device/physical-ios/\(PhysicalIosDeviceEndpoints.encodeURIComponent(deviceID))/screenshot"
        let req = try makePenHttpRequest(environmentID: environmentID, method: "GET", path: path, timeoutMs: UInt64(PhysicalIosDeviceEndpoints.screenshotTimeoutMs))
        let resp = try await bridge.penHttpFetchData(request: req, maxBytes: 10 * 1024 * 1024)
        if resp.status == 401 || resp.status == 403 { throw DevicePreviewError.unauthorized }
        guard (200..<300).contains(resp.status), !resp.data.isEmpty else {
            throw DevicePreviewError.transport(Self.extractHttpErrorMessage(resp.data, status: resp.status))
        }
        let dims = PhysicalIosDeviceEndpoints.imageDimensions(resp.data) ?? (width: 390, height: 844)
        return DevicePreviewFrame(seq: nextSeq, width: dims.width, height: dims.height, imageData: resp.data)
    }

    private func performDeviceHttpJSON(environmentID: String, method: String, path: String, jsonBody: [String: Any]? = nil) async throws -> [String: Any]? {
        let bodyText = jsonBody.map { LiveGoatCoreClientProjections.encodeJSON($0) }
        let headers = bodyText != nil ? ["content-type": "application/json", "accept": "application/json"] : ["accept": "application/json"]
        let req: PenHttpRequest
        do { req = try makePenHttpRequest(environmentID: environmentID, method: method, path: path, headers: headers, bodyText: bodyText, timeoutMs: 10_000) }
        catch { throw Self.mapDeviceError(error) }
        let resp: PenHttpUploadResponse
        do { resp = try await bridge.penHttpRequest(request: req) }
        catch is CancellationError { throw CancellationError() }
        catch { throw Self.mapDeviceError(error) }
        if resp.status == 404 || resp.status == 405 || resp.status == 501 { return nil }
        if resp.status == 401 || resp.status == 403 { throw DevicePreviewError.unauthorized }
        guard (200..<300).contains(resp.status) else {
            throw DevicePreviewError.transport(Self.extractHttpErrorMessage(Data(resp.body.utf8), status: resp.status))
        }
        return LiveGoatCoreClientProjections.parseJSONObject(resp.body) ?? [:]
    }

    static func encodePhoneRelayInput(_ command: DeviceInputCommand) -> [String: Any]? {
        func scale(_ v: Double) -> Int { min(10_000, max(0, Int((v * 10_000.0).rounded()))) }
        switch command {
        case .tap(let pt), .touch(.end, let pt): return ["type": "tap", "x": scale(pt.x), "y": scale(pt.y)]
        case let .swipe(from, to, durationMs):
            return ["type": "swipe", "x1": scale(from.x), "y1": scale(from.y), "x2": scale(to.x), "y2": scale(to.y), "durationMs": min(5_000, max(1, durationMs))]
        case .button(let btn):
            let name: String? = switch btn { case .home: "home"; case .appSwitcher: "appSwitcher"; case .back: "back"; case .rotate: nil }
            return name.map { ["type": "button", "name": $0] }
        case .touch(.begin, _), .touch(.move, _): return nil
        case .key(let press, let isDown):
            guard isDown, let domKey = domKeyName(for: press) else { return nil }
            return ["type": "pressKey", "key": domKey]
        }
    }

    private static func domKeyName(for press: DeviceKeyPress) -> String? {
        switch press.hidUsage {
        case 0x28, 0x58: return "Enter"
        case 0x29: return "Escape"
        case 0x2A: return "Backspace"
        case 0x2B: return "Tab"
        case 0x2C: return "Space"
        case 0x4A: return "Home"
        case 0x4B: return "PageUp"
        case 0x4C: return "Delete"
        case 0x4D: return "End"
        case 0x4E: return "PageDown"
        case 0x4F: return "ArrowRight"
        case 0x50: return "ArrowLeft"
        case 0x51: return "ArrowDown"
        case 0x52: return "ArrowUp"
        default:
            return (press.characters.count == 1 && (press.characters.unicodeScalars.first.map { $0.value >= 0x20 && $0.value <= 0x7E } == true))
                ? press.characters : nil
        }
    }

    static func parseDeviceKey(_ deviceKey: String) -> (hostID: String, deviceID: String)? {
        guard let data = deviceKey.data(using: .utf8),
              let pair = try? JSONDecoder().decode([String].self, from: data),
              pair.count == 2, !pair[1].isEmpty else { return nil }
        return (pair[0], pair[1])
    }

    static func parseDeviceServiceSnapshot(_ obj: [String: Any], requestedThreadID: String, rawThreadID: String) -> DeviceServiceSnapshot {
        let hosts: [DeviceHostRecord] = ((obj["hosts"] as? [[String: Any]]) ?? []).compactMap { h in
            guard let id = h["id"] as? String, !id.isEmpty else { return nil }
            let label = (h["label"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? id
            let tools = (h["tools"] as? [String: Any]).map { t -> DeviceToolVersions in
                func one(_ r: Any?) -> DeviceToolVersion {
                    let d = r as? [String: Any]
                    return DeviceToolVersion(requiredVersion: (d?["requiredVersion"] as? String) ?? "", installedVersions: (d?["installedVersions"] as? [String]) ?? [], runningVersion: d?["runningVersion"] as? String)
                }
                return DeviceToolVersions(hub: one(t["hub"]), agent: one(t["agent"]))
            }
            return DeviceHostRecord(id: id, label: label, tools: tools, toolInspectionError: h["toolInspectionError"] as? String)
        }
        var hostStatuses: [String: DeviceHostStatusRecord] = [:]
        for (k, v) in (obj["hostStatuses"] as? [String: Any]) ?? [:] {
            if let sObj = v as? [String: Any], let s = (sObj["status"] as? String).flatMap({ DeviceHostStatus(rawValue: $0.lowercased()) }) {
                hostStatuses[k] = DeviceHostStatusRecord(status: s, detail: sObj["detail"] as? String)
            } else if let s = (v as? String).flatMap({ DeviceHostStatus(rawValue: $0.lowercased()) }) {
                hostStatuses[k] = DeviceHostStatusRecord(status: s)
            }
        }
        let devices: [DeviceSummaryRecord] = ((obj["devices"] as? [[String: Any]]) ?? []).compactMap { d in
            guard let hostID = d["hostId"] as? String, let id = d["id"] as? String, !id.isEmpty,
                  let platform = (d["platform"] as? String).flatMap({ DevicePreviewPlatform(rawValue: $0.lowercased()) }) else { return nil }
            return DeviceSummaryRecord(hostId: hostID, id: id, platform: platform, name: (d["name"] as? String) ?? "", version: (d["version"] as? String) ?? "", booted: (d["booted"] as? Bool) ?? false, physical: (d["physical"] as? Bool) ?? false)
        }
        let sessions: [DeviceSessionRecord] = ((obj["sessions"] as? [[String: Any]]) ?? []).compactMap { s in
            guard let sTid = s["threadId"] as? String, let hostID = s["hostId"] as? String, let deviceID = s["deviceId"] as? String,
                  let platform = (s["platform"] as? String).flatMap({ DevicePreviewPlatform(rawValue: $0.lowercased()) }) else { return nil }
            let matched = (sTid == rawThreadID || sTid == requestedThreadID) ? requestedThreadID : sTid
            return DeviceSessionRecord(threadId: matched, hostId: hostID, deviceId: deviceID, platform: platform, openedAt: (s["openedAt"] as? String) ?? "")
        }
        return DeviceServiceSnapshot(hosts: hosts, hostStatuses: hostStatuses, devices: devices, sessions: sessions, supportsHostRetry: true, supportsToolInspection: true)
    }

    private static func extractHttpErrorMessage(_ data: Data, status: Int) -> String {
        if let text = String(data: data, encoding: .utf8), let obj = LiveGoatCoreClientProjections.parseJSONObject(text) {
            if let err = (obj["error"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !err.isEmpty { return err }
            if let msg = (obj["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !msg.isEmpty { return msg }
        }
        return "Device request failed (HTTP \(status))."
    }

    private static func mapDeviceError(_ error: any Error) -> DevicePreviewError {
        if let existing = error as? DevicePreviewError { return existing }
        let msg = error.localizedDescription
        let lower = msg.lowercased()
        if lower.contains("unauthorized") || lower.contains("401") || lower.contains("403") { return .unauthorized }
        if lower.contains("local_ui_only") || lower.contains("local ui only") || lower.contains("not allowed over pen") {
            return .transport("Device streaming is not available on this paired phone connection.")
        }
        return .transport(msg)
    }
}

/// Per-stream state box keeping sequence generation, hub probe settlement, and owned session identity
/// strictly scoped to one `openStream` invocation so `onTermination` never clobbers a replacement stream.
private final class DeviceHubStreamStateBox: @unchecked Sendable {
    private let lock = NSLock()
    private var seq: UInt64 = 0
    private var ownedSession: DeviceHubActiveSession?
    private var hubProbePending = true
    private var everOpenedHub = false
    private var hasReceivedHttpFrame = false
    private var emittedHttpFallbackInput = false

    func nextSeq() -> UInt64 {
        lock.withLock {
            seq &+= 1
            return seq
        }
    }

    var isHubProbePending: Bool { lock.withLock { hubProbePending } }

    func markHubProbeSettled() {
        lock.withLock { hubProbePending = false }
    }

    func setOwnedSession(_ session: DeviceHubActiveSession) {
        lock.withLock {
            everOpenedHub = true
            ownedSession = session
        }
    }

    func markHttpFrameReceivedAndClaimFallbackInput() -> Bool {
        lock.withLock {
            hasReceivedHttpFrame = true
            return claimFallbackInputLocked()
        }
    }

    func claimFallbackInputIfHttpReady() -> Bool {
        lock.withLock { claimFallbackInputLocked() }
    }

    private func claimFallbackInputLocked() -> Bool {
        guard !emittedHttpFallbackInput,
              hasReceivedHttpFrame,
              !hubProbePending,
              !everOpenedHub,
              ownedSession == nil,
              ownedSession?.hasExplicitInputRestriction != true else {
            return false
        }
        emittedHttpFallbackInput = true
        return true
    }

    func clearOwnedSession(ifMatches sessionID: UUID) {
        lock.withLock {
            if ownedSession?.id == sessionID { ownedSession = nil }
        }
    }

    func takeOwnedSession() -> DeviceHubActiveSession? {
        lock.withLock {
            defer { ownedSession = nil }
            return ownedSession
        }
    }

    var hasOpenHubSession: Bool {
        lock.withLock { ownedSession?.isOpen == true }
    }

    var hasLiveVideoFrames: Bool {
        lock.withLock { ownedSession?.hasLiveVideoFrames == true }
    }

    var hasExplicitInputRestriction: Bool {
        lock.withLock { ownedSession?.hasExplicitInputRestriction == true }
    }
}
