import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// A connected computer that can serve remote Pen HTTP voice transcription (`/api/voice/transcribe`).
public struct VoiceRemoteEnvironmentTarget: Sendable, Equatable, Identifiable {
    public let id: String
    public let label: String
    public let speechAvailable: Bool
    public init(id: String, label: String, speechAvailable: Bool) { self.id = id; self.label = label; self.speechAvailable = speechAvailable }
}

/// Capability seam for remote host voice transcription over Pen HTTP.
public protocol GoatCoreVoiceTranscribing: Sendable {
    func availableVoiceTranscriptionTargets() -> [VoiceRemoteEnvironmentTarget]
    func prewarmVoiceTranscription(environmentID: String) async
    func transcribeVoiceWAV(environmentID: String, wavData: Data, sampleRateHz: Int, durationMs: Double, locale: String) async throws -> String
}

/// Canonical WAV inspection and Rust-backed dictation wire codec (`LiveVoiceSessionHandle`).
public enum GoatVoiceTranscribeWire {
    public static let prewarmPath = "/api/voice/prewarm"
    public static let transcribePath = "/api/voice/transcribe"
    public static let canonicalSampleRateHz = 16_000
    public static let maxRawAudioBytes = 16 * 1024 * 1024
    public static let prewarmTimeoutMs: UInt64 = 10_000
    public static let transcribeTimeoutMs: UInt64 = 120_000

    private static let rustCodec = RustLiveVoiceSessionBridge(environmentID: "dictation")

    public static func estimateWavDurationMs(wavData: Data, fallbackSampleRateHz: Int = canonicalSampleRateHz) -> Double {
        let bytes = [UInt8](wavData)
        guard bytes.count >= 44,
              bytes[0] == 0x52, bytes[1] == 0x49, bytes[2] == 0x46, bytes[3] == 0x46,
              bytes[8] == 0x57, bytes[9] == 0x41, bytes[10] == 0x56, bytes[11] == 0x45 else {
            return max(100.0, (Double(max(0, bytes.count - 44)) / Double(max(1, fallbackSampleRateHz) * 2)) * 1_000.0)
        }
        func u32LE(_ o: Int) -> UInt32 {
            guard o + 3 < bytes.count else { return 0 }
            return UInt32(bytes[o]) | (UInt32(bytes[o + 1]) << 8) | (UInt32(bytes[o + 2]) << 16) | (UInt32(bytes[o + 3]) << 24)
        }
        let byteRate = u32LE(28)
        var offset = 12
        var dataSize: UInt32 = 0
        while offset + 8 <= bytes.count {
            let chunkID = String(bytes: bytes[offset..<(offset + 4)], encoding: .ascii)
            let chunkSize = u32LE(offset + 4)
            if chunkID == "data" { dataSize = chunkSize; break }
            let step = Int(chunkSize) + (chunkSize % 2 == 1 ? 1 : 0)
            if step <= 0 || offset + 8 + step > bytes.count { break }
            offset += 8 + step
        }
        let rate = byteRate > 0 ? Double(byteRate) : Double(max(1, fallbackSampleRateHz) * 2)
        let dataLen = dataSize > 0 ? Double(dataSize) : Double(max(0, bytes.count - 44))
        return max(100.0, (dataLen / rate) * 1_000.0)
    }

    public static func encodeTranscribeBody(wavData: Data, sampleRateHz: Int, durationMs: Double, locale: String) -> String {
        let trimmedLocale = locale.trimmingCharacters(in: .whitespacesAndNewlines)
        var payload: [String: Any] = [
            "audioBase64": wavData.base64EncodedString(),
            "mimeType": "audio/wav",
            "sampleRateHz": sampleRateHz > 0 ? sampleRateHz : canonicalSampleRateHz,
            "durationMs": durationMs.isFinite && durationMs > 0 ? durationMs : 100.0,
        ]
        if !trimmedLocale.isEmpty { payload["locale"] = String(trimmedLocale.prefix(64)) }
        #if canImport(GoatClientCore)
        if let env = try? rustCodec.buildVoiceHttpRequestJSON(command: ["kind": "voice_transcribe", "request": payload]),
           let req = env["request"] as? [String: Any],
           let bodyJSON = req["bodyJson"] as? String {
            return bodyJSON
        }
        #endif
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }

