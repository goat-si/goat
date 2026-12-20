import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// A connected computer that can serve remote Pen HTTP voice transcription (`/api/voice/transcribe`).
public struct VoiceRemoteEnvironmentTarget: Sendable, Equatable, Identifiable {
    public let id: String
    public let label: String
    public let speechAvailable: Bool

    public init(id: String, label: String, speechAvailable: Bool) {
        self.id = id
        self.label = label
        self.speechAvailable = speechAvailable
    }
}

/// Capability seam for remote host voice transcription over Pen HTTP
/// (`POST /api/voice/prewarm`, `POST /api/voice/transcribe`, `crates/goat2-host-ws/src/ws/phone_voice.rs`,
/// `apps/mobile/src/features/voice-input/mobileSpeechRequest.ts`).
public protocol GoatCoreVoiceTranscribing: Sendable {
    /// Non-blocking snapshot of currently connected computers (zero pre-cutover side effects).
    func availableVoiceTranscriptionTargets() -> [VoiceRemoteEnvironmentTarget]
    func prewarmVoiceTranscription(environmentID: String) async
    func transcribeVoiceWAV(
        environmentID: String,
        wavData: Data,
        sampleRateHz: Int,
        durationMs: Double,
        locale: String
    ) async throws -> String
}

/// Canonical WAV inspection and request encoding matching `phone_voice.rs:163-250` and
/// `mobileSpeechRequest.ts:56-220`.
public enum GoatVoiceTranscribeWire {
    public static let prewarmPath = "/api/voice/prewarm"
    public static let transcribePath = "/api/voice/transcribe"
    public static let canonicalSampleRateHz = 16_000
    /// Matches `VOICE_TRANSCRIBE_MAX_BODY_BYTES` / 16 MiB raw audio ceiling (`phone_voice.rs:199`).
    public static let maxRawAudioBytes = 16 * 1024 * 1024
    public static let prewarmTimeoutMs: UInt64 = 10_000
    public static let transcribeTimeoutMs: UInt64 = 120_000

    public static func estimateWavDurationMs(wavData: Data, fallbackSampleRateHz: Int = canonicalSampleRateHz) -> Double {
        let bytes = [UInt8](wavData)
        guard bytes.count >= 44,
              bytes[0] == 0x52, bytes[1] == 0x49, bytes[2] == 0x46, bytes[3] == 0x46, // "RIFF"
              bytes[8] == 0x57, bytes[9] == 0x41, bytes[10] == 0x56, bytes[11] == 0x45 // "WAVE"
        else {
            let bytesPerSecond = Double(max(1, fallbackSampleRateHz) * 2)
            return max(100.0, (Double(max(0, bytes.count - 44)) / bytesPerSecond) * 1_000.0)
        }
        func u32LE(_ offset: Int) -> UInt32 {
            guard offset + 3 < bytes.count else { return 0 }
            return UInt32(bytes[offset])
                | (UInt32(bytes[offset + 1]) << 8)
                | (UInt32(bytes[offset + 2]) << 16)
                | (UInt32(bytes[offset + 3]) << 24)
        }
        let byteRate = u32LE(28)
        var offset = 12
        var dataSize: UInt32 = 0
        while offset + 8 <= bytes.count {
            let chunkID = String(bytes: bytes[offset..<(offset + 4)], encoding: .ascii)
            let chunkSize = u32LE(offset + 4)
            if chunkID == "data" {
                dataSize = chunkSize
                break
            }
            let step = Int(chunkSize) + (chunkSize % 2 == 1 ? 1 : 0)
            if step <= 0 || offset + 8 + step > bytes.count { break }
            offset += 8 + step
        }
        let effectiveRate = byteRate > 0 ? Double(byteRate) : Double(max(1, fallbackSampleRateHz) * 2)
        let effectiveData = dataSize > 0 ? Double(dataSize) : Double(max(0, bytes.count - 44))
        return max(100.0, (effectiveData / effectiveRate) * 1_000.0)
    }

