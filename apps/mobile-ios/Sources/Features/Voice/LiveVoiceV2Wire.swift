import Foundation

/// Canonical wire paths, strict bounds, and bounded JSON codecs for Live Voice v2,
/// Live Voice v1 barge-in/stop, and BYOK provider management (`#6862`).
///
/// Mirrors `crates/goat2-contracts/src/live_voice_v2.rs`,
/// `crates/goat2-contracts/src/realtime_voice.rs`,
/// `crates/goat2-host-ws/src/ws/phone_live_voice.rs`,
/// `apps/mobile/src/features/voice-input/liveV2.ts`, and
/// `apps/mobile/src/connection/liveVoiceByokApi.ts`.
public enum LiveVoiceV2Wire {
    // MARK: - Host Paths
    public static let capabilitiesPath = "/api/speech/live/v2/capabilities"
    public static let sessionsPath = "/api/speech/live/v2/sessions"
    public static let v1CapabilitiesPath = "/api/speech/live/capabilities"
    public static let v1SessionsPath = "/api/speech/live/sessions"
    public static let providersPath = "/api/speech/live/providers"
    public static let settingsPath = "/api/speech/live/settings"
    public static let ttsPath = "/api/speech/live/tts"

    // MARK: - Bounds
    public static let maxClientFrameBytes = 32 * 1024
    public static let maxServerFrameBytes = 256 * 1024
    public static let maxIdScalars = 256
    public static let maxTextScalars = 8_192
    public static let maxSdpScalars = 65_536
    public static let maxCards = 64
    public static let maxSafeWireInteger: UInt64 = 9_007_199_254_740_991

    public static let capabilitiesTimeoutMs: UInt64 = 10_000
    public static let sessionStartTimeoutMs: UInt64 = 15_000
    public static let controlTimeoutMs: UInt64 = 15_000
    public static let ttsTimeoutMs: UInt64 = 25_000

    public static func wsPath(sessionID: String) -> String {
        "/ws/speech/live/v2/\(sessionID)"
    }

    public static func v1BargeInPath(sessionID: String) -> String {
        "/api/speech/live/sessions/\(sessionID)/barge-in"
    }

    public static func v1StopPath(sessionID: String) -> String {
        "/api/speech/live/sessions/\(sessionID)/stop"
    }

    public static func providerKeyPath(provider: LiveVoiceByokProvider) -> String {
        "/api/speech/live/providers/\(provider.rawValue)/key"
    }

    public static func providerVoicesPath(provider: LiveVoiceByokProvider) -> String {
        "/api/speech/live/providers/\(provider.rawValue)/voices"
    }

    /// Strict session/socket ID alphabet matching `SOCKET_ID = /^[a-zA-Z0-9_.-]{1,128}$/`
    /// rejecting `.` and `..` to prevent path traversal.
    public static func isValidSessionID(_ value: String) -> Bool {
        guard !value.isEmpty, value.count <= 128, value != ".", value != ".." else {
            return false
        }
        return value.unicodeScalars.allSatisfy { scalar in
            (scalar >= "a" && scalar <= "z")
                || (scalar >= "A" && scalar <= "Z")
                || (scalar >= "0" && scalar <= "9")
                || scalar == "_" || scalar == "." || scalar == "-"
        }
    }

    /// Validates a voice identifier matching `byok_http.rs` `is_safe_voice`.
    public static func isSafeVoiceIdentifier(_ value: String) -> Bool {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 128 else { return false }
        return trimmed.unicodeScalars.allSatisfy { scalar in
            (scalar >= "a" && scalar <= "z")
                || (scalar >= "A" && scalar <= "Z")
                || (scalar >= "0" && scalar <= "9")
                || scalar == "-" || scalar == "_" || scalar == "."
        }
    }

    /// Validates a model identifier matching `byok_http.rs` `normalize_live_voice_settings`.
    public static func isSafeModelIdentifier(_ value: String) -> Bool {
        isSafeVoiceIdentifier(value)
    }

    // MARK: - Encoders