    public static func parseTranscribeResponse(body: String, status: Int) throws -> String {
        #if canImport(GoatClientCore)
        if (200..<300).contains(status),
           let env = try? rustCodec.parseVoiceHttpResponseJSON(kind: "voice_transcribe", statusCode: status, bodyJSON: body),
           let transcript = env["transcript"] as? [String: Any],
           let text = transcript["text"] as? String {
            return text.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        #endif
        let parsed = LiveGoatCoreClientProjections.parseJSONObject(body)
        guard (200..<300).contains(status) else {
            let detail = (parsed?["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            throw VoiceInputError.transcriptionFailed((detail?.isEmpty == false ? detail! : GoatL10n.sourceText("Voice transcription failed (\(status)).")))
        }
        guard let text = parsed?["text"] as? String else {
            throw VoiceInputError.transcriptionFailed("Voice transcription response did not include text.")
        }
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// `VoiceAudioTranscribing` adapter that sends recorded WAV audio over Pen HTTP `POST /api/voice/transcribe`.
public struct RemoteEnvironmentVoiceTranscriber: VoiceAudioTranscribing {
    public let environmentID: String
    public let location: VoiceTranscriptionLocation
    public let locale: String
    private let client: any GoatCoreVoiceTranscribing

    public init(environmentID: String, label: String, locale: String, client: any GoatCoreVoiceTranscribing) {
        self.environmentID = environmentID; self.location = .remote(label: label); self.locale = locale; self.client = client
    }

    public var preparesInBackground: Bool { true }

    public func prepare() async throws { await client.prewarmVoiceTranscription(environmentID: environmentID) }

    public func transcribe(audioURL: URL) async throws -> String {
        let data: Data
        do { data = try Data(contentsOf: audioURL) }
        catch { throw VoiceInputError.transcriptionFailed(GoatL10n.sourceText("Could not read the voice recording.")) }
        guard !data.isEmpty else { throw VoiceInputError.transcriptionFailed(GoatL10n.sourceText("Voice recording was empty.")) }
        guard data.count <= GoatVoiceTranscribeWire.maxRawAudioBytes else { throw VoiceInputError.transcriptionFailed(GoatL10n.sourceText("Voice recording exceeds the 16 MiB limit.")) }
        return try await client.transcribeVoiceWAV(
            environmentID: environmentID, wavData: data,
            sampleRateHz: GoatVoiceTranscribeWire.canonicalSampleRateHz,
            durationMs: GoatVoiceTranscribeWire.estimateWavDurationMs(wavData: data),
            locale: locale
        )
    }
}

// MARK: - LiveGoatCoreClient Voice Transcription

extension LiveGoatCoreClient: GoatCoreVoiceTranscribing {
    public func availableVoiceTranscriptionTargets() -> [VoiceRemoteEnvironmentTarget] {
        let snapshot: [(id: String, label: String, online: Bool)] = lock.withLock {
            machineOrder.compactMap { id in
                guard let record = pairedMachines[id], !revokedEnvIDs.contains(id) else { return nil }
                return (id, record.displayName, connectionStatusByEnv[id] == .online && socketIDByEnv[id] != nil)
            }
        }
        return snapshot.compactMap { entry in
            guard entry.online, frames.botSettings.snapshot(for: entry.id).canOperate(connected: true) else { return nil }
            return VoiceRemoteEnvironmentTarget(id: entry.id, label: entry.label, speechAvailable: frames.livePreview.hasCapability("speech", for: entry.id))
        }
    }

    public func prewarmVoiceTranscription(environmentID: String) async {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID),
              (try? requireAttachedSocket(for: envID)) != nil,
              let req = try? makePenHttpRequest(
                  environmentID: envID, method: "POST", path: GoatVoiceTranscribeWire.prewarmPath,
                  headers: ["Content-Type": "application/json", "Accept": "application/json"],
                  bodyText: "{}", timeoutMs: GoatVoiceTranscribeWire.prewarmTimeoutMs
              ) else { return }
        _ = try? await bridge.penHttpRequest(request: req)
    }

    public func transcribeVoiceWAV(environmentID: String, wavData: Data, sampleRateHz: Int, durationMs: Double, locale: String) async throws -> String {
        guard !wavData.isEmpty else { throw VoiceInputError.transcriptionFailed(GoatL10n.sourceText("Voice recording was empty.")) }
        guard wavData.count <= GoatVoiceTranscribeWire.maxRawAudioBytes else { throw VoiceInputError.transcriptionFailed(GoatL10n.sourceText("Voice recording exceeds the 16 MiB limit.")) }
        let envID: String
        do { envID = try resolveEnvironmentID(explicit: environmentID); _ = try requireAttachedSocket(for: envID) }
        catch { throw VoiceInputError.transcriptionFailed(GoatL10n.sourceText("Connect to the selected voice environment.")) }
        guard frames.botSettings.snapshot(for: envID).canOperate(connected: true) else {
            throw VoiceInputError.transcriptionFailed(GoatL10n.sourceText("This device does not have permission to transcribe voice on this computer."))
        }
        let bodyText = GoatVoiceTranscribeWire.encodeTranscribeBody(wavData: wavData, sampleRateHz: sampleRateHz, durationMs: durationMs, locale: locale)
        let req: PenHttpRequest
        do {
            req = try makePenHttpRequest(
                environmentID: envID, method: "POST", path: GoatVoiceTranscribeWire.transcribePath,
                headers: ["Content-Type": "application/json", "Accept": "application/json"],
                bodyText: bodyText, timeoutMs: GoatVoiceTranscribeWire.transcribeTimeoutMs
            )
        } catch { throw VoiceInputError.transcriptionFailed(GoatL10n.sourceText("Connect to the selected voice environment.")) }
        let response: PenHttpUploadResponse
        do { response = try await bridge.penHttpRequest(request: req) }
        catch is CancellationError { throw CancellationError() }
        catch { throw VoiceInputError.transcriptionFailed(GoatL10n.sourceText("Voice transcription lost its connection to the environment.")) }
        return try GoatVoiceTranscribeWire.parseTranscribeResponse(body: response.body, status: Int(response.status))
    }
}

// MARK: - Live Voice v2 + BYOK Pen HTTP & WebSocket Wiring

extension LiveGoatCoreClient: GoatCoreLiveVoiceProviding {
    private func requireLiveVoiceScopes(for envID: String, requireRead: Bool = false, requireSettingsWrite: Bool = false) throws {
        let botSnap = frames.botSettings.snapshot(for: envID)
        guard botSnap.canOperate(connected: true) else {
            throw LiveVoiceV2Error.permissionDenied(GoatL10n.sourceText("This device does not have permission to use Live Voice on this computer."))
        }
        if requireRead, let scopes = botSnap.scopes, !scopes.contains("orchestration:read") {
            throw LiveVoiceV2Error.permissionDenied("This device does not have orchestration:read permission for Live Voice v2.")
        }
        if requireSettingsWrite, !botSnap.canWriteSettings(connected: true) {
            throw LiveVoiceV2Error.permissionDenied(GoatL10n.sourceText("This device does not have settings:write permission to change Live Voice providers."))
        }
    }

    private func resolveAttachedLiveVoiceEnv(_ environmentID: String) throws -> String {
        do { let envID = try resolveEnvironmentID(explicit: environmentID); _ = try requireAttachedSocket(for: envID); return envID }
        catch { throw LiveVoiceV2Error.environmentOffline }
    }

    private func performLiveVoicePenHttp(
        environmentID: String, method: String, path: String,
        headers: [String: String] = ["Accept": "application/json"], bodyText: String? = nil,
        timeoutMs: UInt64 = LiveVoiceV2Wire.controlTimeoutMs,
        requireReadScope: Bool = false, requireSettingsWriteScope: Bool = false
    ) async throws -> PenHttpUploadResponse {
        let envID = try resolveAttachedLiveVoiceEnv(environmentID)
        try requireLiveVoiceScopes(for: envID, requireRead: requireReadScope, requireSettingsWrite: requireSettingsWriteScope)
        let req: PenHttpRequest
        do { req = try makePenHttpRequest(environmentID: envID, method: method, path: path, headers: headers, bodyText: bodyText, timeoutMs: timeoutMs) }
        catch { throw LiveVoiceV2Error.environmentOffline }
        do { return try await bridge.penHttpRequest(request: req) }
        catch is CancellationError { throw CancellationError() }
        catch let liveError as LiveVoiceV2Error { throw liveError }
        catch {
            let d = error.localizedDescription
            if d.localizedCaseInsensitiveContains("method must be") || d.localizedCaseInsensitiveContains("unsupported") || d.localizedCaseInsensitiveContains("not attached") {
                throw LiveVoiceV2Error.transportUnavailable(d)
            }
            throw LiveVoiceV2Error.environmentOffline
        }
    }

    public func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        let r = try await performLiveVoicePenHttp(environmentID: environmentID, method: "GET", path: LiveVoiceV2Wire.capabilitiesPath, timeoutMs: LiveVoiceV2Wire.capabilitiesTimeoutMs, requireReadScope: true)
        return try LiveVoiceV2Wire.decodeCapabilities(body: r.body, status: Int(r.status))
    }

    public func createLiveVoiceV2Session(environmentID: String, request: LiveVoiceV2StartRequest) async throws -> LiveVoiceV2Started {
        let r = try await performLiveVoicePenHttp(
            environmentID: environmentID, method: "POST", path: LiveVoiceV2Wire.sessionsPath,
            headers: ["Content-Type": "application/json", "Accept": "application/json"],
            bodyText: LiveVoiceV2Wire.encodeStartRequest(request), timeoutMs: LiveVoiceV2Wire.sessionStartTimeoutMs, requireReadScope: true
        )
        return try LiveVoiceV2Wire.decodeStarted(body: r.body, status: Int(r.status))
    }

    public func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel {
        guard LiveVoiceV2Wire.isValidSessionID(sessionID) else { throw LiveVoiceV2Error.invalidSessionID }
        let envID = try resolveAttachedLiveVoiceEnv(environmentID)
        try requireLiveVoiceScopes(for: envID, requireRead: true)
        #if canImport(GoatClientCore)
        guard let machine = lock.withLock({ pairedMachines[envID] }) else { throw LiveVoiceV2Error.environmentOffline }
        let phoneIdentity = try LiveGoatCoreClientPairing.loadPhoneIdentity(for: machine, bridge: bridge, store: machineStore)
        let resolvedRelays = LiveGoatCoreClientPairing.resolvedRelays(relays: machine.relays, direct: machine.direct, compiledRelays: bridge.compiledRelays())
        var config = defaultPenTransportConfig()
        config.channel = identity.penChannel == .dev ? .dev : .release
        let transport = try PenTransportManager(config: config)
        let socketID = "live-voice-v2-\(UUID().uuidString)"
        let channel = PenLiveVoiceSocketChannel(transport: transport, socketID: socketID)
        let options = PenOpenOptions(
            socketId: socketID, generation: 1, nodeId: machine.nodeID, remoteNoisePubB64: machine.remoteNoisePubB64,
            localNoiseKeyB64: phoneIdentity.noiseKeyB64, localSignKeyB64: "",
            relays: resolvedRelays.relays, fallbackRelays: resolvedRelays.fallbackRelays, direct: machine.direct,
            service: "goat2", wsPath: LiveVoiceV2Wire.wsPath(sessionID: sessionID), timeoutMs: LiveVoiceV2Wire.socketOpenTimeoutMs
        )
        do { try transport.openSocket(options: options, listener: channel); try await channel.waitUntilOpen() }
        catch { await channel.close(reason: "open_failed"); throw error }
        return channel
        #else
        throw LiveVoiceV2Error.transportUnavailable("Live Voice WebSocket transport requires the GoatClientCore Pen runtime.")
        #endif
    }

    public func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot {
        let r = try await performLiveVoicePenHttp(environmentID: environmentID, method: "GET", path: LiveVoiceV2Wire.v1CapabilitiesPath, timeoutMs: LiveVoiceV2Wire.capabilitiesTimeoutMs)
        return try LiveVoiceV2Wire.decodeV1Capabilities(body: r.body, status: Int(r.status))
    }

    public func bargeInLiveVoiceSession(environmentID: String, sessionID: String, request: LiveVoiceBargeInRequest) async throws -> LiveVoiceBargeInResponse {
        guard LiveVoiceV2Wire.isValidSessionID(sessionID) else { throw LiveVoiceV2Error.invalidSessionID }
        let r = try await performLiveVoicePenHttp(
            environmentID: environmentID, method: "POST", path: LiveVoiceV2Wire.v1BargeInPath(sessionID: sessionID),
            headers: ["Content-Type": "application/json", "Accept": "application/json"], bodyText: LiveVoiceV2Wire.encodeBargeInRequest(request)
        )
        return try LiveVoiceV2Wire.decodeBargeInResponse(body: r.body, status: Int(r.status))
    }

    public func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws {
        guard LiveVoiceV2Wire.isValidSessionID(sessionID) else { throw LiveVoiceV2Error.invalidSessionID }
        let r = try await performLiveVoicePenHttp(
            environmentID: environmentID, method: "POST", path: LiveVoiceV2Wire.v1StopPath(sessionID: sessionID),
            headers: ["Content-Type": "application/json", "Accept": "application/json"], bodyText: "{}"
        )
        guard (200..<300).contains(Int(r.status)) else {
            throw LiveVoiceV2Error.serverError(code: "http_\(r.status)", message: "Could not stop Live Voice session (\(r.status)).")
        }
    }

    public func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot {
        let r = try await performLiveVoicePenHttp(environmentID: environmentID, method: "GET", path: LiveVoiceV2Wire.providersPath, timeoutMs: LiveVoiceV2Wire.capabilitiesTimeoutMs)
        return try LiveVoiceV2Wire.decodeByokConfigSnapshot(body: r.body, status: Int(r.status))
    }

    public func saveLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider, apiKey: String) async throws -> LiveVoiceByokConfigSnapshot {
        let trimmed = apiKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw LiveVoiceV2Error.invalidPayload("API key cannot be empty.") }
        let r = try await performLiveVoicePenHttp(
            environmentID: environmentID, method: "PUT", path: LiveVoiceV2Wire.providerKeyPath(provider: provider),
            headers: ["Content-Type": "application/json", "Accept": "application/json"],
            bodyText: LiveVoiceV2Wire.encodeKeySetRequest(LiveVoiceKeySetRequest(apiKey: trimmed)), requireSettingsWriteScope: true
        )
        return try LiveVoiceV2Wire.decodeByokConfigSnapshot(body: r.body, status: Int(r.status))
    }

    public func removeLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider) async throws -> LiveVoiceByokConfigSnapshot {
        if bridge is UniFFINativeClientBridge {
            let envID = try resolveAttachedLiveVoiceEnv(environmentID)
            try requireLiveVoiceScopes(for: envID, requireSettingsWrite: true)
            throw LiveVoiceV2Error.transportUnavailable(GoatL10n.sourceText("Removing a stored BYOK key over Pen HTTP requires PenHttpMedia DELETE support; remove the key on the paired computer."))
        }
        let r = try await performLiveVoicePenHttp(environmentID: environmentID, method: "DELETE", path: LiveVoiceV2Wire.providerKeyPath(provider: provider), requireSettingsWriteScope: true)
        return try LiveVoiceV2Wire.decodeByokConfigSnapshot(body: r.body, status: Int(r.status))
    }

