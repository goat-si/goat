import Foundation

/// Canonical wire paths, strict bounds, and Rust-backed JSON codecs for Live Voice v2,
/// Live Voice v1 barge-in/stop, and BYOK provider management (`#6862`).
/// Routes live parsing/validation through `RustLiveVoiceSessionBridge` (`LiveVoiceSessionHandle`)
/// when `GoatClientCore` is linked.
public enum LiveVoiceV2Wire {
    public static let capabilitiesPath = "/api/speech/live/v2/capabilities"
    public static let sessionsPath = "/api/speech/live/v2/sessions"
    public static let v1CapabilitiesPath = "/api/speech/live/capabilities"
    public static let v1SessionsPath = "/api/speech/live/sessions"
    public static let providersPath = "/api/speech/live/providers"
    public static let settingsPath = "/api/speech/live/settings"
    public static let ttsPath = "/api/speech/live/tts"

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

    private static let sharedRustCodec = RustLiveVoiceSessionBridge(environmentID: "codec")

    public static func wsPath(sessionID: String) -> String { "/ws/speech/live/v2/\(sessionID)" }
    public static func v1BargeInPath(sessionID: String) -> String { "/api/speech/live/sessions/\(sessionID)/barge-in" }
    public static func v1StopPath(sessionID: String) -> String { "/api/speech/live/sessions/\(sessionID)/stop" }
    public static func providerKeyPath(provider: LiveVoiceByokProvider) -> String { "/api/speech/live/providers/\(provider.rawValue)/key" }
    public static func providerVoicesPath(provider: LiveVoiceByokProvider) -> String { "/api/speech/live/providers/\(provider.rawValue)/voices" }

    public static func isValidSessionID(_ value: String) -> Bool {
        guard !value.isEmpty, value.count <= 128, value != ".", value != ".." else { return false }
        return value.unicodeScalars.allSatisfy { isSafeTokenScalar($0) }
    }

    public static func isSafeVoiceIdentifier(_ value: String) -> Bool {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 128 else { return false }
        return trimmed.unicodeScalars.allSatisfy { isSafeTokenScalar($0) }
    }

    public static func isSafeModelIdentifier(_ value: String) -> Bool { isSafeVoiceIdentifier(value) }

    private static func isSafeTokenScalar(_ s: UnicodeScalar) -> Bool {
        (s >= "a" && s <= "z") || (s >= "A" && s <= "Z") || (s >= "0" && s <= "9") || s == "_" || s == "." || s == "-"
    }

    // MARK: - Encoders

    public static func encodeStartRequest(_ request: LiveVoiceV2StartRequest) -> String {
        var payload: [String: Any] = ["targetRef": request.targetRef, "media": request.media.toWireDictionary()]
        if let m = trimmedNonEmpty(request.model) { payload["model"] = m }
        if let v = trimmedNonEmpty(request.voice) { payload["voice"] = v }
        if let l = trimmedNonEmpty(request.locale) { payload["locale"] = l }
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }

    public static func encodeClientControl(binding: LiveVoiceV2Binding, control: LiveVoiceV2ClientControl, clientEventID: String) -> String {
        LiveGoatCoreClientProjections.encodeJSON([
            "sessionId": binding.sessionID, "epoch": binding.epoch, "scopeRevision": Int(binding.scopeRevision),
            "clientEventId": clientEventID, "kind": control.wireKind, "args": control.wireArgs,
        ])
    }

    public static func encodeBargeInRequest(_ request: LiveVoiceBargeInRequest) -> String {
        var payload: [String: Any] = [:]
        if let turnID = request.expectedTurnID, turnID <= maxSafeWireInteger { payload["expectedTurnId"] = turnID }
        if let reason = trimmedNonEmpty(request.reason) { payload["reason"] = String(reason.prefix(128)) }
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }

    public static func encodeKeySetRequest(_ request: LiveVoiceKeySetRequest) -> String {
        LiveGoatCoreClientProjections.encodeJSON(["apiKey": request.apiKey])
    }

    public static func encodeSettings(_ settings: LiveVoiceSettings) -> String {
        LiveGoatCoreClientProjections.encodeJSON([
            "hearingProvider": settings.hearingProvider.rawValue,
            "speakingProvider": settings.speakingProvider.rawValue,
            "voices": settings.voices, "models": settings.models,
        ])
    }

