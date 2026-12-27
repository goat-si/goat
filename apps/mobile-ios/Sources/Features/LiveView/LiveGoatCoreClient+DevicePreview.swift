import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - LiveGoatCoreClient Device Preview Relay (`R-19D` `DeviceStreamSessionHandle`)

extension LiveGoatCoreClient {
    public func devicePreviewLoadSnapshot(environmentID: String?, threadID: String) async throws -> DeviceServiceSnapshot {
        let target = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        _ = try requireDeviceSocket(for: target.transportEnvironmentID)
        guard let obj = try await performDeviceHttpJSON(environmentID: target.transportEnvironmentID, method: "GET", path: "/api/device/state") else {
            throw DevicePreviewError.transport(GoatL10n.sourceText("Device preview is not available on this paired phone connection."))
        }
        let snap = Self.parseDeviceServiceSnapshot(obj, requestedThreadID: threadID, rawThreadID: target.rawThreadID)
        frames.livePreview.recordDeviceSnapshot(environmentID: target.transportEnvironmentID, devices: snap.devices)
        return snap
    }

    public func devicePreviewLiveAccess(environmentID: String?) async -> DeviceLiveAccessReading {
        guard let envID = try? resolveLivePreviewTransportEnvironmentID(explicit: environmentID) else { return .unavailable }
        return frames.livePreview.deviceLiveAccess(for: envID, isConnected: (try? requireAttachedSocket(for: envID)) != nil)
    }

    public func devicePreviewOpenStream(environmentID: String?, deviceKey: String) async throws -> AsyncStream<DeviceStreamEvent> {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        guard let (hostID, deviceID) = Self.parseDeviceKey(deviceKey) else { throw DevicePreviewError.deviceNotFound(key: deviceKey) }
        let cached = frames.livePreview.cachedDevice(environmentID: envID, deviceKey: deviceKey)
        let isPhysicalIos = (cached?.physical == true && cached?.platform == .ios), platform = cached?.platform ?? .ios

        return AsyncStream(bufferingPolicy: .bufferingNewest(16)) { continuation in
            let state = DeviceHubStreamStateBox()
            let hubTask: Task<Void, Never>? = isPhysicalIos ? nil : Task { [weak self] in
                await self?.runDeviceHubSocketLoop(environmentID: envID, hostID: hostID, deviceID: deviceID, deviceKey: deviceKey, platform: platform, streamState: state, continuation: continuation)
            }
            let pollTask = Task { [weak self] in
                guard let self else { continuation.finish(); return }
                continuation.yield(.status(.connecting))
                var hasFrame = false, consecutiveErrors = 0
                let intervalMs = isPhysicalIos ? PhysicalIosDeviceEndpoints.pollIntervalMs : DeviceHubProxyEndpoints.hubScreenshotPollIntervalMs
                while !Task.isCancelled {
                    if !isPhysicalIos, state.hasLiveVideoFrames { hasFrame = true; consecutiveErrors = 0; try? await Task.sleep(for: .milliseconds(intervalMs)); continue }
                    do {
                        let seq = state.nextSeq(), frame: DevicePreviewFrame
                        if isPhysicalIos { frame = try await self.fetchPhysicalIosFrame(environmentID: envID, deviceID: deviceID, nextSeq: seq) }
                        else if let hubFrame = try await self.fetchDeviceHubProxyFrame(environmentID: envID, hostID: hostID, deviceID: deviceID, platform: platform, nextSeq: seq) { frame = hubFrame }
                        else if state.hasOpenHubSession || state.isHubProbePending { try? await Task.sleep(for: .milliseconds(intervalMs)); continue }
                        else { throw DevicePreviewError.transport(GoatL10n.sourceText("Device streaming is not available on this paired phone connection.")) }
                        if consecutiveErrors > 0, hasFrame { continuation.yield(.stalled(nil)) }
                        consecutiveErrors = 0
                        if !hasFrame {
                            hasFrame = true; continuation.yield(.status(.streaming))
                            if isPhysicalIos || state.markHttpFrameReceivedAndClaimFallbackInput() { continuation.yield(.inputConnected(true)) }
                        }
                        continuation.yield(.frame(frame))
                        try? await Task.sleep(for: .milliseconds(intervalMs))
                    } catch let err as DevicePreviewError where err == .unauthorized { continuation.yield(.unauthorized); continuation.finish(); return }
                    catch {
                        if Task.isCancelled { break }
                        if !isPhysicalIos, state.hasOpenHubSession { try? await Task.sleep(for: .milliseconds(intervalMs)); continue }
                        consecutiveErrors += 1
                        if hasFrame { continuation.yield(.stalled(error.localizedDescription)) }
                        else if consecutiveErrors >= 2 { continuation.yield(.status(.error(error.localizedDescription))); continuation.finish(); return }
                        try? await Task.sleep(for: .milliseconds(PhysicalIosDeviceEndpoints.retryDelayMs(consecutiveErrors: consecutiveErrors)))
                    }
                }
                continuation.finish()
            }
            continuation.onTermination = { [weak self] _ in
                pollTask.cancel(); hubTask?.cancel()
                guard let self, !isPhysicalIos, let owned = state.takeOwnedSession() else { return }
                self.frames.livePreview.unregisterHubSession(environmentID: envID, deviceKey: deviceKey, sessionID: owned.id)
                Task { await owned.close(reason: "stream_terminated") }
            }
        }
    }

