import Foundation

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