    public func updateLiveVoiceByokSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot {
        let r = try await performLiveVoicePenHttp(
            environmentID: environmentID, method: "PUT", path: LiveVoiceV2Wire.settingsPath,
            headers: ["Content-Type": "application/json", "Accept": "application/json"],
            bodyText: LiveVoiceV2Wire.encodeSettings(settings), requireSettingsWriteScope: true
        )
        return try LiveVoiceV2Wire.decodeByokConfigSnapshot(body: r.body, status: Int(r.status))
    }

    public func fetchLiveVoiceByokProviderVoices(environmentID: String, provider: LiveVoiceByokProvider) async throws -> [LiveVoiceVoiceOption] {
        let r = try await performLiveVoicePenHttp(environmentID: environmentID, method: "GET", path: LiveVoiceV2Wire.providerVoicesPath(provider: provider), timeoutMs: LiveVoiceV2Wire.capabilitiesTimeoutMs)
        return LiveVoiceV2Wire.decodeVoiceOptions(body: r.body, status: Int(r.status))
    }

    public func synthesizeLiveVoiceByokTts(environmentID: String, request: LiveVoiceTtsRequest) async throws -> Data {
        guard !request.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw LiveVoiceV2Error.invalidPayload("TTS text cannot be empty.") }
        let envID = try resolveAttachedLiveVoiceEnv(environmentID)
        try requireLiveVoiceScopes(for: envID)
        if bridge is UniFFINativeClientBridge {
            throw LiveVoiceV2Error.transportUnavailable("Pen HTTP binary POST audio synthesis requires PenHttpMedia POST-to-sink support; use on-device speech fallback.")
        }
        let penReq: PenHttpRequest
        do {
            penReq = try makePenHttpRequest(
                environmentID: envID, method: "POST", path: LiveVoiceV2Wire.ttsPath,
                headers: ["Content-Type": "application/json", "Accept": "audio/mpeg, audio/wav"],
                bodyText: LiveVoiceV2Wire.encodeTtsRequest(request), timeoutMs: LiveVoiceV2Wire.ttsTimeoutMs
            )
        } catch { throw LiveVoiceV2Error.environmentOffline }
        let binary: PenHttpBinaryResponse
        do { binary = try await bridge.penHttpFetchData(request: penReq, maxBytes: 8 * 1024 * 1024) }
        catch is CancellationError { throw CancellationError() }
        catch let liveError as LiveVoiceV2Error { throw liveError }
        catch {
            let d = error.localizedDescription
            if d.localizedCaseInsensitiveContains("method must be") || d.localizedCaseInsensitiveContains("unsupported") { throw LiveVoiceV2Error.transportUnavailable(d) }
            throw LiveVoiceV2Error.environmentOffline
        }
        guard (200..<300).contains(Int(binary.status)), !binary.data.isEmpty else {
            throw LiveVoiceV2Error.serverError(code: "http_\(binary.status)", message: "Could not synthesize BYOK speech (\(binary.status)).")
        }
        return binary.data
    }
}