    public func devicePreviewSend(environmentID: String?, command: DeviceInputCommand, deviceKey: String) async throws {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID)
        _ = try requireDeviceSocket(for: envID)
        guard let (hostID, deviceID) = Self.parseDeviceKey(deviceKey) else { throw DevicePreviewError.deviceNotFound(key: deviceKey) }
        let cached = frames.livePreview.cachedDevice(environmentID: envID, deviceKey: deviceKey), platform = cached?.platform ?? .ios
        if cached?.physical == true && platform == .ios {
            guard let act = PhysicalIosActCommand(command) else { return }
            struct ActBody: Encodable { let command: PhysicalIosActCommand }
            let path = "/api/device/physical-ios/\(PhysicalIosDeviceEndpoints.encodeURIComponent(deviceID))/act"
            try await sendDevicePost(environmentID: envID, path: path, bodyText: String(decoding: try JSONEncoder().encode(ActBody(command: act)), as: UTF8.self), timeoutMs: UInt64(PhysicalIosDeviceEndpoints.screenshotTimeoutMs))
            return
        }

        if let active = frames.livePreview.activeHubSession(environmentID: envID, deviceKey: deviceKey) {
            if active.hasExplicitInputRestriction { throw DevicePreviewError.transport("The device's input is not available.") }
            if active.isInputReady {
                let nextOri = (command == .button(.rotate) && platform == .ios) ? frames.livePreview.nextDeviceOrientation(environmentID: envID, deviceKey: deviceKey) : nil
                do {
                    if try await active.send(command, nextOrientation: nextOri) {
                        if let nextOri, platform == .ios { frames.livePreview.recordDeviceOrientation(environmentID: envID, deviceKey: deviceKey, orientation: nextOri) }
                        return
                    }
                } catch {
                    frames.livePreview.unregisterHubSession(environmentID: envID, deviceKey: deviceKey, sessionID: active.id)
                    await active.close(reason: "send_failed")
                }
            }
        }

        if case .button(.rotate) = command {
            let nextOri = frames.livePreview.nextDeviceOrientation(environmentID: envID, deviceKey: deviceKey)
            let body = DeviceHubProxyEndpoints.setOrientationBody(hostId: hostID, deviceId: deviceID, orientation: nextOri)
            guard (try await performDeviceHttpJSON(environmentID: envID, method: "POST", path: DeviceHubProxyEndpoints.actionPath, jsonBody: body)) != nil else {
                throw DevicePreviewError.transport("Device rotation is not supported over remote phone relay.")
            }
            frames.livePreview.recordDeviceOrientation(environmentID: envID, deviceKey: deviceKey, orientation: nextOri)
            return
        }