    public static func encodeTranscribeBody(
        wavData: Data,
        sampleRateHz: Int,
        durationMs: Double,
        locale: String
    ) -> String {
        let trimmedLocale = locale.trimmingCharacters(in: .whitespacesAndNewlines)
        var payload: [String: Any] = [
            "audioBase64": wavData.base64EncodedString(),
            "mimeType": "audio/wav",
            "sampleRateHz": sampleRateHz > 0 ? sampleRateHz : canonicalSampleRateHz,
            "durationMs": durationMs.isFinite && durationMs > 0 ? durationMs : 100.0,
        ]
        if !trimmedLocale.isEmpty {
            payload["locale"] = String(trimmedLocale.prefix(64))
        }
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }

    public static func parseTranscribeResponse(body: String, status: Int) throws -> String {
        let parsed = LiveGoatCoreClientProjections.parseJSONObject(body)
        guard (200..<300).contains(status) else {
            let detail = (parsed?["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let fallback = "Voice transcription failed (\(status))."
            throw VoiceInputError.transcriptionFailed((detail?.isEmpty == false ? detail! : fallback))
        }
        guard let text = parsed?["text"] as? String else {
            throw VoiceInputError.transcriptionFailed("Voice transcription response did not include text.")
        }
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// `VoiceAudioTranscribing` adapter that sends recorded WAV audio over Pen HTTP
/// `POST /api/voice/transcribe` to a connected computer (`P1-09`).
public struct RemoteEnvironmentVoiceTranscriber: VoiceAudioTranscribing {
    public let environmentID: String
    public let location: VoiceTranscriptionLocation
    public let locale: String
    private let client: any GoatCoreVoiceTranscribing

    public init(
        environmentID: String,
        label: String,
        locale: String,
        client: any GoatCoreVoiceTranscribing
    ) {
        self.environmentID = environmentID
        self.location = .remote(label: label)
        self.locale = locale
        self.client = client
    }

    public func prepare() async throws {
        await client.prewarmVoiceTranscription(environmentID: environmentID)
    }

    public func transcribe(audioURL: URL) async throws -> String {
        let data: Data
        do {
            data = try Data(contentsOf: audioURL)
        } catch {
            throw VoiceInputError.transcriptionFailed("Could not read the voice recording.")
        }
        guard !data.isEmpty else {
            throw VoiceInputError.transcriptionFailed("Voice recording was empty.")
        }
        guard data.count <= GoatVoiceTranscribeWire.maxRawAudioBytes else {
            throw VoiceInputError.transcriptionFailed("Voice recording exceeds the 16 MiB limit.")
        }
        let durationMs = GoatVoiceTranscribeWire.estimateWavDurationMs(wavData: data)
        return try await client.transcribeVoiceWAV(
            environmentID: environmentID,
            wavData: data,
            sampleRateHz: GoatVoiceTranscribeWire.canonicalSampleRateHz,
            durationMs: durationMs,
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
                let online = connectionStatusByEnv[id] == .online && socketIDByEnv[id] != nil
                return (id: id, label: record.displayName, online: online)
            }
        }
        return snapshot.compactMap { entry in
            guard entry.online else { return nil }
            let botSnap = frames.botSettings.snapshot(for: entry.id)
            guard botSnap.canOperate(connected: true) else { return nil }
            let hasSpeech = frames.livePreview.hasCapability("speech", for: entry.id)
            return VoiceRemoteEnvironmentTarget(
                id: entry.id,
                label: entry.label,
                speechAvailable: hasSpeech
            )
        }
    }

    public func prewarmVoiceTranscription(environmentID: String) async {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID),
              (try? requireAttachedSocket(for: envID)) != nil,
              let req = try? makePenHttpRequest(
                  environmentID: envID,
                  method: "POST",
                  path: GoatVoiceTranscribeWire.prewarmPath,
                  headers: ["Content-Type": "application/json", "Accept": "application/json"],
                  bodyText: "{}",
                  timeoutMs: GoatVoiceTranscribeWire.prewarmTimeoutMs
              ) else {
            return
        }
        _ = try? await bridge.penHttpRequest(request: req)
    }

    public func transcribeVoiceWAV(
        environmentID: String,
        wavData: Data,
        sampleRateHz: Int,
        durationMs: Double,
        locale: String
    ) async throws -> String {
        guard !wavData.isEmpty else {
            throw VoiceInputError.transcriptionFailed("Voice recording was empty.")
        }
        guard wavData.count <= GoatVoiceTranscribeWire.maxRawAudioBytes else {
            throw VoiceInputError.transcriptionFailed("Voice recording exceeds the 16 MiB limit.")
        }
        let envID: String
        do {
            envID = try resolveEnvironmentID(explicit: environmentID)
            _ = try requireAttachedSocket(for: envID)
        } catch {
            throw VoiceInputError.transcriptionFailed("Connect to the selected voice environment.")
        }
        let botSnap = frames.botSettings.snapshot(for: envID)
        guard botSnap.canOperate(connected: true) else {
            throw VoiceInputError.transcriptionFailed("This device does not have permission to transcribe voice on this computer.")
        }
        let bodyText = GoatVoiceTranscribeWire.encodeTranscribeBody(
            wavData: wavData,
            sampleRateHz: sampleRateHz,
            durationMs: durationMs,
            locale: locale
        )
        let req: PenHttpRequest
        do {
            req = try makePenHttpRequest(
                environmentID: envID,
                method: "POST",
                path: GoatVoiceTranscribeWire.transcribePath,
                headers: ["Content-Type": "application/json", "Accept": "application/json"],
                bodyText: bodyText,
                timeoutMs: GoatVoiceTranscribeWire.transcribeTimeoutMs
            )
        } catch {
            throw VoiceInputError.transcriptionFailed("Connect to the selected voice environment.")
        }
        let response: PenHttpUploadResponse
        do {
            response = try await bridge.penHttpRequest(request: req)
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            throw VoiceInputError.transcriptionFailed("Voice transcription lost its connection to the environment.")
        }
        return try GoatVoiceTranscribeWire.parseTranscribeResponse(body: response.body, status: Int(response.status))
    }
}

// MARK: - CutoverGatedGoatCoreClient & DeferredLiveGoatCoreClient Forwarding (Zero Pre-Cutover Side Effects)

extension CutoverGatedGoatCoreClient: GoatCoreVoiceTranscribing {
    public func availableVoiceTranscriptionTargets() -> [VoiceRemoteEnvironmentTarget] {
        guard cutoverGate.allowsClientStartupSync,
              let provider = underlying as? any GoatCoreVoiceTranscribing else {
            return []
        }
        return provider.availableVoiceTranscriptionTargets()
    }

    public func prewarmVoiceTranscription(environmentID: String) async {
        guard (try? await ensureCutoverAllowed(operation: "prewarming voice transcription")) != nil,
              let provider = underlying as? any GoatCoreVoiceTranscribing else {
            return
        }
        await provider.prewarmVoiceTranscription(environmentID: environmentID)
    }

    public func transcribeVoiceWAV(
        environmentID: String,
        wavData: Data,
        sampleRateHz: Int,
        durationMs: Double,
        locale: String
    ) async throws -> String {
        try await ensureCutoverAllowed(operation: "transcribing voice audio")
        guard let provider = underlying as? any GoatCoreVoiceTranscribing else {
            throw VoiceInputError.transcriberUnavailable
        }
        return try await provider.transcribeVoiceWAV(
            environmentID: environmentID,
            wavData: wavData,
            sampleRateHz: sampleRateHz,
            durationMs: durationMs,
            locale: locale
        )
    }
}

extension DeferredLiveGoatCoreClient: GoatCoreVoiceTranscribing {
    func availableVoiceTranscriptionTargets() -> [VoiceRemoteEnvironmentTarget] {
        // NEVER resolves bootstrap pre-cutover; reads only if live client is already initialized.
        guard let live = resolvedClientIfReady() as? any GoatCoreVoiceTranscribing else { return [] }
        return live.availableVoiceTranscriptionTargets()
    }

    func prewarmVoiceTranscription(environmentID: String) async {
        guard let live = resolvedClientIfReady() as? any GoatCoreVoiceTranscribing else { return }
        await live.prewarmVoiceTranscription(environmentID: environmentID)
    }

    func transcribeVoiceWAV(
        environmentID: String,
        wavData: Data,
        sampleRateHz: Int,
        durationMs: Double,
        locale: String
    ) async throws -> String {
        guard let live = resolveForPenPairing() as? any GoatCoreVoiceTranscribing else {
            throw VoiceInputError.transcriberUnavailable
        }
        return try await live.transcribeVoiceWAV(
            environmentID: environmentID,
            wavData: wavData,
            sampleRateHz: sampleRateHz,
            durationMs: durationMs,
            locale: locale
        )
    }
}

// MARK: - Live Voice v2 + BYOK Pen HTTP & WebSocket Wiring (`PAR-01` / `#6862`)

extension LiveGoatCoreClient: GoatCoreLiveVoiceProviding {
    private func requireLiveVoiceScopes(
        for envID: String,
        requireRead: Bool = false,
        requireSettingsWrite: Bool = false
    ) throws {
        let botSnap = frames.botSettings.snapshot(for: envID)
        guard botSnap.canOperate(connected: true) else {
            throw LiveVoiceV2Error.permissionDenied(
                "This device does not have permission to use Live Voice on this computer."
            )
        }
        if requireRead, let scopes = botSnap.scopes, !scopes.contains("orchestration:read") {
            throw LiveVoiceV2Error.permissionDenied(
                "This device does not have orchestration:read permission for Live Voice v2."
            )
        }
        if requireSettingsWrite, !botSnap.canWriteSettings(connected: true) {
            throw LiveVoiceV2Error.permissionDenied(
                "This device does not have settings:write permission to change Live Voice providers."
            )
        }
    }

    private func performLiveVoicePenHttp(
        environmentID: String,
        method: String,
        path: String,
        headers: [String: String] = ["Accept": "application/json"],
        bodyText: String? = nil,
        timeoutMs: UInt64 = LiveVoiceV2Wire.controlTimeoutMs,
        requireReadScope: Bool = false,
        requireSettingsWriteScope: Bool = false
    ) async throws -> PenHttpUploadResponse {
        let envID: String
        do {
            envID = try resolveEnvironmentID(explicit: environmentID)
            _ = try requireAttachedSocket(for: envID)
        } catch {
            throw LiveVoiceV2Error.environmentOffline
        }
        try requireLiveVoiceScopes(
            for: envID,
            requireRead: requireReadScope,
            requireSettingsWrite: requireSettingsWriteScope
        )
        let req: PenHttpRequest
        do {
            req = try makePenHttpRequest(
                environmentID: envID,
                method: method,
                path: path,
                headers: headers,
                bodyText: bodyText,
                timeoutMs: timeoutMs
            )
        } catch {
            throw LiveVoiceV2Error.environmentOffline
        }
        do {
            return try await bridge.penHttpRequest(request: req)
        } catch is CancellationError {
            throw CancellationError()
        } catch let liveError as LiveVoiceV2Error {
            throw liveError
        } catch {
            let detail = error.localizedDescription
            if detail.localizedCaseInsensitiveContains("method must be")
                || detail.localizedCaseInsensitiveContains("unsupported")
                || detail.localizedCaseInsensitiveContains("not attached") {
                throw LiveVoiceV2Error.transportUnavailable(detail)
            }
            throw LiveVoiceV2Error.environmentOffline
        }
    }

    public func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        let response = try await performLiveVoicePenHttp(
            environmentID: environmentID,
            method: "GET",
            path: LiveVoiceV2Wire.capabilitiesPath,
            timeoutMs: LiveVoiceV2Wire.capabilitiesTimeoutMs,
            requireReadScope: true
        )
        return try LiveVoiceV2Wire.decodeCapabilities(body: response.body, status: Int(response.status))
    }

    public func createLiveVoiceV2Session(
        environmentID: String,
        request: LiveVoiceV2StartRequest
    ) async throws -> LiveVoiceV2Started {
        let bodyText = LiveVoiceV2Wire.encodeStartRequest(request)
        let response = try await performLiveVoicePenHttp(
            environmentID: environmentID,
            method: "POST",
            path: LiveVoiceV2Wire.sessionsPath,
            headers: ["Content-Type": "application/json", "Accept": "application/json"],
            bodyText: bodyText,
            timeoutMs: LiveVoiceV2Wire.sessionStartTimeoutMs,
            requireReadScope: true
        )
        return try LiveVoiceV2Wire.decodeStarted(body: response.body, status: Int(response.status))
    }

    public func openLiveVoiceV2Socket(
        environmentID: String,
        sessionID: String
    ) async throws -> any LiveVoiceSocketChannel {
        guard LiveVoiceV2Wire.isValidSessionID(sessionID) else {
            throw LiveVoiceV2Error.invalidSessionID
        }
        let envID: String
        do {
            envID = try resolveEnvironmentID(explicit: environmentID)
            _ = try requireAttachedSocket(for: envID)
        } catch {
            throw LiveVoiceV2Error.environmentOffline
        }
        try requireLiveVoiceScopes(for: envID, requireRead: true)

        #if canImport(GoatClientCore)
        let machine = lock.withLock { pairedMachines[envID] }
        guard let machine else {
            throw LiveVoiceV2Error.environmentOffline
        }
        let phoneIdentity = try LiveGoatCoreClientPairing.loadPhoneIdentity(
            for: machine,
            bridge: bridge,
            store: machineStore
        )
        let resolvedRelays = LiveGoatCoreClientPairing.resolvedRelays(
            relays: machine.relays,
            direct: machine.direct,
            compiledRelays: bridge.compiledRelays()
        )
        var config = defaultPenTransportConfig()
        config.channel = identity.penChannel == .dev ? .dev : .release
        let transport = try PenTransportManager(config: config)
        let socketID = "live-voice-v2-\(UUID().uuidString)"
        let channel = PenLiveVoiceSocketChannel(transport: transport, socketID: socketID)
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
            wsPath: LiveVoiceV2Wire.wsPath(sessionID: sessionID),
            timeoutMs: LiveVoiceV2Wire.sessionStartTimeoutMs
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
        throw LiveVoiceV2Error.transportUnavailable(
            "Live Voice WebSocket transport requires the GoatClientCore Pen runtime."
        )
        #endif
    }

    public func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot {
        let response = try await performLiveVoicePenHttp(
            environmentID: environmentID,
            method: "GET",
            path: LiveVoiceV2Wire.v1CapabilitiesPath,
            timeoutMs: LiveVoiceV2Wire.capabilitiesTimeoutMs
        )
        return try LiveVoiceV2Wire.decodeV1Capabilities(body: response.body, status: Int(response.status))
    }

    public func bargeInLiveVoiceSession(
        environmentID: String,
        sessionID: String,
        request: LiveVoiceBargeInRequest
    ) async throws -> LiveVoiceBargeInResponse {
        guard LiveVoiceV2Wire.isValidSessionID(sessionID) else {
            throw LiveVoiceV2Error.invalidSessionID
        }
        let response = try await performLiveVoicePenHttp(
            environmentID: environmentID,
            method: "POST",
            path: LiveVoiceV2Wire.v1BargeInPath(sessionID: sessionID),
            headers: ["Content-Type": "application/json", "Accept": "application/json"],
            bodyText: LiveVoiceV2Wire.encodeBargeInRequest(request),
            timeoutMs: LiveVoiceV2Wire.controlTimeoutMs
        )
        return try LiveVoiceV2Wire.decodeBargeInResponse(body: response.body, status: Int(response.status))
    }

    public func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws {
        guard LiveVoiceV2Wire.isValidSessionID(sessionID) else {
            throw LiveVoiceV2Error.invalidSessionID
        }
        let response = try await performLiveVoicePenHttp(
            environmentID: environmentID,
            method: "POST",
            path: LiveVoiceV2Wire.v1StopPath(sessionID: sessionID),
            headers: ["Content-Type": "application/json", "Accept": "application/json"],
            bodyText: "{}",
            timeoutMs: LiveVoiceV2Wire.controlTimeoutMs
        )
        guard (200..<300).contains(Int(response.status)) else {
            throw LiveVoiceV2Error.serverError(
                code: "http_\(response.status)",
                message: "Could not stop Live Voice session (\(response.status))."
            )
        }
    }

    public func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot {
        let response = try await performLiveVoicePenHttp(
            environmentID: environmentID,
            method: "GET",
            path: LiveVoiceV2Wire.providersPath,
            timeoutMs: LiveVoiceV2Wire.capabilitiesTimeoutMs
        )
        return try LiveVoiceV2Wire.decodeByokConfigSnapshot(body: response.body, status: Int(response.status))
    }

    public func saveLiveVoiceByokProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider,
        apiKey: String
    ) async throws -> LiveVoiceByokConfigSnapshot {
        let trimmed = apiKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw LiveVoiceV2Error.invalidPayload("API key cannot be empty.")
        }
        // Pre-check settings:write & operate scopes before encoding/transmitting any secret.
        let requestBody = LiveVoiceV2Wire.encodeKeySetRequest(LiveVoiceKeySetRequest(apiKey: trimmed))
        let response = try await performLiveVoicePenHttp(
            environmentID: environmentID,
            method: "PUT",
            path: LiveVoiceV2Wire.providerKeyPath(provider: provider),
            headers: ["Content-Type": "application/json", "Accept": "application/json"],
            bodyText: requestBody,
            timeoutMs: LiveVoiceV2Wire.controlTimeoutMs,
            requireSettingsWriteScope: true
        )
        return try LiveVoiceV2Wire.decodeByokConfigSnapshot(body: response.body, status: Int(response.status))
    }

    public func removeLiveVoiceByokProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> LiveVoiceByokConfigSnapshot {
        // Fail closed on UniFFINativeClientBridge while PenHttpMedia HttpPool::upload_with_progress
        // only permits POST/PUT/PATCH (`http_tunnel.rs:387`).
        if bridge is UniFFINativeClientBridge {
            let envID: String
            do {
                envID = try resolveEnvironmentID(explicit: environmentID)
                _ = try requireAttachedSocket(for: envID)
            } catch {
                throw LiveVoiceV2Error.environmentOffline
            }
            try requireLiveVoiceScopes(for: envID, requireSettingsWrite: true)
            throw LiveVoiceV2Error.transportUnavailable(
                "Removing a stored BYOK key over Pen HTTP requires PenHttpMedia DELETE support; remove the key on the paired computer."
            )
        }
        let response = try await performLiveVoicePenHttp(
            environmentID: environmentID,
            method: "DELETE",
            path: LiveVoiceV2Wire.providerKeyPath(provider: provider),
            headers: ["Accept": "application/json"],
            bodyText: nil,
            timeoutMs: LiveVoiceV2Wire.controlTimeoutMs,
            requireSettingsWriteScope: true
        )
        return try LiveVoiceV2Wire.decodeByokConfigSnapshot(body: response.body, status: Int(response.status))
    }

    public func updateLiveVoiceByokSettings(
        environmentID: String,
        settings: LiveVoiceSettings
    ) async throws -> LiveVoiceByokConfigSnapshot {
        let response = try await performLiveVoicePenHttp(
            environmentID: environmentID,
            method: "PUT",
            path: LiveVoiceV2Wire.settingsPath,
            headers: ["Content-Type": "application/json", "Accept": "application/json"],
            bodyText: LiveVoiceV2Wire.encodeSettings(settings),
            timeoutMs: LiveVoiceV2Wire.controlTimeoutMs,
            requireSettingsWriteScope: true
        )
        return try LiveVoiceV2Wire.decodeByokConfigSnapshot(body: response.body, status: Int(response.status))
    }

    public func fetchLiveVoiceByokProviderVoices(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> [LiveVoiceVoiceOption] {
        let response = try await performLiveVoicePenHttp(
            environmentID: environmentID,
            method: "GET",
            path: LiveVoiceV2Wire.providerVoicesPath(provider: provider),
            timeoutMs: LiveVoiceV2Wire.capabilitiesTimeoutMs
        )
        return LiveVoiceV2Wire.decodeVoiceOptions(body: response.body, status: Int(response.status))
    }

    public func synthesizeLiveVoiceByokTts(
        environmentID: String,
        request: LiveVoiceTtsRequest
    ) async throws -> Data {
        let trimmed = request.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw LiveVoiceV2Error.invalidPayload("TTS text cannot be empty.")
        }
        let envID: String
        do {
            envID = try resolveEnvironmentID(explicit: environmentID)
            _ = try requireAttachedSocket(for: envID)
        } catch {
            throw LiveVoiceV2Error.environmentOffline
        }
        try requireLiveVoiceScopes(for: envID)

        // Fail closed on UniFFINativeClientBridge while PenHttpMedia::fetch_to_sink only permits
        // GET/HEAD (`http_tunnel.rs:319`) and upload_with_progress returns UTF-8-lossy text (`:484`),
        // allowing callers to fall back cleanly to on-device speech synthesis instead of corrupted audio.
        if bridge is UniFFINativeClientBridge {
            throw LiveVoiceV2Error.transportUnavailable(
                "Pen HTTP binary POST audio synthesis requires PenHttpMedia POST-to-sink support; use on-device speech fallback."
            )
        }
        let penReq: PenHttpRequest
        do {
            penReq = try makePenHttpRequest(
                environmentID: envID,
                method: "POST",
                path: LiveVoiceV2Wire.ttsPath,
                headers: ["Content-Type": "application/json", "Accept": "audio/mpeg, audio/wav"],
                bodyText: LiveVoiceV2Wire.encodeTtsRequest(request),
                timeoutMs: LiveVoiceV2Wire.ttsTimeoutMs
            )
        } catch {
            throw LiveVoiceV2Error.environmentOffline
        }
        let binary: PenHttpBinaryResponse
        do {
            binary = try await bridge.penHttpFetchData(request: penReq, maxBytes: 8 * 1024 * 1024)
        } catch is CancellationError {
            throw CancellationError()
        } catch let liveError as LiveVoiceV2Error {
            throw liveError
        } catch {
            let detail = error.localizedDescription
            if detail.localizedCaseInsensitiveContains("method must be")
                || detail.localizedCaseInsensitiveContains("unsupported") {
                throw LiveVoiceV2Error.transportUnavailable(detail)
            }
            throw LiveVoiceV2Error.environmentOffline
        }
        guard (200..<300).contains(Int(binary.status)), !binary.data.isEmpty else {
            throw LiveVoiceV2Error.serverError(
                code: "http_\(binary.status)",
                message: "Could not synthesize BYOK speech (\(binary.status))."
            )
        }
        return binary.data
    }
}