    public static func encodeTtsRequest(_ request: LiveVoiceTtsRequest) -> String {
        var payload: [String: Any] = ["text": request.text]
        if let provider = request.provider { payload["provider"] = provider.rawValue }
        if let voice = trimmedNonEmpty(request.voice) { payload["voice"] = voice }
        if let model = trimmedNonEmpty(request.model) { payload["model"] = model }
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }

    // MARK: - HTTP Decoders (Routed Through Rust `parseVoiceHttpResponseJson` When Linked)

    public static func decodeCapabilities(body: String, status: Int) throws -> LiveVoiceV2Capabilities {
        try checkHttpStatus(body: body, status: status, fallback: "Failed to load Live Voice v2 capabilities (\(status)).")
        let root: [String: Any]
        #if canImport(GoatClientCore)
        guard let env = try sharedRustCodec.parseVoiceHttpResponseJSON(kind: "live_v2_capabilities", statusCode: status, bodyJSON: body),
              let caps = env["capabilities"] as? [String: Any] else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice v2 capabilities response.")
        }
        root = caps
        #else
        guard body.utf8.count <= maxServerFrameBytes,
              let parsed = LiveGoatCoreClientProjections.parseJSONObject(body) else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice v2 capabilities response.")
        }
        root = parsed
        #endif
        guard let features = parseFeatures(root),
              let rawTransports = root["transports"] as? [String], rawTransports.count <= 8,
              let rawProviders = root["providers"] as? [String], rawProviders.count <= 8 else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice v2 capabilities response.")
        }
        let transports = rawTransports.compactMap(LiveVoiceV2Transport.init(rawValue:))
        let providers = rawProviders.compactMap(LiveVoiceV2Provider.init(rawValue:))
        guard transports.count == rawTransports.count, providers.count == rawProviders.count else {
            throw LiveVoiceV2Error.invalidPayload("Unsupported transport or provider in Live Voice v2 capabilities.")
        }
        var unavailableReason: LiveVoiceV2Code?
        if let rawReason = root["unavailableReason"], !(rawReason is NSNull) {
            guard let str = rawReason as? String, let parsed = LiveVoiceV2Code(rawValue: str) else {
                throw LiveVoiceV2Error.invalidPayload("Invalid unavailableReason in Live Voice v2 capabilities.")
            }
            unavailableReason = parsed
        }
        return LiveVoiceV2Capabilities(features: features, transports: transports, providers: providers, unavailableReason: unavailableReason)
    }

    public static func decodeStarted(body: String, status: Int) throws -> LiveVoiceV2Started {
        try checkHttpStatus(body: body, status: status, fallback: "Could not start Live Voice v2 session (\(status)).")
        let root: [String: Any]
        #if canImport(GoatClientCore)
        guard let env = try sharedRustCodec.parseVoiceHttpResponseJSON(kind: "live_v2_started", statusCode: status, bodyJSON: body),
              let started = env["started"] as? [String: Any] else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice v2 session start payload.")
        }
        root = started
        #else
        guard body.utf8.count <= maxServerFrameBytes,
              let parsed = LiveGoatCoreClientProjections.parseJSONObject(body) else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice v2 session start payload.")
        }
        root = parsed
        #endif
        guard let sessionID = root["sessionId"] as? String, isValidSessionID(sessionID),
              let epoch = validID(root["epoch"]),
              let scopeRevision = parseUInt32(root["scopeRevision"]),
              let featuresDict = root["acceptedFeatures"] as? [String: Any], let acceptedFeatures = parseFeatures(featuresDict),
              let mediaDict = root["media"] as? [String: Any], let media = parseMedia(mediaDict),
              let expiresAt = parseSafeUInt64(root["expiresAt"]), expiresAt > 0 else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice v2 session start payload.")
        }
        return LiveVoiceV2Started(sessionID: sessionID, epoch: epoch, scopeRevision: scopeRevision, acceptedFeatures: acceptedFeatures, media: media, expiresAt: expiresAt)
    }

    public static func decodeV1Capabilities(body: String, status: Int) throws -> LiveVoiceCapabilitiesSnapshot {
        try checkHttpStatus(body: body, status: status, fallback: "Failed to load Live Voice capabilities (\(status)).")
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(body),
              let oauthAllowed = root["consumerOauthProxyingAllowed"] as? Bool else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice capabilities response.")
        }
        guard !oauthAllowed else { throw LiveVoiceV2Error.unsafeAuthPolicy }
        let modes = (root["modes"] as? [String] ?? []).compactMap(LiveVoiceMode.init(rawValue:))
        let transports: [LiveVoiceTransportCapability] = (root["transports"] as? [[String: Any]] ?? []).compactMap { item in
            guard let kind = (item["transport"] as? String).flatMap(LiveVoiceTransportKind.init(rawValue:)),
                  let available = item["available"] as? Bool,
                  let policy = (item["authPolicy"] as? String).flatMap(LiveVoiceAuthPolicy.init(rawValue:)) else { return nil }
            return LiveVoiceTransportCapability(
                transport: kind, available: available, authPolicy: policy, reason: item["reason"] as? String,
                byokProviders: (item["byokProviders"] as? [String] ?? []).compactMap(LiveVoiceByokProvider.init(rawValue:)),
                voices: item["voices"] as? [String] ?? []
            )
        }
        return LiveVoiceCapabilitiesSnapshot(
            consumerOauthProxyingAllowed: false, modes: modes, transports: transports,
            activeSessionCount: parseUInt32(root["activeSessionCount"]) ?? 0,
            maxConcurrentSessions: parseUInt32(root["maxConcurrentSessions"]) ?? 1
        )
    }

    public static func decodeBargeInResponse(body: String, status: Int) throws -> LiveVoiceBargeInResponse {
        try checkHttpStatus(body: body, status: status, fallback: "Live Voice barge-in failed (\(status)).")
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(body),
              let sessionID = root["sessionId"] as? String, isValidSessionID(sessionID),
              let accepted = root["accepted"] as? Bool,
              let cancelledTurnID = parseSafeUInt64(root["cancelledTurnId"]),
              let activeTurnID = parseSafeUInt64(root["activeTurnId"]),
              let state = (root["state"] as? String).flatMap(LiveVoiceSessionState.init(rawValue:)) else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice barge-in response.")
        }
        return LiveVoiceBargeInResponse(sessionID: sessionID, accepted: accepted, cancelledTurnID: cancelledTurnID, activeTurnID: activeTurnID, state: state)
    }

    public static func decodeByokConfigSnapshot(body: String, status: Int) throws -> LiveVoiceByokConfigSnapshot {
        try checkHttpStatus(body: body, status: status, fallback: "Live Voice provider request failed (\(status)).")
        let root: [String: Any]
        #if canImport(GoatClientCore)
        guard let env = try sharedRustCodec.parseVoiceHttpResponseJSON(kind: "byok_config_snapshot", statusCode: status, bodyJSON: body),
              let snap = env["snapshot"] as? [String: Any] else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice provider response.")
        }
        root = snap
        #else
        guard let parsed = LiveGoatCoreClientProjections.parseJSONObject(body) else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice provider response.")
        }
        root = parsed
        #endif
        guard let oauthAllowed = root["consumerOauthProxyingAllowed"] as? Bool else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice provider response.")
        }
        guard !oauthAllowed else { throw LiveVoiceV2Error.unsafeAuthPolicy }
        guard let rawProviders = root["providers"] as? [[String: Any]],
              let rawSettings = root["settings"] as? [String: Any] else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice provider response.")
        }
        let providers: [LiveVoiceProviderStatus] = rawProviders.compactMap { item in
            guard let provider = (item["provider"] as? String).flatMap(LiveVoiceByokProvider.init(rawValue:)),
                  let label = item["label"] as? String,
                  let hasStoredKey = item["hasStoredKey"] as? Bool,
                  let keySource = (item["keySource"] as? String).flatMap(LiveVoiceKeySource.init(rawValue:)),
                  let ready = item["ready"] as? Bool,
                  let supportsRealtime = item["supportsRealtime"] as? Bool,
                  let supportsStt = item["supportsStt"] as? Bool,
                  let supportsTts = item["supportsTts"] as? Bool,
                  let defaultVoice = item["defaultVoice"] as? String else { return nil }
            return LiveVoiceProviderStatus(
                provider: provider, label: label, hasStoredKey: hasStoredKey, keySource: keySource,
                ready: ready, supportsRealtime: supportsRealtime, supportsStt: supportsStt, supportsTts: supportsTts,
                defaultVoice: defaultVoice, voices: parseVoiceOptions(item["voices"] as? [[String: Any]] ?? []),
                reason: item["reason"] as? String
            )
        }
        return LiveVoiceByokConfigSnapshot(
            consumerOauthProxyingAllowed: false,
            providers: providers,
            settings: LiveVoiceSettings(
                hearingProvider: (rawSettings["hearingProvider"] as? String).flatMap(LiveVoiceHearingProvider.init(rawValue:)) ?? .local,
                speakingProvider: (rawSettings["speakingProvider"] as? String).flatMap(LiveVoiceSpeakingProvider.init(rawValue:)) ?? .auto,
                voices: rawSettings["voices"] as? [String: String] ?? [:],
                models: rawSettings["models"] as? [String: String] ?? [:]
            )
        )
    }

    public static func decodeVoiceOptions(body: String, status: Int) -> [LiveVoiceVoiceOption] {
        #if canImport(GoatClientCore)
        if let env = try? sharedRustCodec.parseVoiceHttpResponseJSON(kind: "byok_provider_voices", statusCode: status, bodyJSON: body),
           let array = env["voices"] as? [[String: Any]] {
            return parseVoiceOptions(array)
        }
        #endif
        guard (200..<300).contains(status),
              let data = body.data(using: .utf8),
              let array = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else { return [] }
        return parseVoiceOptions(array)
    }

    // MARK: - Bounded WebSocket Server Frame Decoder

    public static func decodeServerFrame(raw: String, binding: LiveVoiceV2Binding) -> LiveVoiceV2ServerFrame? {
        guard raw.utf8.count <= maxServerFrameBytes,
              let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              parseUInt32(root["v"]) == 2,
              (root["sessionId"] as? String) == binding.sessionID,
              (root["epoch"] as? String) == binding.epoch,
              let seq = parseUInt32(root["seq"]),
              let scopeRevision = parseUInt32(root["scopeRevision"]),
              let payloadDict = root["payload"] as? [String: Any],
              let payload = parsePayload(payloadDict) else { return nil }
        return LiveVoiceV2ServerFrame(version: 2, sessionID: binding.sessionID, epoch: binding.epoch, seq: seq, scopeRevision: scopeRevision, payload: payload)
    }

    // MARK: - Compact Parsing Helpers

    private static func trimmedNonEmpty(_ raw: String?) -> String? {
        let t = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return t.isEmpty ? nil : t
    }

    private static func checkHttpStatus(body: String, status: Int, fallback: String) throws {
        guard (200..<300).contains(status) else {
            if status == 403 {
                throw LiveVoiceV2Error.permissionDenied("This device does not have permission for Live Voice on this computer.")
            }
            let parsed = LiveGoatCoreClientProjections.parseJSONObject(body)
            let code = trimmedNonEmpty(parsed?["code"] as? String) ?? "http_\(status)"
            let message = trimmedNonEmpty(parsed?["message"] as? String) ?? fallback
            throw LiveVoiceV2Error.serverError(code: code, message: message)
        }
    }

    private static func validID(_ value: Any?) -> String? {
        guard let s = value as? String, !s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, s.unicodeScalars.count <= maxIdScalars else { return nil }
        return s
    }

    private static func validText(_ value: Any?, maxScalars: Int = maxTextScalars) -> String? {
        guard let s = value as? String, s.unicodeScalars.count <= maxScalars else { return nil }
        return s
    }

    private static func validNonBlankText(_ value: Any?, maxScalars: Int = maxTextScalars) -> String? {
        guard let s = validText(value, maxScalars: maxScalars), !s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return s
    }

    private static func parseUInt32(_ value: Any?) -> UInt32? {
        guard let n = value as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID() else { return nil }
        let d = n.doubleValue
        guard d.isFinite, d >= 0, d <= Double(UInt32.max), d.rounded() == d else { return nil }
        return UInt32(d)
    }

    private static func parseSafeUInt64(_ value: Any?) -> UInt64? {
        guard let n = value as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID() else { return nil }
        let d = n.doubleValue
        guard d.isFinite, d >= 0, d <= Double(maxSafeWireInteger), d.rounded() == d else { return nil }
        return UInt64(d)
    }

    private static func parseFeatures(_ dict: [String: Any]) -> LiveVoiceV2Features? {
        guard let canType = dict["canType"] as? Bool,
              let canSaveSummary = dict["canSaveSummary"] as? Bool,
              let playbackFeedback = dict["playbackFeedback"] as? Bool,
              let rawScopes = dict["workScopes"] as? [String], rawScopes.count <= 8,
              let rawObs = dict["observations"] as? [String], rawObs.count <= 8 else { return nil }
        let scopes = rawScopes.compactMap(LiveVoiceV2Scope.init(rawValue:))
        let obs = rawObs.compactMap(LiveVoiceV2Observation.init(rawValue:))
        guard scopes.count == rawScopes.count, obs.count == rawObs.count else { return nil }
        return LiveVoiceV2Features(canType: canType, canSaveSummary: canSaveSummary, workScopes: scopes, playbackFeedback: playbackFeedback, observations: obs)
    }

    private static func parseMedia(_ dict: [String: Any]) -> LiveVoiceV2Media? {
        guard let kind = dict["kind"] as? String else { return nil }
        switch kind {
        case "codex_webrtc": return validNonBlankText(dict["answer"], maxScalars: maxSdpScalars).map(LiveVoiceV2Media.codexWebrtc)
        case "openai_webrtc": return validNonBlankText(dict["answer"], maxScalars: maxSdpScalars).map(LiveVoiceV2Media.openaiWebrtc)
        case "gemini_pcm", "xai_pcm", "local_stt":
            guard let format = (dict["format"] as? String).flatMap(LiveVoiceV2Format.init(rawValue:)),
                  let rate = parseUInt32(dict["sampleRateHz"]), rate > 0 else { return nil }
            if kind == "gemini_pcm" { return .geminiPcm(format: format, sampleRateHz: rate) }
            if kind == "xai_pcm" { return .xaiPcm(format: format, sampleRateHz: rate) }
            return .localStt(format: format, sampleRateHz: rate)
        default: return nil
        }
    }

    private static func parsePayload(_ dict: [String: Any]) -> LiveVoiceV2Payload? {
        guard let kind = dict["kind"] as? String else { return nil }
        switch kind {
        case "caption": return parseCaption(dict, requireText: false).map(LiveVoiceV2Payload.caption)
        case "phase":
            guard let turnID = validID(dict["turnId"]),
                  let input = (dict["input"] as? String).flatMap(LiveVoiceV2InputPhase.init(rawValue:)),
                  let output = (dict["output"] as? String).flatMap(LiveVoiceV2OutputPhase.init(rawValue:)) else { return nil }
            if let rawGen = dict["outputGeneration"], !(rawGen is NSNull), validID(rawGen) == nil { return nil }
            if let rawReason = dict["reason"], !(rawReason is NSNull), validID(rawReason) == nil { return nil }
            return .phase(LiveVoiceV2Phase(turnID: turnID, outputGeneration: validID(dict["outputGeneration"]), input: input, output: output, reason: validID(dict["reason"])))
        case "work": return parseWork(dict).map(LiveVoiceV2Payload.work)
        case "error", "closed":
            guard let code = (dict["code"] as? String).flatMap(LiveVoiceV2Code.init(rawValue:)),
                  let recoverable = dict["recoverable"] as? Bool else { return nil }
            var retryAfterMs: UInt32?
            if let rawRetry = dict["retryAfterMs"], !(rawRetry is NSNull) {
                guard let parsed = parseUInt32(rawRetry) else { return nil }
                retryAfterMs = parsed
            }
            return kind == "error" ? .error(code: code, recoverable: recoverable, retryAfterMs: retryAfterMs) : .closed(code: code, recoverable: recoverable, retryAfterMs: retryAfterMs)
        case "snapshot":
            guard let throughSeq = parseUInt32(dict["throughSeq"]),
                  let rawActive = dict["activeSegments"] as? [[String: Any]], rawActive.count <= 256,
                  let rawFinals = dict["recentFinals"] as? [[String: Any]], rawFinals.count <= 256,
                  let rawJobs = dict["jobs"] as? [[String: Any]], rawJobs.count <= 256,
                  let rawGens = dict["generations"] as? [[String: Any]], rawGens.count <= 256,
                  let rawNotices = dict["notices"] as? [[String: Any]], rawNotices.count <= 256 else { return nil }
            let active = rawActive.compactMap(parseSnapshotSegment)
            let finals = rawFinals.compactMap(parseSnapshotSegment)
            let jobs = rawJobs.compactMap(parseWork)
            let gens = rawGens.compactMap { g -> LiveVoiceV2GenerationState? in
                guard let t = validID(g["turnId"]), let gen = validID(g["outputGeneration"]), let cut = g["cut"] as? Bool else { return nil }
                return LiveVoiceV2GenerationState(turnID: t, outputGeneration: gen, cut: cut)
            }
            let notices = rawNotices.compactMap { n -> LiveVoiceV2Notice? in
                guard let nid = validID(n["noticeId"]), let jid = validID(n["jobId"]), let text = validNonBlankText(n["text"]) else { return nil }
                return LiveVoiceV2Notice(noticeID: nid, jobID: jid, text: text)
            }
            guard active.count == rawActive.count, finals.count == rawFinals.count, jobs.count == rawJobs.count, gens.count == rawGens.count, notices.count == rawNotices.count else { return nil }
            return .snapshot(LiveVoiceV2Snapshot(throughSeq: throughSeq, activeSegments: active, recentFinals: finals, jobs: jobs, generations: gens, notices: notices))
        default: return nil
        }
    }

    private static func parseSnapshotSegment(_ dict: [String: Any]) -> LiveVoiceV2SnapshotSegment? {
        guard let firstSeq = parseUInt32(dict["firstSeq"]),
              let captionDict = dict["caption"] as? [String: Any],
              let caption = parseCaption(captionDict, requireText: true) else { return nil }
        return LiveVoiceV2SnapshotSegment(firstSeq: firstSeq, caption: caption)
    }

    private static func parseCaption(_ dict: [String: Any], requireText: Bool) -> LiveVoiceV2Caption? {
        guard let turnID = validID(dict["turnId"]), let segmentID = validID(dict["segmentId"]),
              let utteranceID = validID(dict["utteranceId"]),
              let role = (dict["role"] as? String).flatMap(LiveVoiceV2Role.init(rawValue:)),
              let op = (dict["op"] as? String).flatMap(LiveVoiceV2Op.init(rawValue:)),
              let rev = parseUInt32(dict["rev"]),
              !(op == .interrupt && role != .assistant) else { return nil }
        let textValue: String?
        if let rawText = dict["text"], !(rawText is NSNull) {
            guard let valid = validText(rawText) else { return nil }
            textValue = valid
        } else { textValue = nil }
        if (requireText || op == .append || op == .replace) && textValue == nil { return nil }
        return LiveVoiceV2Caption(
            turnID: turnID, outputGeneration: validID(dict["outputGeneration"]), role: role, segmentID: segmentID,
            utteranceID: utteranceID, rev: rev, op: op, text: textValue, reason: validID(dict["reason"]),
            heardMs: parseUInt32(dict["heardMs"]), heardChars: parseUInt32(dict["heardChars"]), clientEventID: validID(dict["clientEventId"])
        )
    }

    private static func parseWork(_ dict: [String: Any]) -> LiveVoiceV2Work? {
        guard let jobID = validID(dict["jobId"]), let revision = parseUInt32(dict["revision"]),
              let state = (dict["state"] as? String).flatMap(LiveVoiceV2WorkState.init(rawValue:)),
              let targetRef = validID(dict["targetRef"]), let title = validNonBlankText(dict["title"]),
              let rawLinks = dict["links"] as? [[String: Any]], rawLinks.count <= maxCards,
              let rawActions = dict["actions"] as? [String], rawActions.count <= maxCards else { return nil }
        let links = rawLinks.compactMap { l -> LiveVoiceV2Link? in
            guard let kind = (l["kind"] as? String).flatMap(LiveVoiceV2LinkKind.init(rawValue:)),
                  let ref = validID(l["targetRef"]), let label = validNonBlankText(l["label"]) else { return nil }
            return LiveVoiceV2Link(kind: kind, targetRef: ref, label: label)
        }
        let actions = rawActions.compactMap(LiveVoiceV2Action.init(rawValue:))
        guard links.count == rawLinks.count, actions.count == rawActions.count else { return nil }
        return LiveVoiceV2Work(
            jobID: jobID, revision: revision, state: state, targetRef: targetRef, title: title,
            activity: (dict["activity"] as? String).flatMap(LiveVoiceV2Activity.init(rawValue:)),
            summary: validText(dict["summary"]), links: links, requestID: validID(dict["requestId"]),
            actions: actions, noticeID: validID(dict["noticeId"]), resultCode: validID(dict["resultCode"])
        )
    }

    private static func parseVoiceOptions(_ array: [[String: Any]]) -> [LiveVoiceVoiceOption] {
        array.compactMap { item in
            guard let id = item["id"] as? String, !id.isEmpty, let name = item["name"] as? String, !name.isEmpty else { return nil }
            return LiveVoiceVoiceOption(id: id, name: name, category: item["category"] as? String)
        }
    }
}
