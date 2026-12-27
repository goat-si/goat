import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Canonical wire paths, strict bounds, and Rust-backed JSON codecs for Live Voice v2,
/// Live Voice v1 barge-in/stop, and BYOK provider management (`R-19D`).
public enum LiveVoiceV2Wire {
    public static let capabilitiesPath = "/api/speech/live/v2/capabilities"
    public static let sessionsPath = "/api/speech/live/v2/sessions"
    public static let v1CapabilitiesPath = "/api/speech/live/capabilities"
    public static let v1SessionsPath = "/api/speech/live/sessions"
    public static let providersPath = "/api/speech/live/providers"
    public static let settingsPath = "/api/speech/live/settings"
    public static let ttsPath = "/api/speech/live/tts"

    public static let maxClientFrameBytes = 32 * 1024, maxServerFrameBytes = 256 * 1024
    public static let maxIdScalars = 256, maxTextScalars = 8_192, maxSdpScalars = 65_536, maxCards = 64
    public static let maxSafeWireInteger: UInt64 = 9_007_199_254_740_991
    /// The computer gives a provider 35 s to answer a start (realtime/http.rs), so the phone waits a little longer.
    public static let capabilitiesTimeoutMs: UInt64 = 10_000, sessionStartTimeoutMs: UInt64 = 40_000, socketOpenTimeoutMs: UInt64 = 15_000, controlTimeoutMs: UInt64 = 15_000, ttsTimeoutMs: UInt64 = 25_000

    private static let sharedRustCodec = RustLiveVoiceSessionBridge(environmentID: "codec")

    public static func wsPath(sessionID: String) -> String { "/ws/speech/live/v2/\(sessionID)" }
    public static func v1BargeInPath(sessionID: String) -> String { "/api/speech/live/sessions/\(sessionID)/barge-in" }
    public static func v1StopPath(sessionID: String) -> String { "/api/speech/live/sessions/\(sessionID)/stop" }
    public static func providerKeyPath(provider: LiveVoiceByokProvider) -> String { "/api/speech/live/providers/\(provider.rawValue)/key" }
    public static func providerVoicesPath(provider: LiveVoiceByokProvider) -> String { "/api/speech/live/providers/\(provider.rawValue)/voices" }

    public static func isValidSessionID(_ value: String) -> Bool {
        #if canImport(GoatClientCore)
        return penIsLiveVoiceV2Route(wsPath: wsPath(sessionID: value))
        #else
        return RustLiveVoiceV2TransportBridge.isLiveVoiceV2Route(wsPath(sessionID: value))
        #endif
    }

    public static func isSafeVoiceIdentifier(_ value: String) -> Bool {
        let t = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return !t.isEmpty && t.count <= 128 && t.unicodeScalars.allSatisfy {
            ($0 >= "a" && $0 <= "z") || ($0 >= "A" && $0 <= "Z") || ($0 >= "0" && $0 <= "9") || $0 == "_" || $0 == "." || $0 == "-"
        }
    }
    public static func isSafeModelIdentifier(_ value: String) -> Bool { isSafeVoiceIdentifier(value) }

    // MARK: - Encoders

    public static func encodeStartRequest(_ r: LiveVoiceV2StartRequest) -> String {
        var p: [String: Any] = ["targetRef": r.targetRef, "media": r.media.toWireDictionary()]
        if let m = trimmed(r.model) { p["model"] = m }; if let v = trimmed(r.voice) { p["voice"] = v }; if let l = trimmed(r.locale) { p["locale"] = l }
        return LiveGoatCoreClientProjections.encodeJSON(p)
    }

    public static func encodeClientControl(binding: LiveVoiceV2Binding, control: LiveVoiceV2ClientControl, clientEventID: String) -> String {
        LiveGoatCoreClientProjections.encodeJSON([
            "sessionId": binding.sessionID, "epoch": binding.epoch, "scopeRevision": Int(binding.scopeRevision),
            "clientEventId": clientEventID, "kind": control.wireKind, "args": control.wireArgs,
        ])
    }

    public static func encodeBargeInRequest(_ r: LiveVoiceBargeInRequest) -> String {
        var p: [String: Any] = [:]
        if let id = r.expectedTurnID, id <= maxSafeWireInteger { p["expectedTurnId"] = id }
        if let reason = trimmed(r.reason) { p["reason"] = String(reason.prefix(128)) }
        return LiveGoatCoreClientProjections.encodeJSON(p)
    }