        let effective: DeviceInputCommand
        if case .touch(let phase, let pt) = command {
            guard let synth = frames.livePreview.synthesizeTouch(environmentID: envID, deviceKey: deviceKey, phase: phase, point: pt) else { return }
            effective = synth
        } else { effective = command }
        switch effective {
        case .touch(.begin, _), .touch(.move, _), .key(_, isDown: false): return
        case .button(.back) where platform == .ios: return
        case .button(.rotate): throw DevicePreviewError.transport("Device rotation is not supported over remote phone relay.")
        default:
            guard let relayInput = Self.encodePhoneRelayInput(effective) else { return }
            let body = DeviceHubProxyEndpoints.phoneRelayInputBody(hostId: hostID, deviceId: deviceID, platform: platform, input: relayInput)
            guard (try await performDeviceHttpJSON(environmentID: envID, method: "POST", path: DeviceHubProxyEndpoints.inputPath, jsonBody: body)) != nil else {
                throw DevicePreviewError.transport("Device input is not available on this paired phone connection.")
            }
        }
    }

    // MARK: - Live Hub WebSocket Lifecycle

    private func runDeviceHubSocketLoop(
        environmentID: String, hostID: String, deviceID: String, deviceKey: String,
        platform: DevicePreviewPlatform, streamState: DeviceHubStreamStateBox,
        continuation: AsyncStream<DeviceStreamEvent>.Continuation
    ) async {
        let hasCustom = frames.livePreview.deviceHubSocketOpener() != nil
        let trimmedHostID = hostID.trimmingCharacters(in: .whitespacesAndNewlines)
        let nonEmptyHostID: String? = trimmedHostID.isEmpty ? nil : trimmedHostID
        let wsPath: String = hasCustom
            ? DeviceHubProxyEndpoints.hubWebSocketPath(platform: platform, deviceId: deviceID, hostId: nonEmptyHostID)
            : ((try? DeviceHubStreamCodec.normalizeDeviceStreamWsPath(deviceId: deviceID, hostId: nonEmptyHostID, platform: platform))
                ?? DeviceHubProxyEndpoints.unifiedDeviceStreamWebSocketPath(platform: platform, deviceId: deviceID, hostId: nonEmptyHostID))
        let encoding = DeviceHubWireEncoding.forPath(wsPath, platform: platform)
        var everOpened = false, retryAttempt = 0

        while !Task.isCancelled {
            let initialAccessMode: RustLiveViewAccessMode = switch frames.livePreview.deviceLiveAccess(for: environmentID, isConnected: true) {
            case .supported(.off): .off; case .supported(.view): .viewOnly; default: .control
            }
            let channel: any DeviceHubSocketChannel
            do { channel = try await openDeviceHubSocket(environmentID: environmentID, hostID: nonEmptyHostID ?? "local", deviceID: deviceID, platform: platform, wsPath: wsPath, accessMode: initialAccessMode) }
            catch let err as DevicePreviewError where err == .unauthorized { streamState.markHubProbeSettled(); continuation.yield(.unauthorized); continuation.finish(); return }
            catch {
                streamState.markHubProbeSettled()
                if !everOpened, streamState.claimFallbackInputIfHttpReady() { continuation.yield(.inputConnected(true)) }
                guard everOpened, retryAttempt < 4, !Task.isCancelled else { return }
                retryAttempt += 1; try? await Task.sleep(for: .milliseconds(min(8_000, 1_000 * (1 << (retryAttempt - 1))))); continue
            }

            if Task.isCancelled { await channel.close(reason: "cancelled_after_open"); return }
            everOpened = true
            let session = DeviceHubActiveSession(platform: platform, encoding: encoding, channel: channel, initialAccessMode: initialAccessMode)
            streamState.setOwnedSession(session); streamState.markHubProbeSettled()
            if let prev = frames.livePreview.registerHubSession(environmentID: environmentID, deviceKey: deviceKey, session: session) { await prev.close(reason: "replaced_by_new_stream") }
            if encoding != .iosServeSimBinary, let c = session.applyExplicitInputConnected(true) { continuation.yield(.inputConnected(c)) }

            var closedUnauthorized = false, sawHealthy = false
            eventLoop: for await event in channel.events {
                if Task.isCancelled { break }
                switch event {
                case .opened: if encoding != .iosServeSimBinary, let c = session.applyExplicitInputConnected(true) { continuation.yield(.inputConnected(c)) }
                case let .decodedFrame(w, h, data):
                    sawHealthy = true; handleDeviceHubInbound(.rawFrame(width: w, height: h, data: data), session: session, environmentID: environmentID, deviceKey: deviceKey, streamState: streamState, continuation: continuation)
                case .binary(let data):
                    if let d = DeviceHubStreamCodec.decodeInboundBinary(data, platform: platform) { sawHealthy = true; handleDeviceHubInbound(d, session: session, environmentID: environmentID, deviceKey: deviceKey, streamState: streamState, continuation: continuation) }
                case .text(let text):
                    if let d = DeviceHubStreamCodec.decodeInboundText(text) {
                        if case .unauthorized = d { closedUnauthorized = true } else { sawHealthy = true }
                        handleDeviceHubInbound(d, session: session, environmentID: environmentID, deviceKey: deviceKey, streamState: streamState, continuation: continuation)
                        if closedUnauthorized { break eventLoop }
                    }
                case .closed(let code, _):
                    session.markClosed()
                    if code == 1008 || code == 4401 { closedUnauthorized = true; continuation.yield(.unauthorized); continuation.finish() }
                    break eventLoop
                }
            }

            streamState.clearOwnedSession(ifMatches: session.id)
            frames.livePreview.unregisterHubSession(environmentID: environmentID, deviceKey: deviceKey, sessionID: session.id)
            await session.close(reason: "hub_loop_ended")
            if Task.isCancelled || closedUnauthorized { return }
            if sawHealthy { retryAttempt = 0 }
            continuation.yield(.inputConnected(false))
            guard retryAttempt < 4 else { return }
            retryAttempt += 1; try? await Task.sleep(for: .milliseconds(min(8_000, 1_000 * (1 << (retryAttempt - 1)))))
        }
    }

    private func handleDeviceHubInbound(
        _ decoded: DeviceHubInboundEvent, session: DeviceHubActiveSession, environmentID: String, deviceKey: String,
        streamState: DeviceHubStreamStateBox, continuation: AsyncStream<DeviceStreamEvent>.Continuation
    ) {
        switch decoded {
        case .screenConfig(let cfg):
            frames.livePreview.recordDeviceOrientation(environmentID: environmentID, deviceKey: deviceKey, orientation: cfg.orientation)
            if let c = session.applyScreenConfig(cfg) { continuation.yield(.inputConnected(c)) }
        case .inputAdmitted: if let c = session.applyIosInputAdmitted() { continuation.yield(.inputConnected(c)) }
        case .inputConnected(let c): if let changed = session.applyExplicitInputConnected(c) { continuation.yield(.inputConnected(changed)) }
        case .privacyCurtain(let engaged): if let changed = session.applyPrivacyCurtain(engaged) { continuation.yield(.inputConnected(changed)) }
        case .status(let s): continuation.yield(.status(s))
        case let .rawFrame(w, h, data):
            let first = !session.hasLiveVideoFrames; session.markWsFramesActive()
            if first { continuation.yield(.status(.streaming)) }
            continuation.yield(.frame(DevicePreviewFrame(seq: streamState.nextSeq(), width: max(1, w), height: max(1, h), imageData: data)))
        case .unauthorized: continuation.yield(.unauthorized); continuation.finish()
        }
    }

    private func openDeviceHubSocket(environmentID: String, hostID: String, deviceID: String, platform: DevicePreviewPlatform, wsPath: String, accessMode: RustLiveViewAccessMode) async throws -> any DeviceHubSocketChannel {
        if let customOpener = frames.livePreview.deviceHubSocketOpener() { return try await customOpener(environmentID, wsPath) }
        #if canImport(GoatClientCore)
        guard bridge is UniFFINativeClientBridge, let machine = lock.withLock({ pairedMachines[environmentID] }) else {
            throw DevicePreviewError.transport("Device hub WebSocket requires an attached Pen transport.")
        }
        let phoneID = try LiveGoatCoreClientPairing.loadPhoneIdentity(for: machine, bridge: bridge, store: machineStore)
        let relays = LiveGoatCoreClientPairing.resolvedRelays(relays: machine.relays, direct: machine.direct, compiledRelays: bridge.compiledRelays())
        var config = defaultPenTransportConfig(); config.channel = identity.penChannel == .dev ? .dev : .release
        let transport = try PenTransportManager(config: config)
        let ffiMode: FfiLiveViewAccessMode = switch accessMode { case .off: .off; case .viewOnly: .viewOnly; case .control: .control }
        let session = try DeviceStreamSessionHandle(transport: transport, config: FfiDeviceStreamSessionConfig(environmentId: environmentID, deviceId: deviceID, hostId: hostID, platform: platform.rawValue, accessMode: ffiMode))
        let socketID = "device-hub-\(UUID().uuidString)"
        let channel = PenDeviceHubSocketChannel(transport: transport, session: session, socketID: socketID)
        let options = PenOpenOptions(
            socketId: socketID, generation: 1, nodeId: machine.nodeID, remoteNoisePubB64: machine.remoteNoisePubB64,
            localNoiseKeyB64: phoneID.noiseKeyB64, localSignKeyB64: "", relays: relays.relays, fallbackRelays: relays.fallbackRelays,
            direct: machine.direct, service: "goat2", wsPath: (try? session.wsPath()) ?? wsPath, timeoutMs: 5_000
        )
        do { try await channel.open(options: options) } catch { await channel.close(reason: "open_failed"); throw error }
        return channel
        #else
        throw DevicePreviewError.transport("Device hub WebSocket requires the GoatClientCore Pen runtime.")
        #endif
    }

    public func devicePreviewShutdown(environmentID: String?, deviceKey: String) async throws {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID); _ = try requireDeviceSocket(for: envID)
        guard let (hostID, deviceID) = Self.parseDeviceKey(deviceKey) else { throw DevicePreviewError.deviceNotFound(key: deviceKey) }
        try await sendDevicePost(environmentID: envID, path: "/api/device/shutdown", bodyText: LiveGoatCoreClientProjections.encodeJSON(["hostId": hostID, "deviceId": deviceID]), timeoutMs: 15_000)
    }

    private static let removeDevicePath = "/api/device/close"

    /// Only a computer that has the route answers a read of it with "wrong method". One without it answers 404.
    func devicePreviewCanRemove(environmentID: String?) async -> Bool {
        guard let envID = try? resolveLivePreviewTransportEnvironmentID(explicit: environmentID),
              let request = try? makePenHttpRequest(environmentID: envID, method: "GET", path: Self.removeDevicePath, timeoutMs: 10_000),
              let response = try? await bridge.penHttpRequest(request: request) else { return false }
        return response.status == 405
    }

    func devicePreviewRemove(environmentID: String?, threadID: String, deviceKey: String) async throws {
        let target = try resolveLivePreviewTarget(explicitEnvironmentID: environmentID, threadID: threadID)
        _ = try requireDeviceSocket(for: target.transportEnvironmentID)
        guard let (hostID, deviceID) = Self.parseDeviceKey(deviceKey) else { throw DevicePreviewError.deviceNotFound(key: deviceKey) }
        guard try await performDeviceHttpJSON(
            environmentID: target.transportEnvironmentID, method: "POST", path: Self.removeDevicePath,
            jsonBody: ["threadId": target.rawThreadID, "hostId": hostID, "deviceId": deviceID]
        ) != nil else { throw DevicePreviewError.unsupported }
    }

    public func devicePreviewRetryHost(environmentID: String?, hostID: String) async throws {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID); _ = try requireDeviceSocket(for: envID)
        guard (try await performDeviceHttpJSON(environmentID: envID, method: "POST", path: "/api/device/list", jsonBody: ["retryHostId": hostID])) != nil else {
            throw DevicePreviewError.transport(GoatL10n.sourceText("Device host retry is not available on this paired phone connection."))
        }
    }

    public func devicePreviewInspectTools(environmentID: String?) async throws {
        let envID = try resolveLivePreviewTransportEnvironmentID(explicit: environmentID); _ = try requireDeviceSocket(for: envID)
        guard (try await performDeviceHttpJSON(environmentID: envID, method: "POST", path: "/api/device/list", jsonBody: ["inspectOnly": true])) != nil else {
            throw DevicePreviewError.transport(GoatL10n.sourceText("Device tool inspection is not available on this paired phone connection."))
        }
    }

    // MARK: - Device HTTP & Parsing Helpers

    private func requireDeviceSocket(for environmentID: String) throws -> String {
        do { return try requireAttachedSocket(for: environmentID) } catch { throw DevicePreviewError.transport(GoatL10n.sourceText("Machine is not connected.")) }
    }

    private func sendDevicePost(environmentID: String, path: String, bodyText: String, timeoutMs: UInt64) async throws {
        let req = try makePenHttpRequest(environmentID: environmentID, method: "POST", path: path, headers: ["content-type": "application/json"], bodyText: bodyText, timeoutMs: timeoutMs)
        let resp = try await bridge.penHttpRequest(request: req)
        if resp.status == 401 || resp.status == 403 { throw DevicePreviewError.unauthorized }
        guard (200..<300).contains(resp.status) else { throw DevicePreviewError.transport(Self.extractHttpErrorMessage(Data(resp.body.utf8), status: resp.status)) }
    }

    private func fetchDeviceHubProxyFrame(environmentID: String, hostID: String, deviceID: String, platform: DevicePreviewPlatform, nextSeq: UInt64) async throws -> DevicePreviewFrame? {
        let path = DeviceHubProxyEndpoints.screenshotPath(platform: platform, deviceId: deviceID, hostId: hostID)
        guard let req = try? makePenHttpRequest(environmentID: environmentID, method: "GET", path: path, timeoutMs: UInt64(PhysicalIosDeviceEndpoints.screenshotTimeoutMs)),
              let resp = try? await bridge.penHttpFetchData(request: req, maxBytes: 10 * 1024 * 1024),
              resp.status != 404, resp.status != 405, resp.status != 501 else { return nil }
        return try Self.decodeImageHttpResponse(resp, nextSeq: nextSeq)
    }

    private func fetchPhysicalIosFrame(environmentID: String, deviceID: String, nextSeq: UInt64) async throws -> DevicePreviewFrame {
        let req = try makePenHttpRequest(environmentID: environmentID, method: "GET", path: "/api/device/physical-ios/\(PhysicalIosDeviceEndpoints.encodeURIComponent(deviceID))/screenshot", timeoutMs: UInt64(PhysicalIosDeviceEndpoints.screenshotTimeoutMs))
        return try Self.decodeImageHttpResponse(try await bridge.penHttpFetchData(request: req, maxBytes: 10 * 1024 * 1024), nextSeq: nextSeq)
    }

    private static func decodeImageHttpResponse(_ resp: PenHttpBinaryResponse, nextSeq: UInt64) throws -> DevicePreviewFrame {
        if resp.status == 401 || resp.status == 403 { throw DevicePreviewError.unauthorized }
        guard (200..<300).contains(resp.status), !resp.data.isEmpty else { throw DevicePreviewError.transport(extractHttpErrorMessage(resp.data, status: resp.status)) }
        let d = PhysicalIosDeviceEndpoints.imageDimensions(resp.data) ?? (width: 390, height: 844)
        return DevicePreviewFrame(seq: nextSeq, width: d.width, height: d.height, imageData: resp.data)
    }

    private func performDeviceHttpJSON(environmentID: String, method: String, path: String, jsonBody: [String: Any]? = nil) async throws -> [String: Any]? {
        let body = jsonBody.map { LiveGoatCoreClientProjections.encodeJSON($0) }
        let headers = body != nil ? ["content-type": "application/json", "accept": "application/json"] : ["accept": "application/json"]
        let req: PenHttpRequest, resp: PenHttpUploadResponse
        do { req = try makePenHttpRequest(environmentID: environmentID, method: method, path: path, headers: headers, bodyText: body, timeoutMs: 10_000) } catch { throw Self.mapDeviceError(error) }
        do { resp = try await bridge.penHttpRequest(request: req) } catch is CancellationError { throw CancellationError() } catch { throw Self.mapDeviceError(error) }
        if resp.status == 404 || resp.status == 405 || resp.status == 501 { return nil }
        if resp.status == 401 || resp.status == 403 { throw DevicePreviewError.unauthorized }
        guard (200..<300).contains(resp.status) else { throw DevicePreviewError.transport(Self.extractHttpErrorMessage(Data(resp.body.utf8), status: resp.status)) }
        return LiveGoatCoreClientProjections.parseJSONObject(resp.body) ?? [:]
    }

    static func encodePhoneRelayInput(_ command: DeviceInputCommand) -> [String: Any]? { DeviceHubStreamCodec.encodePhoneRelayInput(command) }

    static func parseDeviceKey(_ deviceKey: String) -> (hostID: String, deviceID: String)? {
        guard let data = deviceKey.data(using: .utf8), let pair = try? JSONDecoder().decode([String].self, from: data), pair.count == 2, !pair[1].isEmpty else { return nil }
        return (pair[0], pair[1])
    }

    static func parseDeviceServiceSnapshot(_ obj: [String: Any], requestedThreadID: String, rawThreadID: String) -> DeviceServiceSnapshot {
        let hosts: [DeviceHostRecord] = ((obj["hosts"] as? [[String: Any]]) ?? []).compactMap { h in
            guard let id = h["id"] as? String, !id.isEmpty else { return nil }
            let tools = (h["tools"] as? [String: Any]).map { t -> DeviceToolVersions in
                func one(_ r: Any?) -> DeviceToolVersion { let d = r as? [String: Any]; return DeviceToolVersion(requiredVersion: (d?["requiredVersion"] as? String) ?? "", installedVersions: (d?["installedVersions"] as? [String]) ?? [], runningVersion: d?["runningVersion"] as? String) }
                return DeviceToolVersions(hub: one(t["hub"]), agent: one(t["agent"]))
            }
            return DeviceHostRecord(id: id, label: ((h["label"] as? String).flatMap { $0.isEmpty ? nil : $0 }) ?? id, tools: tools, toolInspectionError: h["toolInspectionError"] as? String)
        }
        var statuses: [String: DeviceHostStatusRecord] = [:]
        for (k, v) in (obj["hostStatuses"] as? [String: Any]) ?? [:] {
            if let o = v as? [String: Any], let s = (o["status"] as? String).flatMap({ DeviceHostStatus(rawValue: $0.lowercased()) }) { statuses[k] = DeviceHostStatusRecord(status: s, detail: o["detail"] as? String) }
            else if let s = (v as? String).flatMap({ DeviceHostStatus(rawValue: $0.lowercased()) }) { statuses[k] = DeviceHostStatusRecord(status: s) }
        }
        let devices: [DeviceSummaryRecord] = ((obj["devices"] as? [[String: Any]]) ?? []).compactMap { d in
            guard let h = d["hostId"] as? String, let id = d["id"] as? String, !id.isEmpty, let p = (d["platform"] as? String).flatMap({ DevicePreviewPlatform(rawValue: $0.lowercased()) }) else { return nil }
            return DeviceSummaryRecord(hostId: h, id: id, platform: p, name: (d["name"] as? String) ?? "", version: (d["version"] as? String) ?? "", booted: (d["booted"] as? Bool) ?? false, physical: (d["physical"] as? Bool) ?? false)
        }
        let sessions: [DeviceSessionRecord] = ((obj["sessions"] as? [[String: Any]]) ?? []).compactMap { s in
            guard let t = s["threadId"] as? String, let h = s["hostId"] as? String, let d = s["deviceId"] as? String, let p = (s["platform"] as? String).flatMap({ DevicePreviewPlatform(rawValue: $0.lowercased()) }) else { return nil }
            return DeviceSessionRecord(threadId: (t == rawThreadID || t == requestedThreadID) ? requestedThreadID : t, hostId: h, deviceId: d, platform: p, openedAt: (s["openedAt"] as? String) ?? "")
        }
        return DeviceServiceSnapshot(hosts: hosts, hostStatuses: statuses, devices: devices, sessions: sessions, supportsHostRetry: true, supportsToolInspection: true)
    }

    private static func extractHttpErrorMessage(_ data: Data, status: Int) -> String {
        if let text = String(data: data, encoding: .utf8), let obj = LiveGoatCoreClientProjections.parseJSONObject(text) {
            if let e = (obj["error"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !e.isEmpty { return e }
            if let m = (obj["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !m.isEmpty { return m }
        }
        return GoatL10n.sourceText("Device request failed (HTTP \(status)).")
    }

    private static func mapDeviceError(_ error: any Error) -> DevicePreviewError {
        if let existing = error as? DevicePreviewError { return existing }
        let msg = error.localizedDescription, lower = error.englishDescription.lowercased()
        if lower.contains("unauthorized") || lower.contains("401") || lower.contains("403") { return .unauthorized }
        if lower.contains("local_ui_only") || lower.contains("local ui only") || lower.contains("not allowed over pen") { return .transport(GoatL10n.sourceText("Device streaming is not available on this paired phone connection.")) }
        return .transport(msg)
    }
}

private final class DeviceHubStreamStateBox: @unchecked Sendable {
    private let lock = NSLock()
    private var seq: UInt64 = 0, ownedSession: DeviceHubActiveSession?, hubProbePending = true, everOpenedHub = false, hasReceivedHttpFrame = false, emittedHttpFallbackInput = false

    func nextSeq() -> UInt64 { lock.withLock { seq &+= 1; return seq } }
    var isHubProbePending: Bool { lock.withLock { hubProbePending } }
    var hasOpenHubSession: Bool { lock.withLock { ownedSession?.isOpen == true } }
    var hasLiveVideoFrames: Bool { lock.withLock { ownedSession?.hasLiveVideoFrames == true } }
    func markHubProbeSettled() { lock.withLock { hubProbePending = false } }
    func setOwnedSession(_ session: DeviceHubActiveSession) { lock.withLock { everOpenedHub = true; ownedSession = session } }
    func markHttpFrameReceivedAndClaimFallbackInput() -> Bool { lock.withLock { hasReceivedHttpFrame = true; return claimFallbackInputLocked() } }
    func claimFallbackInputIfHttpReady() -> Bool { lock.withLock { claimFallbackInputLocked() } }
    func clearOwnedSession(ifMatches id: UUID) { lock.withLock { if ownedSession?.id == id { ownedSession = nil } } }
    func takeOwnedSession() -> DeviceHubActiveSession? { lock.withLock { defer { ownedSession = nil }; return ownedSession } }
    private func claimFallbackInputLocked() -> Bool { guard !emittedHttpFallbackInput, hasReceivedHttpFrame, !hubProbePending, !everOpenedHub, ownedSession == nil else { return false }; emittedHttpFallbackInput = true; return true }
}