extension CutoverGatedGoatCoreClient: GoatCoreLiveVoiceProviding {
    private func requireLiveVoiceProvider(operation: String) async throws -> any GoatCoreLiveVoiceProviding {
        try await ensureCutoverAllowed(operation: operation)
        guard let provider = underlying as? any GoatCoreLiveVoiceProviding else {
            throw LiveVoiceV2Error.transportUnavailable("Live Voice client unavailable.")
        }
        return provider
    }

    public func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        try await requireLiveVoiceProvider(operation: "fetching Live Voice v2 capabilities")
            .fetchLiveVoiceV2Capabilities(environmentID: environmentID)
    }

    public func createLiveVoiceV2Session(
        environmentID: String,
        request: LiveVoiceV2StartRequest
    ) async throws -> LiveVoiceV2Started {
        try await requireLiveVoiceProvider(operation: "starting Live Voice v2 session")
            .createLiveVoiceV2Session(environmentID: environmentID, request: request)
    }

    public func openLiveVoiceV2Socket(
        environmentID: String,
        sessionID: String
    ) async throws -> any LiveVoiceSocketChannel {
        try await requireLiveVoiceProvider(operation: "opening Live Voice v2 socket")
            .openLiveVoiceV2Socket(environmentID: environmentID, sessionID: sessionID)
    }

    public func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot {
        try await requireLiveVoiceProvider(operation: "fetching Live Voice capabilities")
            .fetchLiveVoiceCapabilities(environmentID: environmentID)
    }

    public func bargeInLiveVoiceSession(
        environmentID: String,
        sessionID: String,
        request: LiveVoiceBargeInRequest
    ) async throws -> LiveVoiceBargeInResponse {
        try await requireLiveVoiceProvider(operation: "barge-in Live Voice session")
            .bargeInLiveVoiceSession(environmentID: environmentID, sessionID: sessionID, request: request)
    }

    public func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws {
        try await requireLiveVoiceProvider(operation: "stopping Live Voice session")
            .stopLiveVoiceSession(environmentID: environmentID, sessionID: sessionID)
    }

    public func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot {
        try await requireLiveVoiceProvider(operation: "fetching Live Voice providers")
            .fetchLiveVoiceByokProviders(environmentID: environmentID)
    }

    public func saveLiveVoiceByokProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider,
        apiKey: String
    ) async throws -> LiveVoiceByokConfigSnapshot {
        try await requireLiveVoiceProvider(operation: "saving Live Voice provider key")
            .saveLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider, apiKey: apiKey)
    }

    public func removeLiveVoiceByokProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> LiveVoiceByokConfigSnapshot {
        try await requireLiveVoiceProvider(operation: "removing Live Voice provider key")
            .removeLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider)
    }

    public func updateLiveVoiceByokSettings(
        environmentID: String,
        settings: LiveVoiceSettings
    ) async throws -> LiveVoiceByokConfigSnapshot {
        try await requireLiveVoiceProvider(operation: "updating Live Voice settings")
            .updateLiveVoiceByokSettings(environmentID: environmentID, settings: settings)
    }

    public func fetchLiveVoiceByokProviderVoices(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> [LiveVoiceVoiceOption] {
        try await requireLiveVoiceProvider(operation: "fetching Live Voice provider voices")
            .fetchLiveVoiceByokProviderVoices(environmentID: environmentID, provider: provider)
    }

    public func synthesizeLiveVoiceByokTts(
        environmentID: String,
        request: LiveVoiceTtsRequest
    ) async throws -> Data {
        try await requireLiveVoiceProvider(operation: "synthesizing Live Voice TTS")
            .synthesizeLiveVoiceByokTts(environmentID: environmentID, request: request)
    }
}