// MARK: - CutoverGatedGoatCoreClient & DeferredLiveGoatCoreClient Forwarding

extension CutoverGatedGoatCoreClient: GoatCoreVoiceTranscribing, GoatCoreLiveVoiceProviding {
    private func liveVoice(_ op: String) async throws -> any GoatCoreLiveVoiceProviding {
        try await ensureCutoverAllowed(operation: op)
        guard let p = underlying as? any GoatCoreLiveVoiceProviding else { throw LiveVoiceV2Error.transportUnavailable(GoatL10n.sourceText("Live Voice client unavailable.")) }
        return p
    }
    public func availableVoiceTranscriptionTargets() -> [VoiceRemoteEnvironmentTarget] {
        guard cutoverGate.allowsClientStartupSync, let p = underlying as? any GoatCoreVoiceTranscribing else { return [] }
        return p.availableVoiceTranscriptionTargets()
    }
    public func prewarmVoiceTranscription(environmentID: String) async {
        guard (try? await ensureCutoverAllowed(operation: "prewarming voice transcription")) != nil,
              let p = underlying as? any GoatCoreVoiceTranscribing else { return }
        await p.prewarmVoiceTranscription(environmentID: environmentID)
    }
    public func transcribeVoiceWAV(environmentID: String, wavData: Data, sampleRateHz: Int, durationMs: Double, locale: String) async throws -> String {
        try await ensureCutoverAllowed(operation: "transcribing voice audio")
        guard let p = underlying as? any GoatCoreVoiceTranscribing else { throw VoiceInputError.transcriberUnavailable }
        return try await p.transcribeVoiceWAV(environmentID: environmentID, wavData: wavData, sampleRateHz: sampleRateHz, durationMs: durationMs, locale: locale)
    }
    public func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities { try await liveVoice("fetching Live Voice v2 capabilities").fetchLiveVoiceV2Capabilities(environmentID: environmentID) }
    public func createLiveVoiceV2Session(environmentID: String, request: LiveVoiceV2StartRequest) async throws -> LiveVoiceV2Started { try await liveVoice("starting Live Voice v2 session").createLiveVoiceV2Session(environmentID: environmentID, request: request) }
    public func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel { try await liveVoice("opening Live Voice v2 socket").openLiveVoiceV2Socket(environmentID: environmentID, sessionID: sessionID) }
    public func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot { try await liveVoice("fetching Live Voice capabilities").fetchLiveVoiceCapabilities(environmentID: environmentID) }
    public func bargeInLiveVoiceSession(environmentID: String, sessionID: String, request: LiveVoiceBargeInRequest) async throws -> LiveVoiceBargeInResponse { try await liveVoice("barge-in Live Voice session").bargeInLiveVoiceSession(environmentID: environmentID, sessionID: sessionID, request: request) }
    public func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws { try await liveVoice("stopping Live Voice session").stopLiveVoiceSession(environmentID: environmentID, sessionID: sessionID) }
    public func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot { try await liveVoice("fetching Live Voice providers").fetchLiveVoiceByokProviders(environmentID: environmentID) }
    public func saveLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider, apiKey: String) async throws -> LiveVoiceByokConfigSnapshot { try await liveVoice("saving Live Voice provider key").saveLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider, apiKey: apiKey) }
    public func removeLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider) async throws -> LiveVoiceByokConfigSnapshot { try await liveVoice("removing Live Voice provider key").removeLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider) }
    public func updateLiveVoiceByokSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot { try await liveVoice("updating Live Voice settings").updateLiveVoiceByokSettings(environmentID: environmentID, settings: settings) }
    public func fetchLiveVoiceByokProviderVoices(environmentID: String, provider: LiveVoiceByokProvider) async throws -> [LiveVoiceVoiceOption] { try await liveVoice("fetching Live Voice provider voices").fetchLiveVoiceByokProviderVoices(environmentID: environmentID, provider: provider) }
    public func synthesizeLiveVoiceByokTts(environmentID: String, request: LiveVoiceTtsRequest) async throws -> Data { try await liveVoice("synthesizing Live Voice TTS").synthesizeLiveVoiceByokTts(environmentID: environmentID, request: request) }
}