    public static func encodeStartRequest(_ request: LiveVoiceV2StartRequest) -> String {
        var payload: [String: Any] = [
            "targetRef": request.targetRef,
            "media": request.media.toWireDictionary(),
        ]
        if let model = request.model?.trimmingCharacters(in: .whitespacesAndNewlines), !model.isEmpty {
            payload["model"] = model
        }
        if let voice = request.voice?.trimmingCharacters(in: .whitespacesAndNewlines), !voice.isEmpty {
            payload["voice"] = voice
        }
        if let locale = request.locale?.trimmingCharacters(in: .whitespacesAndNewlines), !locale.isEmpty {
            payload["locale"] = locale
        }
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }

    public static func encodeClientControl(
        binding: LiveVoiceV2Binding,
        control: LiveVoiceV2ClientControl,
        clientEventID: String
    ) -> String {
        let payload: [String: Any] = [
            "sessionId": binding.sessionID,
            "epoch": binding.epoch,
            "scopeRevision": Int(binding.scopeRevision),
            "clientEventId": clientEventID,
            "kind": control.wireKind,
            "args": control.wireArgs,
        ]
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }

    public static func encodeBargeInRequest(_ request: LiveVoiceBargeInRequest) -> String {
        var payload: [String: Any] = [:]
        if let expectedTurnID = request.expectedTurnID, expectedTurnID <= maxSafeWireInteger {
            payload["expectedTurnId"] = expectedTurnID
        }
        if let reason = request.reason?.trimmingCharacters(in: .whitespacesAndNewlines), !reason.isEmpty {
            payload["reason"] = String(reason.prefix(128))
        }
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }

    public static func encodeKeySetRequest(_ request: LiveVoiceKeySetRequest) -> String {
        LiveGoatCoreClientProjections.encodeJSON(["apiKey": request.apiKey])
    }

    public static func encodeSettings(_ settings: LiveVoiceSettings) -> String {
        let payload: [String: Any] = [
            "hearingProvider": settings.hearingProvider.rawValue,
            "speakingProvider": settings.speakingProvider.rawValue,
            "voices": settings.voices,
            "models": settings.models,
        ]
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }

    public static func encodeTtsRequest(_ request: LiveVoiceTtsRequest) -> String {
        var payload: [String: Any] = ["text": request.text]
        if let provider = request.provider {
            payload["provider"] = provider.rawValue
        }
        if let voice = request.voice?.trimmingCharacters(in: .whitespacesAndNewlines), !voice.isEmpty {
            payload["voice"] = voice
        }
        if let model = request.model?.trimmingCharacters(in: .whitespacesAndNewlines), !model.isEmpty {
            payload["model"] = model
        }
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }

    // MARK: - HTTP Decoders

    public static func decodeCapabilities(body: String, status: Int) throws -> LiveVoiceV2Capabilities {
        try checkHttpStatus(body: body, status: status, fallback: "Failed to load Live Voice v2 capabilities (\(status)).")
        guard body.utf8.count <= maxServerFrameBytes,
              let root = LiveGoatCoreClientProjections.parseJSONObject(body),
              let features = parseFeatures(root),
              let rawTransports = root["transports"] as? [String],
              rawTransports.count <= 8,
              let rawProviders = root["providers"] as? [String],
              rawProviders.count <= 8
        else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice v2 capabilities response.")
        }

        let transports = rawTransports.compactMap(LiveVoiceV2Transport.init(rawValue:))
        guard transports.count == rawTransports.count else {
            throw LiveVoiceV2Error.invalidPayload("Unsupported transport in Live Voice v2 capabilities.")
        }
        let providers = rawProviders.compactMap(LiveVoiceV2Provider.init(rawValue:))
        guard providers.count == rawProviders.count else {
            throw LiveVoiceV2Error.invalidPayload("Unsupported provider in Live Voice v2 capabilities.")
        }

        var unavailableReason: LiveVoiceV2Code?
        if let rawReason = root["unavailableReason"] {
            if !(rawReason is NSNull) {
                guard let str = rawReason as? String, let parsed = LiveVoiceV2Code(rawValue: str) else {
                    throw LiveVoiceV2Error.invalidPayload("Invalid unavailableReason in Live Voice v2 capabilities.")
                }
                unavailableReason = parsed
            }
        }