    public static func encodeKeySetRequest(_ r: LiveVoiceKeySetRequest) -> String { LiveGoatCoreClientProjections.encodeJSON(["apiKey": r.apiKey]) }

    public static func encodeSettings(_ s: LiveVoiceSettings) -> String {
        LiveGoatCoreClientProjections.encodeJSON(["hearingProvider": s.hearingProvider.rawValue, "speakingProvider": s.speakingProvider.rawValue, "voices": s.voices, "models": s.models])
    }

    public static func encodeTtsRequest(_ r: LiveVoiceTtsRequest) -> String {
        var p: [String: Any] = ["text": r.text]
        if let prov = r.provider { p["provider"] = prov.rawValue }; if let v = trimmed(r.voice) { p["voice"] = v }; if let m = trimmed(r.model) { p["model"] = m }
        return LiveGoatCoreClientProjections.encodeJSON(p)
    }

    // MARK: - HTTP Decoders (Routed Through Rust `parseVoiceHttpResponseJson` When Linked)

    private static func decodeValidatedData<T: Decodable>(_ type: T.Type, kind: String?, key: String?, status: Int, body: String, errorMsg: String) throws -> T {
        let data: Data
        #if canImport(GoatClientCore)
        if let kind, let key {
            guard let env = try sharedRustCodec.parseVoiceHttpResponseJSON(kind: kind, statusCode: status, bodyJSON: body),
                  let inner = env[key], JSONSerialization.isValidJSONObject(inner),
                  let serialized = try? JSONSerialization.data(withJSONObject: inner) else { throw LiveVoiceV2Error.invalidPayload(errorMsg) }
            data = serialized
        } else {
            guard body.utf8.count <= maxServerFrameBytes else { throw LiveVoiceV2Error.invalidPayload(errorMsg) }
            data = Data(body.utf8)
        }
        #else
        guard body.utf8.count <= maxServerFrameBytes else { throw LiveVoiceV2Error.invalidPayload(errorMsg) }
        data = Data(body.utf8)
        #endif
        do { return try JSONDecoder().decode(type, from: data) } catch { throw LiveVoiceV2Error.invalidPayload(errorMsg) }
    }