extension DeferredLiveGoatCoreClient: GoatCoreVoiceTranscribing, GoatCoreLiveVoiceProviding {
    private func liveVoice() throws -> any GoatCoreLiveVoiceProviding {
        guard let p = resolveForPenPairing() as? any GoatCoreLiveVoiceProviding else { throw LiveVoiceV2Error.transportUnavailable(GoatL10n.sourceText("Live Voice client unavailable.")) }
        return p
    }
    func availableVoiceTranscriptionTargets() -> [VoiceRemoteEnvironmentTarget] { (resolvedClientIfReady() as? any GoatCoreVoiceTranscribing)?.availableVoiceTranscriptionTargets() ?? [] }
    func prewarmVoiceTranscription(environmentID: String) async { await (resolvedClientIfReady() as? any GoatCoreVoiceTranscribing)?.prewarmVoiceTranscription(environmentID: environmentID) }
    func transcribeVoiceWAV(environmentID: String, wavData: Data, sampleRateHz: Int, durationMs: Double, locale: String) async throws -> String {
        guard let p = resolveForPenPairing() as? any GoatCoreVoiceTranscribing else { throw VoiceInputError.transcriberUnavailable }
        return try await p.transcribeVoiceWAV(environmentID: environmentID, wavData: wavData, sampleRateHz: sampleRateHz, durationMs: durationMs, locale: locale)
    }
    func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities { try await liveVoice().fetchLiveVoiceV2Capabilities(environmentID: environmentID) }
    func createLiveVoiceV2Session(environmentID: String, request: LiveVoiceV2StartRequest) async throws -> LiveVoiceV2Started { try await liveVoice().createLiveVoiceV2Session(environmentID: environmentID, request: request) }
    func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel { try await liveVoice().openLiveVoiceV2Socket(environmentID: environmentID, sessionID: sessionID) }
    func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot { try await liveVoice().fetchLiveVoiceCapabilities(environmentID: environmentID) }
    func bargeInLiveVoiceSession(environmentID: String, sessionID: String, request: LiveVoiceBargeInRequest) async throws -> LiveVoiceBargeInResponse { try await liveVoice().bargeInLiveVoiceSession(environmentID: environmentID, sessionID: sessionID, request: request) }
    func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws { try await liveVoice().stopLiveVoiceSession(environmentID: environmentID, sessionID: sessionID) }
    func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot { try await liveVoice().fetchLiveVoiceByokProviders(environmentID: environmentID) }
    func saveLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider, apiKey: String) async throws -> LiveVoiceByokConfigSnapshot { try await liveVoice().saveLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider, apiKey: apiKey) }
    func removeLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider) async throws -> LiveVoiceByokConfigSnapshot { try await liveVoice().removeLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider) }
    func updateLiveVoiceByokSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot { try await liveVoice().updateLiveVoiceByokSettings(environmentID: environmentID, settings: settings) }
    func fetchLiveVoiceByokProviderVoices(environmentID: String, provider: LiveVoiceByokProvider) async throws -> [LiveVoiceVoiceOption] { try await liveVoice().fetchLiveVoiceByokProviderVoices(environmentID: environmentID, provider: provider) }
    func synthesizeLiveVoiceByokTts(environmentID: String, request: LiveVoiceTtsRequest) async throws -> Data { try await liveVoice().synthesizeLiveVoiceByokTts(environmentID: environmentID, request: request) }
}