        return LiveVoiceV2Capabilities(
            features: features,
            transports: transports,
            providers: providers,
            unavailableReason: unavailableReason
        )
    }

    public static func decodeStarted(body: String, status: Int) throws -> LiveVoiceV2Started {
        try checkHttpStatus(body: body, status: status, fallback: "Could not start Live Voice v2 session (\(status)).")
        guard body.utf8.count <= maxServerFrameBytes,
              let root = LiveGoatCoreClientProjections.parseJSONObject(body),
              let sessionID = root["sessionId"] as? String,
              isValidSessionID(sessionID),
              let epoch = validID(root["epoch"]),
              let scopeRevision = parseUInt32(root["scopeRevision"]),
              let featuresDict = root["acceptedFeatures"] as? [String: Any],
              let acceptedFeatures = parseFeatures(featuresDict),
              let mediaDict = root["media"] as? [String: Any],
              let media = parseMedia(mediaDict),
              let expiresAt = parseSafeUInt64(root["expiresAt"]),
              expiresAt > 0
        else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice v2 session start payload.")
        }

        return LiveVoiceV2Started(
            sessionID: sessionID,
            epoch: epoch,
            scopeRevision: scopeRevision,
            acceptedFeatures: acceptedFeatures,
            media: media,
            expiresAt: expiresAt
        )
    }

    public static func decodeV1Capabilities(body: String, status: Int) throws -> LiveVoiceCapabilitiesSnapshot {
        try checkHttpStatus(body: body, status: status, fallback: "Failed to load Live Voice capabilities (\(status)).")
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(body),
              let oauthAllowed = root["consumerOauthProxyingAllowed"] as? Bool
        else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice capabilities response.")
        }
        guard oauthAllowed == false else {
            throw LiveVoiceV2Error.unsafeAuthPolicy
        }
        let modes = (root["modes"] as? [String] ?? []).compactMap(LiveVoiceMode.init(rawValue:))
        let rawTransports = root["transports"] as? [[String: Any]] ?? []
        let transports: [LiveVoiceTransportCapability] = rawTransports.compactMap { item in
            guard let kindStr = item["transport"] as? String,
                  let kind = LiveVoiceTransportKind(rawValue: kindStr),
                  let available = item["available"] as? Bool,
                  let policyStr = item["authPolicy"] as? String,
                  let policy = LiveVoiceAuthPolicy(rawValue: policyStr)
            else {
                return nil
            }
            let byokProviders = (item["byokProviders"] as? [String] ?? [])
                .compactMap(LiveVoiceByokProvider.init(rawValue:))
            let voices = item["voices"] as? [String] ?? []
            return LiveVoiceTransportCapability(
                transport: kind,
                available: available,
                authPolicy: policy,
                reason: item["reason"] as? String,
                byokProviders: byokProviders,
                voices: voices
            )
        }
        return LiveVoiceCapabilitiesSnapshot(
            consumerOauthProxyingAllowed: false,
            modes: modes,
            transports: transports,
            activeSessionCount: parseUInt32(root["activeSessionCount"]) ?? 0,
            maxConcurrentSessions: parseUInt32(root["maxConcurrentSessions"]) ?? 1
        )
    }

    public static func decodeBargeInResponse(body: String, status: Int) throws -> LiveVoiceBargeInResponse {
        try checkHttpStatus(body: body, status: status, fallback: "Live Voice barge-in failed (\(status)).")
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(body),
              let sessionID = root["sessionId"] as? String,
              isValidSessionID(sessionID),
              let accepted = root["accepted"] as? Bool,
              let cancelledTurnID = parseSafeUInt64(root["cancelledTurnId"]),
              let activeTurnID = parseSafeUInt64(root["activeTurnId"]),
              let stateStr = root["state"] as? String,
              let state = LiveVoiceSessionState(rawValue: stateStr)
        else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice barge-in response.")
        }
        return LiveVoiceBargeInResponse(
            sessionID: sessionID,
            accepted: accepted,
            cancelledTurnID: cancelledTurnID,
            activeTurnID: activeTurnID,
            state: state
        )
    }

    public static func decodeByokConfigSnapshot(body: String, status: Int) throws -> LiveVoiceByokConfigSnapshot {
        try checkHttpStatus(body: body, status: status, fallback: "Live Voice provider request failed (\(status)).")
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(body),
              let oauthAllowed = root["consumerOauthProxyingAllowed"] as? Bool
        else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice provider response.")
        }
        guard oauthAllowed == false else {
            throw LiveVoiceV2Error.unsafeAuthPolicy
        }
        guard let rawProviders = root["providers"] as? [[String: Any]],
              let rawSettings = root["settings"] as? [String: Any]
        else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice provider response.")
        }

        let providers: [LiveVoiceProviderStatus] = rawProviders.compactMap { item in
            guard let providerStr = item["provider"] as? String,
                  let provider = LiveVoiceByokProvider(rawValue: providerStr),
                  let label = item["label"] as? String,
                  let hasStoredKey = item["hasStoredKey"] as? Bool,
                  let sourceStr = item["keySource"] as? String,
                  let keySource = LiveVoiceKeySource(rawValue: sourceStr),
                  let ready = item["ready"] as? Bool,
                  let supportsRealtime = item["supportsRealtime"] as? Bool,
                  let supportsStt = item["supportsStt"] as? Bool,
                  let supportsTts = item["supportsTts"] as? Bool,
                  let defaultVoice = item["defaultVoice"] as? String
            else {
                return nil
            }
            let voices = parseVoiceOptions(item["voices"] as? [[String: Any]] ?? [])
            return LiveVoiceProviderStatus(
                provider: provider,
                label: label,
                hasStoredKey: hasStoredKey,
                keySource: keySource,
                ready: ready,
                supportsRealtime: supportsRealtime,
                supportsStt: supportsStt,
                supportsTts: supportsTts,
                defaultVoice: defaultVoice,
                voices: voices,
                reason: item["reason"] as? String
            )
        }

        let hearing = (rawSettings["hearingProvider"] as? String)
            .flatMap(LiveVoiceHearingProvider.init(rawValue:)) ?? .local
        let speaking = (rawSettings["speakingProvider"] as? String)
            .flatMap(LiveVoiceSpeakingProvider.init(rawValue:)) ?? .auto
        let voicesMap = rawSettings["voices"] as? [String: String] ?? [:]
        let modelsMap = rawSettings["models"] as? [String: String] ?? [:]

        return LiveVoiceByokConfigSnapshot(
            consumerOauthProxyingAllowed: false,
            providers: providers,
            settings: LiveVoiceSettings(
                hearingProvider: hearing,
                speakingProvider: speaking,
                voices: voicesMap,
                models: modelsMap
            )
        )
    }

    public static func decodeVoiceOptions(body: String, status: Int) -> [LiveVoiceVoiceOption] {
        guard (200..<300).contains(status),
              let data = body.data(using: .utf8),
              let array = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]]
        else {
            return []
        }
        return parseVoiceOptions(array)
    }

    // MARK: - Bounded WebSocket Server Frame Decoder (`decodeLiveV2Frame`)

    public static func decodeServerFrame(
        raw: String,
        binding: LiveVoiceV2Binding
    ) -> LiveVoiceV2ServerFrame? {
        guard raw.utf8.count <= maxServerFrameBytes,
              let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let version = parseUInt32(root["v"]), version == 2,
              let sessionID = root["sessionId"] as? String, sessionID == binding.sessionID,
              let epoch = root["epoch"] as? String, epoch == binding.epoch,
              let seq = parseUInt32(root["seq"]),
              let scopeRevision = parseUInt32(root["scopeRevision"]),
              let payloadDict = root["payload"] as? [String: Any],
              let payload = parsePayload(payloadDict)
        else {
            return nil
        }

        return LiveVoiceV2ServerFrame(
            version: 2,
            sessionID: sessionID,
            epoch: epoch,
            seq: seq,
            scopeRevision: scopeRevision,
            payload: payload
        )
    }

    // MARK: - Private Parsing Helpers

    private static func checkHttpStatus(body: String, status: Int, fallback: String) throws {
        guard (200..<300).contains(status) else {
            if status == 403 {
                throw LiveVoiceV2Error.permissionDenied("This device does not have permission for Live Voice on this computer.")
            }
            let parsed = LiveGoatCoreClientProjections.parseJSONObject(body)
            let code = (parsed?["code"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "http_\(status)"
            let message = (parsed?["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            throw LiveVoiceV2Error.serverError(
                code: code,
                message: (message?.isEmpty == false ? message! : fallback)
            )
        }
    }

    private static func validID(_ value: Any?) -> String? {
        guard let str = value as? String,
              !str.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              str.unicodeScalars.count <= maxIdScalars
        else {
            return nil
        }
        return str
    }

    private static func validText(_ value: Any?, maxScalars: Int = maxTextScalars) -> String? {
        guard let str = value as? String, str.unicodeScalars.count <= maxScalars else {
            return nil
        }
        return str
    }

    private static func validNonBlankText(_ value: Any?, maxScalars: Int = maxTextScalars) -> String? {
        guard let str = validText(value, maxScalars: maxScalars),
              !str.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else {
            return nil
        }
        return str
    }

    private static func parseUInt32(_ value: Any?) -> UInt32? {
        guard let number = value as? NSNumber else { return nil }
        if CFGetTypeID(number) == CFBooleanGetTypeID() { return nil }
        let dbl = number.doubleValue
        guard dbl.isFinite, dbl >= 0, dbl <= Double(UInt32.max), dbl.rounded() == dbl else {
            return nil
        }
        return UInt32(dbl)
    }

    private static func parseSafeUInt64(_ value: Any?) -> UInt64? {
        guard let number = value as? NSNumber else { return nil }
        if CFGetTypeID(number) == CFBooleanGetTypeID() { return nil }
        let dbl = number.doubleValue
        guard dbl.isFinite, dbl >= 0, dbl <= Double(maxSafeWireInteger), dbl.rounded() == dbl else {
            return nil
        }
        return UInt64(dbl)
    }

    private static func parseFeatures(_ dict: [String: Any]) -> LiveVoiceV2Features? {
        guard let canType = dict["canType"] as? Bool,
              let canSaveSummary = dict["canSaveSummary"] as? Bool,
              let playbackFeedback = dict["playbackFeedback"] as? Bool,
              let rawScopes = dict["workScopes"] as? [String], rawScopes.count <= 8,
              let rawObservations = dict["observations"] as? [String], rawObservations.count <= 8
        else {
            return nil
        }
        let scopes = rawScopes.compactMap(LiveVoiceV2Scope.init(rawValue:))
        let observations = rawObservations.compactMap(LiveVoiceV2Observation.init(rawValue:))
        guard scopes.count == rawScopes.count, observations.count == rawObservations.count else {
            return nil
        }
        return LiveVoiceV2Features(
            canType: canType,
            canSaveSummary: canSaveSummary,
            workScopes: scopes,
            playbackFeedback: playbackFeedback,
            observations: observations
        )
    }

    private static func parseMedia(_ dict: [String: Any]) -> LiveVoiceV2Media? {
        guard let kind = dict["kind"] as? String else { return nil }
        switch kind {
        case "codex_webrtc":
            guard let answer = validNonBlankText(dict["answer"], maxScalars: maxSdpScalars) else { return nil }
            return .codexWebrtc(answer: answer)
        case "openai_webrtc":
            guard let answer = validNonBlankText(dict["answer"], maxScalars: maxSdpScalars) else { return nil }
            return .openaiWebrtc(answer: answer)
        case "gemini_pcm":
            guard let formatStr = dict["format"] as? String,
                  let format = LiveVoiceV2Format(rawValue: formatStr),
                  let rate = parseUInt32(dict["sampleRateHz"]), rate > 0
            else { return nil }
            return .geminiPcm(format: format, sampleRateHz: rate)
        case "xai_pcm":
            guard let formatStr = dict["format"] as? String,
                  let format = LiveVoiceV2Format(rawValue: formatStr),
                  let rate = parseUInt32(dict["sampleRateHz"]), rate > 0
            else { return nil }
            return .xaiPcm(format: format, sampleRateHz: rate)
        case "local_stt":
            guard let formatStr = dict["format"] as? String,
                  let format = LiveVoiceV2Format(rawValue: formatStr),
                  let rate = parseUInt32(dict["sampleRateHz"]), rate > 0
            else { return nil }
            return .localStt(format: format, sampleRateHz: rate)
        default:
            return nil
        }
    }

    private static func parsePayload(_ dict: [String: Any]) -> LiveVoiceV2Payload? {
        guard let kind = dict["kind"] as? String else { return nil }
        switch kind {
        case "caption":
            guard let caption = parseCaption(dict, requireText: false) else { return nil }
            return .caption(caption)
        case "phase":
            guard let turnID = validID(dict["turnId"]),
                  let inputStr = dict["input"] as? String,
                  let input = LiveVoiceV2InputPhase(rawValue: inputStr),
                  let outputStr = dict["output"] as? String,
                  let output = LiveVoiceV2OutputPhase(rawValue: outputStr)
            else {
                return nil
            }
            if let rawGen = dict["outputGeneration"], !(rawGen is NSNull), validID(rawGen) == nil { return nil }
            if let rawReason = dict["reason"], !(rawReason is NSNull), validID(rawReason) == nil { return nil }
            return .phase(LiveVoiceV2Phase(
                turnID: turnID,
                outputGeneration: validID(dict["outputGeneration"]),
                input: input,
                output: output,
                reason: validID(dict["reason"])
            ))
        case "work":
            guard let work = parseWork(dict) else { return nil }
            return .work(work)
        case "error", "closed":
            guard let codeStr = dict["code"] as? String,
                  let code = LiveVoiceV2Code(rawValue: codeStr),
                  let recoverable = dict["recoverable"] as? Bool
            else {
                return nil
            }
            var retryAfterMs: UInt32?
            if let rawRetry = dict["retryAfterMs"], !(rawRetry is NSNull) {
                guard let parsed = parseUInt32(rawRetry) else { return nil }
                retryAfterMs = parsed
            }
            return kind == "error"
                ? .error(code: code, recoverable: recoverable, retryAfterMs: retryAfterMs)
                : .closed(code: code, recoverable: recoverable, retryAfterMs: retryAfterMs)
        case "snapshot":
            guard let throughSeq = parseUInt32(dict["throughSeq"]),
                  let rawActive = dict["activeSegments"] as? [[String: Any]], rawActive.count <= 256,
                  let rawFinals = dict["recentFinals"] as? [[String: Any]], rawFinals.count <= 256,
                  let rawJobs = dict["jobs"] as? [[String: Any]], rawJobs.count <= 256,
                  let rawGens = dict["generations"] as? [[String: Any]], rawGens.count <= 256,
                  let rawNotices = dict["notices"] as? [[String: Any]], rawNotices.count <= 256
            else {
                return nil
            }
            let activeSegments = rawActive.compactMap(parseSnapshotSegment)
            let recentFinals = rawFinals.compactMap(parseSnapshotSegment)
            let jobs = rawJobs.compactMap(parseWork)
            let generations: [LiveVoiceV2GenerationState] = rawGens.compactMap { g in
                guard let turnID = validID(g["turnId"]),
                      let gen = validID(g["outputGeneration"]),
                      let cut = g["cut"] as? Bool
                else { return nil }
                return LiveVoiceV2GenerationState(turnID: turnID, outputGeneration: gen, cut: cut)
            }
            let notices: [LiveVoiceV2Notice] = rawNotices.compactMap { n in
                guard let noticeID = validID(n["noticeId"]),
                      let jobID = validID(n["jobId"]),
                      let text = validNonBlankText(n["text"])
                else { return nil }
                return LiveVoiceV2Notice(noticeID: noticeID, jobID: jobID, text: text)
            }
            guard activeSegments.count == rawActive.count,
                  recentFinals.count == rawFinals.count,
                  jobs.count == rawJobs.count,
                  generations.count == rawGens.count,
                  notices.count == rawNotices.count
            else {
                return nil
            }
            return .snapshot(LiveVoiceV2Snapshot(
                throughSeq: throughSeq,
                activeSegments: activeSegments,
                recentFinals: recentFinals,
                jobs: jobs,
                generations: generations,
                notices: notices
            ))
        default:
            return nil
        }
    }

    private static func parseSnapshotSegment(_ dict: [String: Any]) -> LiveVoiceV2SnapshotSegment? {
        guard let firstSeq = parseUInt32(dict["firstSeq"]),
              let captionDict = dict["caption"] as? [String: Any],
              let caption = parseCaption(captionDict, requireText: true)
        else {
            return nil
        }
        return LiveVoiceV2SnapshotSegment(firstSeq: firstSeq, caption: caption)
    }

    private static func parseCaption(_ dict: [String: Any], requireText: Bool) -> LiveVoiceV2Caption? {
        guard let turnID = validID(dict["turnId"]),
              let segmentID = validID(dict["segmentId"]),
              let utteranceID = validID(dict["utteranceId"]),
              let roleStr = dict["role"] as? String,
              let role = LiveVoiceV2Role(rawValue: roleStr),
              let opStr = dict["op"] as? String,
              let op = LiveVoiceV2Op(rawValue: opStr),
              let rev = parseUInt32(dict["rev"])
        else {
            return nil
        }
        // Contract invariant: only assistant output may be interrupted.
        if op == .interrupt && role != .assistant {
            return nil
        }
        let textValue: String?
        if let rawText = dict["text"], !(rawText is NSNull) {
            guard let valid = validText(rawText) else { return nil }
            textValue = valid
        } else {
            textValue = nil
        }
        // Contract invariant: append, replace, and snapshot captions MUST carry text.
        if (requireText || op == .append || op == .replace) && textValue == nil {
            return nil
        }
        return LiveVoiceV2Caption(
            turnID: turnID,
            outputGeneration: validID(dict["outputGeneration"]),
            role: role,
            segmentID: segmentID,
            utteranceID: utteranceID,
            rev: rev,
            op: op,
            text: textValue,
            reason: validID(dict["reason"]),
            heardMs: parseUInt32(dict["heardMs"]),
            heardChars: parseUInt32(dict["heardChars"]),
            clientEventID: validID(dict["clientEventId"])
        )
    }

    private static func parseWork(_ dict: [String: Any]) -> LiveVoiceV2Work? {
        guard let jobID = validID(dict["jobId"]),
              let revision = parseUInt32(dict["revision"]),
              let stateStr = dict["state"] as? String,
              let state = LiveVoiceV2WorkState(rawValue: stateStr),
              let targetRef = validID(dict["targetRef"]),
              let title = validNonBlankText(dict["title"]),
              let rawLinks = dict["links"] as? [[String: Any]], rawLinks.count <= maxCards,
              let rawActions = dict["actions"] as? [String], rawActions.count <= maxCards
        else {
            return nil
        }
        let links: [LiveVoiceV2Link] = rawLinks.compactMap { l in
            guard let kindStr = l["kind"] as? String,
                  let kind = LiveVoiceV2LinkKind(rawValue: kindStr),
                  let ref = validID(l["targetRef"]),
                  let label = validNonBlankText(l["label"])
            else { return nil }
            return LiveVoiceV2Link(kind: kind, targetRef: ref, label: label)
        }
        let actions = rawActions.compactMap(LiveVoiceV2Action.init(rawValue:))
        guard links.count == rawLinks.count, actions.count == rawActions.count else {
            return nil
        }
        let activity = (dict["activity"] as? String).flatMap(LiveVoiceV2Activity.init(rawValue:))
        return LiveVoiceV2Work(
            jobID: jobID,
            revision: revision,
            state: state,
            targetRef: targetRef,
            title: title,
            activity: activity,
            summary: validText(dict["summary"]),
            links: links,
            requestID: validID(dict["requestId"]),
            actions: actions,
            noticeID: validID(dict["noticeId"]),
            resultCode: validID(dict["resultCode"])
        )
    }

    private static func parseVoiceOptions(_ array: [[String: Any]]) -> [LiveVoiceVoiceOption] {
        array.compactMap { item in
            guard let id = item["id"] as? String, !id.isEmpty,
                  let name = item["name"] as? String, !name.isEmpty
            else {
                return nil
            }
            return LiveVoiceVoiceOption(id: id, name: name, category: item["category"] as? String)
        }
    }
}