    public static func decodeCapabilities(body: String, status: Int) throws -> LiveVoiceV2Capabilities {
        try checkHttpStatus(body: body, status: status, fallback: "Failed to load Live Voice v2 capabilities (\(status)).")
        let d = try decodeValidatedData(WireCapabilities.self, kind: "live_v2_capabilities", key: "capabilities", status: status, body: body, errorMsg: "Invalid Live Voice v2 capabilities response.")
        guard d.workScopes.count <= 8, d.observations.count <= 8, d.transports.count <= 8, d.providers.count <= 8 else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice v2 capabilities response.")
        }
        return LiveVoiceV2Capabilities(
            features: LiveVoiceV2Features(canType: d.canType, canSaveSummary: d.canSaveSummary, workScopes: d.workScopes, playbackFeedback: d.playbackFeedback, observations: d.observations),
            transports: d.transports, providers: d.providers, unavailableReason: d.unavailableReason
        )
    }

    public static func decodeStarted(body: String, status: Int) throws -> LiveVoiceV2Started {
        try checkHttpStatus(body: body, status: status, fallback: "Could not start Live Voice v2 session (\(status)).")
        let d = try decodeValidatedData(WireStarted.self, kind: "live_v2_started", key: "started", status: status, body: body, errorMsg: "Invalid Live Voice v2 session start payload.")
        guard isValidSessionID(d.sessionId), validID(d.epoch) != nil, d.expiresAt > 0, d.expiresAt <= maxSafeWireInteger,
              d.acceptedFeatures.workScopes.count <= 8, d.acceptedFeatures.observations.count <= 8, let media = d.media.toModel() else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice v2 session start payload.")
        }
        let f = d.acceptedFeatures
        return LiveVoiceV2Started(
            sessionID: d.sessionId, epoch: d.epoch, scopeRevision: d.scopeRevision,
            acceptedFeatures: LiveVoiceV2Features(canType: f.canType, canSaveSummary: f.canSaveSummary, workScopes: f.workScopes, playbackFeedback: f.playbackFeedback, observations: f.observations),
            media: media, expiresAt: d.expiresAt
        )
    }

    public static func decodeV1Capabilities(body: String, status: Int) throws -> LiveVoiceCapabilitiesSnapshot {
        try checkHttpStatus(body: body, status: status, fallback: "Failed to load Live Voice capabilities (\(status)).")
        let d = try decodeValidatedData(WireV1Caps.self, kind: nil, key: nil, status: status, body: body, errorMsg: "Invalid Live Voice capabilities response.")
        guard !d.consumerOauthProxyingAllowed else { throw LiveVoiceV2Error.unsafeAuthPolicy }
        let transports = (d.transports ?? []).compactMap(\.value).compactMap { t -> LiveVoiceTransportCapability? in
            guard let k = LiveVoiceTransportKind(rawValue: t.transport), let p = LiveVoiceAuthPolicy(rawValue: t.authPolicy) else { return nil }
            return LiveVoiceTransportCapability(transport: k, available: t.available, authPolicy: p, reason: t.reason, byokProviders: (t.byokProviders ?? []).compactMap(LiveVoiceByokProvider.init(rawValue:)), voices: t.voices ?? [])
        }
        return LiveVoiceCapabilitiesSnapshot(consumerOauthProxyingAllowed: false, modes: (d.modes ?? []).compactMap(LiveVoiceMode.init(rawValue:)), transports: transports, activeSessionCount: d.activeSessionCount ?? 0, maxConcurrentSessions: d.maxConcurrentSessions ?? 1)
    }

    public static func decodeBargeInResponse(body: String, status: Int) throws -> LiveVoiceBargeInResponse {
        try checkHttpStatus(body: body, status: status, fallback: "Live Voice barge-in failed (\(status)).")
        let d = try decodeValidatedData(WireBargeIn.self, kind: nil, key: nil, status: status, body: body, errorMsg: "Invalid Live Voice barge-in response.")
        guard isValidSessionID(d.sessionId), d.cancelledTurnId <= maxSafeWireInteger, d.activeTurnId <= maxSafeWireInteger, let s = LiveVoiceSessionState(rawValue: d.state) else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice barge-in response.")
        }
        return LiveVoiceBargeInResponse(sessionID: d.sessionId, accepted: d.accepted, cancelledTurnID: d.cancelledTurnId, activeTurnID: d.activeTurnId, state: s)
    }

    public static func decodeByokConfigSnapshot(body: String, status: Int) throws -> LiveVoiceByokConfigSnapshot {
        try checkHttpStatus(body: body, status: status, fallback: GoatL10n.sourceText("Live Voice provider request failed (\(status))."))
        let d = try decodeValidatedData(WireByokSnapshot.self, kind: "byok_config_snapshot", key: "snapshot", status: status, body: body, errorMsg: "Invalid Live Voice provider response.")
        guard !d.consumerOauthProxyingAllowed else { throw LiveVoiceV2Error.unsafeAuthPolicy }
        let providers = d.providers.compactMap(\.value).compactMap { i -> LiveVoiceProviderStatus? in
            guard let p = LiveVoiceByokProvider(rawValue: i.provider), let src = LiveVoiceKeySource(rawValue: i.keySource) else { return nil }
            return LiveVoiceProviderStatus(provider: p, label: i.label, hasStoredKey: i.hasStoredKey, keySource: src, ready: i.ready, supportsRealtime: i.supportsRealtime, supportsStt: i.supportsStt, supportsTts: i.supportsTts, defaultVoice: i.defaultVoice, voices: (i.voices ?? []).compactMap(\.value).compactMap(\.toModel), reason: i.reason)
        }
        return LiveVoiceByokConfigSnapshot(
            consumerOauthProxyingAllowed: false, providers: providers,
            settings: LiveVoiceSettings(
                hearingProvider: d.settings.hearingProvider.flatMap(LiveVoiceHearingProvider.init(rawValue:)) ?? .local,
                speakingProvider: d.settings.speakingProvider.flatMap(LiveVoiceSpeakingProvider.init(rawValue:)) ?? .auto,
                voices: d.settings.voices ?? [:], models: d.settings.models ?? [:]
            )
        )
    }

    public static func decodeVoiceOptions(body: String, status: Int) -> [LiveVoiceVoiceOption] {
        guard (200..<300).contains(status) else { return [] }
        return ((try? decodeValidatedData([LossyElement<WireVoiceOption>].self, kind: "byok_provider_voices", key: "voices", status: status, body: body, errorMsg: "")) ?? []).compactMap(\.value).compactMap(\.toModel)
    }

    // MARK: - Bounded WebSocket Server Frame Decoder

    public static func decodeServerFrame(raw: String, binding: LiveVoiceV2Binding) -> LiveVoiceV2ServerFrame? {
        guard raw.utf8.count <= maxServerFrameBytes,
              let f = try? JSONDecoder().decode(WireServerFrame.self, from: Data(raw.utf8)),
              f.v == 2, f.sessionId == binding.sessionID, f.epoch == binding.epoch,
              let payload = f.payload.toModel() else { return nil }
        return LiveVoiceV2ServerFrame(version: 2, sessionID: binding.sessionID, epoch: binding.epoch, seq: f.seq, scopeRevision: f.scopeRevision, payload: payload)
    }

    // MARK: - Compact Helpers & Wire DTOs

    private static func trimmed(_ raw: String?) -> String? { let t = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""; return t.isEmpty ? nil : t }
    private static func validID(_ s: String?) -> String? { s.flatMap { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && $0.unicodeScalars.count <= maxIdScalars ? $0 : nil } }
    private static func validText(_ s: String?, max: Int = maxTextScalars) -> String? { s.flatMap { $0.unicodeScalars.count <= max ? $0 : nil } }
    private static func validNonBlank(_ s: String?, max: Int = maxTextScalars) -> String? { validText(s, max: max).flatMap { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : $0 } }

    private static func checkHttpStatus(body: String, status: Int, fallback: String) throws {
        guard !(200..<300).contains(status) else { return }
        if status == 403 { throw LiveVoiceV2Error.permissionDenied(GoatL10n.sourceText("This device does not have permission for Live Voice on this computer.")) }
        let p = LiveGoatCoreClientProjections.parseJSONObject(body)
        throw LiveVoiceV2Error.serverError(code: trimmed(p?["code"] as? String) ?? "http_\(status)", message: trimmed(p?["message"] as? String) ?? fallback)
    }

    private struct WireFeatures: Decodable { let canType: Bool, canSaveSummary: Bool, workScopes: [LiveVoiceV2Scope], playbackFeedback: Bool, observations: [LiveVoiceV2Observation] }
    private struct WireCapabilities: Decodable { let canType: Bool, canSaveSummary: Bool, workScopes: [LiveVoiceV2Scope], playbackFeedback: Bool, observations: [LiveVoiceV2Observation], transports: [LiveVoiceV2Transport], providers: [LiveVoiceV2Provider], unavailableReason: LiveVoiceV2Code? }
    private struct WireMedia: Decodable {
        let kind: String, answer: String?, format: LiveVoiceV2Format?, sampleRateHz: UInt32?
        func toModel() -> LiveVoiceV2Media? {
            switch kind {
            case "codex_webrtc": return validNonBlank(answer, max: maxSdpScalars).map(LiveVoiceV2Media.codexWebrtc)
            case "openai_webrtc": return validNonBlank(answer, max: maxSdpScalars).map(LiveVoiceV2Media.openaiWebrtc)
            case "gemini_pcm", "xai_pcm", "local_stt":
                guard let f = format, let r = sampleRateHz, r > 0 else { return nil }
                return kind == "gemini_pcm" ? .geminiPcm(format: f, sampleRateHz: r) : (kind == "xai_pcm" ? .xaiPcm(format: f, sampleRateHz: r) : .localStt(format: f, sampleRateHz: r))
            default: return nil
            }
        }
    }
    private struct WireStarted: Decodable { let sessionId: String, epoch: String, scopeRevision: UInt32, acceptedFeatures: WireFeatures, media: WireMedia, expiresAt: UInt64 }
    private struct LossyElement<T: Decodable>: Decodable {
        let value: T?
        init(from decoder: any Decoder) { value = try? T(from: decoder) }
    }
    private struct WireV1Transport: Decodable { let transport: String, available: Bool, authPolicy: String, reason: String?, byokProviders: [String]?, voices: [String]? }
    private struct WireV1Caps: Decodable { let consumerOauthProxyingAllowed: Bool, modes: [String]?, transports: [LossyElement<WireV1Transport>]?, activeSessionCount: UInt32?, maxConcurrentSessions: UInt32? }
    private struct WireBargeIn: Decodable { let sessionId: String, accepted: Bool, cancelledTurnId: UInt64, activeTurnId: UInt64, state: String }
    private struct WireVoiceOption: Decodable {
        let id: String?, name: String?, category: String?
        var toModel: LiveVoiceVoiceOption? { guard let id, !id.isEmpty, let name, !name.isEmpty else { return nil }; return LiveVoiceVoiceOption(id: id, name: name, category: category) }
    }
    private struct WireByokProvider: Decodable { let provider: String, label: String, hasStoredKey: Bool, keySource: String, ready: Bool, supportsRealtime: Bool, supportsStt: Bool, supportsTts: Bool, defaultVoice: String, voices: [LossyElement<WireVoiceOption>]?, reason: String? }
    private struct WireByokSettings: Decodable { let hearingProvider: String?, speakingProvider: String?, voices: [String: String]?, models: [String: String]? }
    private struct WireByokSnapshot: Decodable { let consumerOauthProxyingAllowed: Bool, providers: [LossyElement<WireByokProvider>], settings: WireByokSettings }

    private struct WireLink: Decodable { let kind: LiveVoiceV2LinkKind, targetRef: String, label: String }
    private struct WireWork: Decodable {
        let jobId: String, revision: UInt32, state: LiveVoiceV2WorkState, targetRef: String, title: String, activity: String?
        let summary: String?, links: [WireLink], requestId: String?, actions: [LiveVoiceV2Action], noticeId: String?, resultCode: String?
        func toModel() -> LiveVoiceV2Work? {
            guard validID(jobId) != nil, validID(targetRef) != nil, validNonBlank(title) != nil, links.count <= maxCards, actions.count <= maxCards else { return nil }
            let mappedLinks = links.compactMap { l -> LiveVoiceV2Link? in (validID(l.targetRef) != nil && validNonBlank(l.label) != nil) ? LiveVoiceV2Link(kind: l.kind, targetRef: l.targetRef, label: l.label) : nil }
            guard mappedLinks.count == links.count else { return nil }
            return LiveVoiceV2Work(jobID: jobId, revision: revision, state: state, targetRef: targetRef, title: title, activity: activity.flatMap(LiveVoiceV2Activity.init(rawValue:)), summary: validText(summary), links: mappedLinks, requestID: validID(requestId), actions: actions, noticeID: validID(noticeId), resultCode: validID(resultCode))
        }
    }
    private struct WireCaption: Decodable {
        let turnId: String, outputGeneration: String?, role: LiveVoiceV2Role, segmentId: String, utteranceId: String, rev: UInt32, op: LiveVoiceV2Op
        let text: String?, reason: String?, heardMs: UInt32?, heardChars: UInt32?, clientEventId: String?
        func toModel(requireText: Bool) -> LiveVoiceV2Caption? {
            guard validID(turnId) != nil, validID(segmentId) != nil, validID(utteranceId) != nil, !(op == .interrupt && role != .assistant) else { return nil }
            if let outputGeneration, validID(outputGeneration) == nil { return nil }
            if let reason, validID(reason) == nil { return nil }
            if let clientEventId, validID(clientEventId) == nil { return nil }
            if let text, validText(text) == nil { return nil }
            if (requireText || op == .append || op == .replace) && text == nil { return nil }
            return LiveVoiceV2Caption(turnID: turnId, outputGeneration: outputGeneration, role: role, segmentID: segmentId, utteranceID: utteranceId, rev: rev, op: op, text: text, reason: reason, heardMs: heardMs, heardChars: heardChars, clientEventID: clientEventId)
        }
    }
    private struct WireSnapSeg: Decodable { let firstSeq: UInt32, caption: WireCaption }
    private struct WireGen: Decodable { let turnId: String, outputGeneration: String, cut: Bool }
    private struct WireNotice: Decodable { let noticeId: String, jobId: String, text: String }
    private struct WirePayload: Decodable {
        let kind: String
        let turnId: String?, outputGeneration: String?, input: LiveVoiceV2InputPhase?, output: LiveVoiceV2OutputPhase?, reason: String?
        let role: LiveVoiceV2Role?, segmentId: String?, utteranceId: String?, rev: UInt32?, op: LiveVoiceV2Op?, text: String?, heardMs: UInt32?, heardChars: UInt32?, clientEventId: String?
        let jobId: String?, revision: UInt32?, state: LiveVoiceV2WorkState?, targetRef: String?, title: String?, activity: String?, summary: String?, links: [WireLink]?, requestId: String?, actions: [LiveVoiceV2Action]?, noticeId: String?, resultCode: String?
        let code: LiveVoiceV2Code?, recoverable: Bool?, retryAfterMs: UInt32?
        let throughSeq: UInt32?, activeSegments: [WireSnapSeg]?, recentFinals: [WireSnapSeg]?, jobs: [WireWork]?, generations: [WireGen]?, notices: [WireNotice]?

        func toModel() -> LiveVoiceV2Payload? {
            switch kind {
            case "caption":
                guard let t = turnId, let r = role, let s = segmentId, let u = utteranceId, let rv = rev, let o = op else { return nil }
                return WireCaption(turnId: t, outputGeneration: outputGeneration, role: r, segmentId: s, utteranceId: u, rev: rv, op: o, text: text, reason: reason, heardMs: heardMs, heardChars: heardChars, clientEventId: clientEventId).toModel(requireText: false).map(LiveVoiceV2Payload.caption)
            case "phase":
                guard let t = validID(turnId), let inp = input, let out = output else { return nil }
                if let g = outputGeneration, validID(g) == nil { return nil }; if let r = reason, validID(r) == nil { return nil }
                return .phase(LiveVoiceV2Phase(turnID: t, outputGeneration: outputGeneration, input: inp, output: out, reason: reason))
            case "work":
                guard let j = jobId, let rv = revision, let st = state, let tr = targetRef, let ti = title, let ls = links, let ac = actions else { return nil }
                return WireWork(jobId: j, revision: rv, state: st, targetRef: tr, title: ti, activity: activity, summary: summary, links: ls, requestId: requestId, actions: ac, noticeId: noticeId, resultCode: resultCode).toModel().map(LiveVoiceV2Payload.work)
            case "error", "closed":
                guard let c = code, let rec = recoverable else { return nil }
                return kind == "error" ? .error(code: c, recoverable: rec, retryAfterMs: retryAfterMs) : .closed(code: c, recoverable: rec, retryAfterMs: retryAfterMs)
            case "snapshot":
                guard let ts = throughSeq, let rA = activeSegments, rA.count <= 256, let rF = recentFinals, rF.count <= 256,
                      let rJ = jobs, rJ.count <= 256, let rG = generations, rG.count <= 256, let rN = notices, rN.count <= 256 else { return nil }
                let a = rA.compactMap { s in s.caption.toModel(requireText: true).map { LiveVoiceV2SnapshotSegment(firstSeq: s.firstSeq, caption: $0) } }
                let f = rF.compactMap { s in s.caption.toModel(requireText: true).map { LiveVoiceV2SnapshotSegment(firstSeq: s.firstSeq, caption: $0) } }
                let j = rJ.compactMap { $0.toModel() }
                let g = rG.compactMap { x in (validID(x.turnId) != nil && validID(x.outputGeneration) != nil) ? LiveVoiceV2GenerationState(turnID: x.turnId, outputGeneration: x.outputGeneration, cut: x.cut) : nil }
                let n = rN.compactMap { x in (validID(x.noticeId) != nil && validID(x.jobId) != nil && validNonBlank(x.text) != nil) ? LiveVoiceV2Notice(noticeID: x.noticeId, jobID: x.jobId, text: x.text) : nil }
                guard a.count == rA.count, f.count == rF.count, j.count == rJ.count, g.count == rG.count, n.count == rN.count else { return nil }
                return .snapshot(LiveVoiceV2Snapshot(throughSeq: ts, activeSegments: a, recentFinals: f, jobs: j, generations: g, notices: n))
            default: return nil
            }
        }
    }
    private struct WireServerFrame: Decodable { let v: UInt32, sessionId: String, epoch: String, seq: UInt32, scopeRevision: UInt32, payload: WirePayload }
}