extension DeferredLiveGoatCoreClient: GoatCoreLiveVoiceProviding {
    private func requireResolvedLiveVoice() throws -> any GoatCoreLiveVoiceProviding {
        guard let live = resolveForPenPairing() as? any GoatCoreLiveVoiceProviding else {
            throw LiveVoiceV2Error.transportUnavailable("Live Voice client unavailable.")
        }
        return live
    }

    func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        try await requireResolvedLiveVoice().fetchLiveVoiceV2Capabilities(environmentID: environmentID)
    }

    func createLiveVoiceV2Session(
        environmentID: String,
        request: LiveVoiceV2StartRequest
    ) async throws -> LiveVoiceV2Started {
        try await requireResolvedLiveVoice().createLiveVoiceV2Session(environmentID: environmentID, request: request)
    }

    func openLiveVoiceV2Socket(
        environmentID: String,
        sessionID: String
    ) async throws -> any LiveVoiceSocketChannel {
        try await requireResolvedLiveVoice().openLiveVoiceV2Socket(environmentID: environmentID, sessionID: sessionID)
    }

    func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot {
        try await requireResolvedLiveVoice().fetchLiveVoiceCapabilities(environmentID: environmentID)
    }

    func bargeInLiveVoiceSession(
        environmentID: String,
        sessionID: String,
        request: LiveVoiceBargeInRequest
    ) async throws -> LiveVoiceBargeInResponse {
        try await requireResolvedLiveVoice().bargeInLiveVoiceSession(
            environmentID: environmentID,
            sessionID: sessionID,
            request: request
        )
    }

    func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws {
        try await requireResolvedLiveVoice().stopLiveVoiceSession(environmentID: environmentID, sessionID: sessionID)
    }

    func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot {
        try await requireResolvedLiveVoice().fetchLiveVoiceByokProviders(environmentID: environmentID)
    }

    func saveLiveVoiceByokProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider,
        apiKey: String
    ) async throws -> LiveVoiceByokConfigSnapshot {
        try await requireResolvedLiveVoice().saveLiveVoiceByokProviderKey(
            environmentID: environmentID,
            provider: provider,
            apiKey: apiKey
        )
    }

    func removeLiveVoiceByokProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> LiveVoiceByokConfigSnapshot {
        try await requireResolvedLiveVoice().removeLiveVoiceByokProviderKey(
            environmentID: environmentID,
            provider: provider
        )
    }

    func updateLiveVoiceByokSettings(
        environmentID: String,
        settings: LiveVoiceSettings
    ) async throws -> LiveVoiceByokConfigSnapshot {
        try await requireResolvedLiveVoice().updateLiveVoiceByokSettings(
            environmentID: environmentID,
            settings: settings
        )
    }

    func fetchLiveVoiceByokProviderVoices(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> [LiveVoiceVoiceOption] {
        try await requireResolvedLiveVoice().fetchLiveVoiceByokProviderVoices(
            environmentID: environmentID,
            provider: provider
        )
    }

    func synthesizeLiveVoiceByokTts(
        environmentID: String,
        request: LiveVoiceTtsRequest
    ) async throws -> Data {
        try await requireResolvedLiveVoice().synthesizeLiveVoiceByokTts(
            environmentID: environmentID,
            request: request
        )
    }
}
