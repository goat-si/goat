import Foundation

// MARK: - Live Voice v2 Wire Enums (`crates/goat2-contracts/src/live_voice_v2.rs`)

public enum LiveVoiceV2Transport: String, Codable, Sendable, Equatable, Hashable, CaseIterable {
    case codexWebrtc = "codex_webrtc", openaiWebrtc = "openai_webrtc", geminiPcm = "gemini_pcm", xaiPcm = "xai_pcm", localStt = "local_stt"
    /// The sound goes straight between the phone and the provider.
    public var isWebRTC: Bool { self == .codexWebrtc || self == .openaiWebrtc }
}
public enum LiveVoiceV2Provider: String, Codable, Sendable, Equatable, Hashable, CaseIterable { case codex, openai, gemini, xai, elevenlabs, local }
public enum LiveVoiceV2Scope: String, Codable, Sendable, Equatable, Hashable, CaseIterable { case thread, bot, project, host }
public enum LiveVoiceV2Observation: String, Codable, Sendable, Equatable, Hashable, CaseIterable { case screen, browser, thread }
public enum LiveVoiceV2Format: String, Codable, Sendable, Equatable, Hashable { case pcm16 }
public enum LiveVoiceV2Code: String, Codable, Sendable, Equatable, Hashable, CaseIterable {
    case micDenied = "mic_denied", micBusy = "mic_busy", hostOffline = "host_offline", transportUnavailable = "transport_unavailable"
    case revoked, limit, userEnd = "user_end", disconnected, startFailed = "start_failed", hostOutdated = "host_outdated"
    case notAllowed = "not_allowed", providerError = "provider_error", invalidFrame = "invalid_frame", scopeChanged = "scope_changed", overloaded
}
public enum LiveVoiceV2Role: String, Codable, Sendable, Equatable, Hashable { case user, assistant }
public enum LiveVoiceV2Op: String, Codable, Sendable, Equatable, Hashable { case append, replace, final, interrupt, discard }
public enum LiveVoiceV2InputPhase: String, Codable, Sendable, Equatable, Hashable { case listening, speech, muted }
public enum LiveVoiceV2OutputPhase: String, Codable, Sendable, Equatable, Hashable { case idle, thinking, playing, cut }
public enum LiveVoiceV2Activity: String, Codable, Sendable, Equatable, Hashable {
    case threadSearch = "thread_search", threadRead = "thread_read", threadSend = "thread_send", threadDispatch = "thread_dispatch"
    case mcpCall = "mcp_call", computerUse = "computer_use", browser, memory, notice, tool
}
public enum LiveVoiceV2WorkState: String, Codable, Sendable, Equatable, Hashable {
    case proposed, needsConfirmation = "needs_confirmation", accepted, running, needsInput = "needs_input"
    case succeeded, failed, declined, expired, cancelled, unknown
}
public enum LiveVoiceV2Action: String, Codable, Sendable, Equatable, Hashable { case approve, decline, open, preview, cancel, reply }
public enum LiveVoiceV2LinkKind: String, Codable, Sendable, Equatable, Hashable { case thread, job, preview }

// MARK: - Live Voice v2 Session & Frame Records

public struct LiveVoiceV2Features: Sendable, Equatable {
    public let canType: Bool
    public let canSaveSummary: Bool
    public let workScopes: [LiveVoiceV2Scope]
    public let playbackFeedback: Bool
    public let observations: [LiveVoiceV2Observation]

    public init(canType: Bool, canSaveSummary: Bool, workScopes: [LiveVoiceV2Scope], playbackFeedback: Bool, observations: [LiveVoiceV2Observation]) {
        self.canType = canType; self.canSaveSummary = canSaveSummary; self.workScopes = workScopes
        self.playbackFeedback = playbackFeedback; self.observations = observations
    }
}

public struct LiveVoiceV2Capabilities: Sendable, Equatable {
    public let features: LiveVoiceV2Features
    public let transports: [LiveVoiceV2Transport]
    public let providers: [LiveVoiceV2Provider]
    public let unavailableReason: LiveVoiceV2Code?

    public init(features: LiveVoiceV2Features, transports: [LiveVoiceV2Transport], providers: [LiveVoiceV2Provider], unavailableReason: LiveVoiceV2Code? = nil) {
        self.features = features; self.transports = transports; self.providers = providers; self.unavailableReason = unavailableReason
    }

    public var isUsable: Bool { unavailableReason == nil && !transports.isEmpty }
    /// Every connection this computer offers is WebRTC (ChatGPT sign-in or an OpenAI key).
    public var needsWebRTC: Bool { isUsable && transports.allSatisfy(\.isWebRTC) }
    public func supportsTransport(_ transport: LiveVoiceV2Transport) -> Bool { unavailableReason == nil && transports.contains(transport) }
}

public enum LiveVoiceV2Offer: Sendable, Equatable {
    case codexWebrtc(offer: String)
    case openaiWebrtc(offer: String)
    case geminiPcm(format: LiveVoiceV2Format, sampleRateHz: UInt32)
    case xaiPcm(format: LiveVoiceV2Format, sampleRateHz: UInt32)
    case localStt(format: LiveVoiceV2Format, sampleRateHz: UInt32)

    public var transport: LiveVoiceV2Transport {
        switch self {
        case .codexWebrtc: return .codexWebrtc; case .openaiWebrtc: return .openaiWebrtc
        case .geminiPcm: return .geminiPcm; case .xaiPcm: return .xaiPcm; case .localStt: return .localStt
        }
    }

    func toWireDictionary() -> [String: Any] {
        switch self {
        case .codexWebrtc(let offer): return ["kind": "codex_webrtc", "offer": offer]
        case .openaiWebrtc(let offer): return ["kind": "openai_webrtc", "offer": offer]
        case .geminiPcm(let f, let r): return ["kind": "gemini_pcm", "format": f.rawValue, "sampleRateHz": Int(r)]
        case .xaiPcm(let f, let r): return ["kind": "xai_pcm", "format": f.rawValue, "sampleRateHz": Int(r)]
        case .localStt(let f, let r): return ["kind": "local_stt", "format": f.rawValue, "sampleRateHz": Int(r)]
        }
    }
}

public enum LiveVoiceV2Media: Sendable, Equatable {
    case codexWebrtc(answer: String)
    case openaiWebrtc(answer: String)
    case geminiPcm(format: LiveVoiceV2Format, sampleRateHz: UInt32)
    case xaiPcm(format: LiveVoiceV2Format, sampleRateHz: UInt32)
    case localStt(format: LiveVoiceV2Format, sampleRateHz: UInt32)

    /// True when this session carries raw PCM16 binary audio over `/ws/speech/live/v2/{session_id}`.
    public var isPcmTransport: Bool {
        switch self {
        case .geminiPcm, .xaiPcm, .localStt: return true
        case .codexWebrtc, .openaiWebrtc: return false
        }
    }

    /// The SDP answer of a WebRTC connection, when it is the one that was asked for.
    func answer(for transport: LiveVoiceV2Transport) -> String? {
        switch (self, transport) {
        case (.codexWebrtc(let answer), .codexWebrtc), (.openaiWebrtc(let answer), .openaiWebrtc): return answer
        default: return nil
        }
    }

    /// Negotiated downlink PCM sample rate reported by the host, when applicable.
    public var pcmSampleRateHz: Int? {
        switch self {
        case .geminiPcm(_, let rate), .xaiPcm(_, let rate), .localStt(_, let rate):
            return Int(rate)
        case .codexWebrtc, .openaiWebrtc:
            return nil
        }
    }
}

public struct LiveVoiceV2StartRequest: Sendable, Equatable {
    public let targetRef: String
    public let media: LiveVoiceV2Offer
    public let model: String?
    public let voice: String?
    public let locale: String?

    public init(targetRef: String, media: LiveVoiceV2Offer, model: String? = nil, voice: String? = nil, locale: String? = nil) {
        self.targetRef = targetRef; self.media = media; self.model = model; self.voice = voice; self.locale = locale
    }
}

public struct LiveVoiceV2Started: Sendable, Equatable {
    public let sessionID: String
    public let epoch: String
    public let scopeRevision: UInt32
    public let acceptedFeatures: LiveVoiceV2Features
    public let media: LiveVoiceV2Media
    public let expiresAt: UInt64

    public init(sessionID: String, epoch: String, scopeRevision: UInt32, acceptedFeatures: LiveVoiceV2Features, media: LiveVoiceV2Media, expiresAt: UInt64) {
        self.sessionID = sessionID; self.epoch = epoch; self.scopeRevision = scopeRevision
        self.acceptedFeatures = acceptedFeatures; self.media = media; self.expiresAt = expiresAt
    }

    public var binding: LiveVoiceV2Binding { LiveVoiceV2Binding(sessionID: sessionID, epoch: epoch, scopeRevision: scopeRevision) }
}

public struct LiveVoiceV2Binding: Sendable, Equatable {
    public let sessionID: String
    public let epoch: String
    public var scopeRevision: UInt32
    public init(sessionID: String, epoch: String, scopeRevision: UInt32) { self.sessionID = sessionID; self.epoch = epoch; self.scopeRevision = scopeRevision }
}

public struct LiveVoiceV2Caption: Sendable, Equatable {
    public let turnID: String
    public let outputGeneration: String?
    public let role: LiveVoiceV2Role
    public let segmentID: String
    public let utteranceID: String
    public let rev: UInt32
    public let op: LiveVoiceV2Op
    public let text: String?
    public let reason: String?
    public let heardMs: UInt32?
    public let heardChars: UInt32?
    public let clientEventID: String?

    public init(
        turnID: String, outputGeneration: String? = nil, role: LiveVoiceV2Role, segmentID: String, utteranceID: String,
        rev: UInt32, op: LiveVoiceV2Op, text: String? = nil, reason: String? = nil,
        heardMs: UInt32? = nil, heardChars: UInt32? = nil, clientEventID: String? = nil
    ) {
        self.turnID = turnID; self.outputGeneration = outputGeneration; self.role = role; self.segmentID = segmentID
        self.utteranceID = utteranceID; self.rev = rev; self.op = op; self.text = text; self.reason = reason
        self.heardMs = heardMs; self.heardChars = heardChars; self.clientEventID = clientEventID
    }
}

public struct LiveVoiceV2Phase: Sendable, Equatable {
    public let turnID: String
    public let outputGeneration: String?
    public let input: LiveVoiceV2InputPhase
    public let output: LiveVoiceV2OutputPhase
    public let reason: String?

    public init(turnID: String, outputGeneration: String? = nil, input: LiveVoiceV2InputPhase, output: LiveVoiceV2OutputPhase, reason: String? = nil) {
        self.turnID = turnID; self.outputGeneration = outputGeneration; self.input = input; self.output = output; self.reason = reason
    }
}

public struct LiveVoiceV2Link: Sendable, Equatable {
    public let kind: LiveVoiceV2LinkKind
    public let targetRef: String
    public let label: String
    public init(kind: LiveVoiceV2LinkKind, targetRef: String, label: String) { self.kind = kind; self.targetRef = targetRef; self.label = label }
}

public struct LiveVoiceV2Work: Sendable, Equatable, Identifiable {
    public var id: String { jobID }
    public let jobID: String
    public let revision: UInt32
    public let state: LiveVoiceV2WorkState
    public let targetRef: String
    public let title: String
    public let activity: LiveVoiceV2Activity?
    public let summary: String?
    public let links: [LiveVoiceV2Link]
    public let requestID: String?
    public let actions: [LiveVoiceV2Action]
    public let noticeID: String?
    public let resultCode: String?

    public init(
        jobID: String, revision: UInt32, state: LiveVoiceV2WorkState, targetRef: String, title: String,
        activity: LiveVoiceV2Activity? = nil, summary: String? = nil, links: [LiveVoiceV2Link] = [],
        requestID: String? = nil, actions: [LiveVoiceV2Action] = [], noticeID: String? = nil, resultCode: String? = nil
    ) {
        self.jobID = jobID; self.revision = revision; self.state = state; self.targetRef = targetRef; self.title = title
        self.activity = activity; self.summary = summary; self.links = links; self.requestID = requestID
        self.actions = actions; self.noticeID = noticeID; self.resultCode = resultCode
    }
}

public struct LiveVoiceV2SnapshotSegment: Sendable, Equatable {
    public let firstSeq: UInt32
    public let caption: LiveVoiceV2Caption
    public init(firstSeq: UInt32, caption: LiveVoiceV2Caption) { self.firstSeq = firstSeq; self.caption = caption }
}

public struct LiveVoiceV2GenerationState: Sendable, Equatable {
    public let turnID: String
    public let outputGeneration: String
    public let cut: Bool
    public init(turnID: String, outputGeneration: String, cut: Bool) { self.turnID = turnID; self.outputGeneration = outputGeneration; self.cut = cut }
}

public struct LiveVoiceV2Notice: Sendable, Equatable {
    public let noticeID: String
    public let jobID: String
    public let text: String
    public init(noticeID: String, jobID: String, text: String) { self.noticeID = noticeID; self.jobID = jobID; self.text = text }
}

public struct LiveVoiceV2Snapshot: Sendable, Equatable {
    public let throughSeq: UInt32
    public let activeSegments: [LiveVoiceV2SnapshotSegment]
    public let recentFinals: [LiveVoiceV2SnapshotSegment]
    public let jobs: [LiveVoiceV2Work]
    public let generations: [LiveVoiceV2GenerationState]
    public let notices: [LiveVoiceV2Notice]

    public init(throughSeq: UInt32, activeSegments: [LiveVoiceV2SnapshotSegment], recentFinals: [LiveVoiceV2SnapshotSegment], jobs: [LiveVoiceV2Work], generations: [LiveVoiceV2GenerationState], notices: [LiveVoiceV2Notice]) {
        self.throughSeq = throughSeq; self.activeSegments = activeSegments; self.recentFinals = recentFinals
        self.jobs = jobs; self.generations = generations; self.notices = notices
    }
}

public enum LiveVoiceV2Payload: Sendable, Equatable {
    case caption(LiveVoiceV2Caption), phase(LiveVoiceV2Phase), work(LiveVoiceV2Work), snapshot(LiveVoiceV2Snapshot)
    case error(code: LiveVoiceV2Code, recoverable: Bool, retryAfterMs: UInt32?)
    case closed(code: LiveVoiceV2Code, recoverable: Bool, retryAfterMs: UInt32?)
}

public struct LiveVoiceV2ServerFrame: Sendable, Equatable {
    public let version: UInt8
    public let sessionID: String
    public let epoch: String
    public let seq: UInt32
    public let scopeRevision: UInt32
    public let payload: LiveVoiceV2Payload

    public init(version: UInt8 = 2, sessionID: String, epoch: String, seq: UInt32, scopeRevision: UInt32, payload: LiveVoiceV2Payload) {
        self.version = version; self.sessionID = sessionID; self.epoch = epoch; self.seq = seq; self.scopeRevision = scopeRevision; self.payload = payload
    }
}

public enum LiveVoiceV2ClientControl: Sendable, Equatable {
    case typedInput(text: String)
    case saveSummary(targetRef: String, summary: String)
    case interrupt(outputGeneration: String)
    case selectScope(targetRef: String)
    case propose(targetRef: String, goal: String)
    case decide(requestID: String, approve: Bool)
    case cancelJob(jobID: String)
    case playback(outputGeneration: String, heardMs: UInt32)
    case resync(afterSeq: UInt32)
    case stop
    case providerEvent(LiveVoiceV2ProviderEvent)

    var wireKind: String {
        switch self {
        case .typedInput: return "typed_input"; case .saveSummary: return "save_summary"; case .interrupt: return "interrupt"
        case .selectScope: return "select_scope"; case .propose: return "propose"; case .decide: return "decide"
        case .cancelJob: return "cancel_job"; case .playback: return "playback"; case .resync: return "resync"; case .stop: return "stop"
        case .providerEvent: return "provider_event"
        }
    }

    var wireArgs: [String: Any] {
        switch self {
        case .typedInput(let text): return ["text": text]
        case .saveSummary(let targetRef, let summary): return ["targetRef": targetRef, "summary": summary]
        case .interrupt(let outputGeneration): return ["outputGeneration": outputGeneration]
        case .selectScope(let targetRef): return ["targetRef": targetRef]
        case .propose(let targetRef, let goal): return ["targetRef": targetRef, "goal": goal]
        case .decide(let requestID, let approve): return ["requestId": requestID, "approve": approve]
        case .cancelJob(let jobID): return ["jobId": jobID]
        case .playback(let outputGeneration, let heardMs): return ["outputGeneration": outputGeneration, "heardMs": Int(heardMs)]
        case .resync(let afterSeq): return ["afterSeq": Int(afterSeq)]
        case .stop: return [:]
        case .providerEvent(let event): return event.wireArgs
        }
    }
}

// MARK: - Session State Machine & Presentation Models

public enum LiveVoiceV2SessionPhase: String, Sendable, Equatable, Hashable, CaseIterable {
    case idle, connecting, listening, thinking, speaking, reconnecting, error

    public var displayLabel: String {
        switch self {
        case .idle: return "Ready"; case .connecting: return "Connecting"; case .listening: return "Listening"
        case .thinking: return "Thinking"; case .speaking: return "Speaking"; case .reconnecting: return "Reconnecting"
        case .error: return "Call interrupted"
        }
    }

    public var isActiveSession: Bool {
        switch self {
        case .connecting, .listening, .thinking, .speaking, .reconnecting: return true
        case .idle, .error: return false
        }
    }
}

public enum LiveVoiceErrorCause: String, Sendable, Equatable, Hashable {
    case micDenied = "mic_denied", micBusy = "mic_busy", hostOffline = "host_offline", disconnected, limit
    case hostOutdated = "host_outdated", notAllowed = "not_allowed", setupNeeded = "setup_needed", startFailed = "start_failed"
    case connectionUnsupported = "connection_unsupported"

    public enum RecoveryAction: String, Sendable, Equatable { case retry, reconnect, openSettings, configureProvider, close }

    public var userMessage: String {
        switch self {
        case .micDenied: return "Microphone access is off."
        case .micBusy: return "The microphone is in use somewhere else."
        case .hostOffline: return "Can't reach this computer."
        case .disconnected: return "The call dropped. Your conversation is still here."
        case .limit: return "The call reached its time limit and ended."
        case .hostOutdated: return "That computer needs a GOAT update to use Live Voice."
        case .notAllowed: return "This device isn't allowed to use voice on that computer."
        case .setupNeeded: return "No Live Voice provider is configured on this computer. Add an API key (ElevenLabs, OpenAI, Gemini, or Grok) or install a local speech model."
        case .startFailed: return "Couldn't start the live voice session."
        case .connectionUnsupported: return BotL10n.callNeedsOtherProvider(Locale(identifier: "en"))
        }
    }

    public var recoveryAction: RecoveryAction {
        switch self {
        case .micDenied: return .openSettings
        case .micBusy, .hostOffline, .limit, .startFailed: return .retry
        case .disconnected: return .reconnect
        case .setupNeeded, .connectionUnsupported: return .configureProvider
        case .hostOutdated, .notAllowed: return .close
        }
    }

    public static func fromV2Code(_ code: LiveVoiceV2Code) -> LiveVoiceErrorCause? {
        switch code {
        case .userEnd: return nil; case .micDenied: return .micDenied; case .micBusy: return .micBusy
        case .hostOffline: return .hostOffline; case .disconnected, .scopeChanged: return .disconnected
        case .limit: return .limit; case .hostOutdated: return .hostOutdated
        case .notAllowed, .revoked: return .notAllowed; case .transportUnavailable: return .setupNeeded
        case .startFailed, .providerError, .invalidFrame, .overloaded: return .startFailed
        }
    }
}

public struct LiveVoiceV2Target: Sendable, Equatable {
    public let environmentID: String
    public let threadID: String
    public let botID: String?
    public let title: String

    public init(environmentID: String, threadID: String, botID: String? = nil, title: String = "Live Voice") {
        self.environmentID = environmentID; self.threadID = threadID; self.botID = botID; self.title = title
    }

    /// The title on screen. A thread without a title has the name of the feature, in the person's language.
    func shownTitle(_ locale: Locale) -> String { title == "Live Voice" ? LiveVoiceL10n(locale)(title) : title }

    public var targetRef: String? { LiveVoiceV2TargetRefBuilder.build(threadID: threadID, botID: botID) }
}

public struct LiveVoiceTranscriptSegment: Sendable, Equatable, Identifiable {
    public let id: String
    public let utteranceID: String
    public let turnID: String
    public let role: LiveVoiceV2Role
    public var text: String
    public var isFinal: Bool
    public var isInterrupted: Bool
    public var outputGeneration: String?
    public var rev: UInt32

    public init(
        id: String, utteranceID: String, turnID: String, role: LiveVoiceV2Role, text: String,
        isFinal: Bool, isInterrupted: Bool = false, outputGeneration: String? = nil, rev: UInt32 = 0
    ) {
        self.id = id; self.utteranceID = utteranceID; self.turnID = turnID; self.role = role; self.text = text
        self.isFinal = isFinal; self.isInterrupted = isInterrupted; self.outputGeneration = outputGeneration; self.rev = rev
    }
}

public enum LiveVoiceV2Error: Error, Sendable, Equatable, LocalizedError {
    case invalidTargetRef, invalidSessionID, invalidPayload(String), unsafeAuthPolicy
    case environmentOffline, permissionDenied(String), serverError(code: String, message: String), transportUnavailable(String)

    public var errorDescription: String? {
        switch self {
        case .invalidTargetRef: return "Invalid live voice target."
        case .invalidSessionID: return "Invalid live voice session identifier."
        case .invalidPayload(let detail): return detail
        case .unsafeAuthPolicy: return GoatL10n.sourceText("Host returned an unsafe voice authentication policy.")
        case .environmentOffline: return GoatL10n.sourceText("Connect to the selected computer first.")
        case .permissionDenied(let detail): return detail
        case .serverError(_, let message): return message
        case .transportUnavailable(let detail): return detail
        }
    }
}

public enum LiveVoiceV2TargetRefBuilder {
    public static let maxScalarCount = 256
    private static func isValidPart(_ v: String) -> Bool {
        !v.isEmpty && v.trimmingCharacters(in: .whitespacesAndNewlines) == v && !v.contains(":")
    }
    public static func build(threadID: String, botID: String? = nil) -> String? {
        let ref: String
        if let botID {
            guard isValidPart(botID) else { return nil }
            if threadID.isEmpty { ref = "bot:\(botID)" }
            else { guard isValidPart(threadID) else { return nil }; ref = "bot:\(botID):thread:\(threadID)" }
        } else {
            guard isValidPart(threadID) else { return nil }
            ref = "thread:\(threadID)"
        }
        return ref.unicodeScalars.count <= maxScalarCount ? ref : nil
    }
}

public enum LiveVoiceSocketEvent: Sendable, Equatable {
    case opened, text(String), binary(Data), closed(code: UInt16, reason: String)
}

public protocol LiveVoiceSocketChannel: AnyObject, Sendable {
    var events: AsyncStream<LiveVoiceSocketEvent> { get }
    func sendText(_ text: String) async throws
    func sendBinary(_ data: Data) async throws
    func close(reason: String) async
}

/// Clean transport factory seam so post-R-19D Rust FFI binary WebSocket channels drop in
/// without altering `LiveVoiceV2SessionController`.
public protocol LiveVoiceSocketChannelFactory: Sendable {
    func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel
}

public protocol GoatCoreLiveVoiceProviding: Sendable {
    func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities
    func createLiveVoiceV2Session(environmentID: String, request: LiveVoiceV2StartRequest) async throws -> LiveVoiceV2Started
    func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel
    func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot
    func bargeInLiveVoiceSession(environmentID: String, sessionID: String, request: LiveVoiceBargeInRequest) async throws -> LiveVoiceBargeInResponse
    func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws
    func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot
    func saveLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider, apiKey: String) async throws -> LiveVoiceByokConfigSnapshot
    func removeLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider) async throws -> LiveVoiceByokConfigSnapshot
    func updateLiveVoiceByokSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot
    func fetchLiveVoiceByokProviderVoices(environmentID: String, provider: LiveVoiceByokProvider) async throws -> [LiveVoiceVoiceOption]
    func synthesizeLiveVoiceByokTts(environmentID: String, request: LiveVoiceTtsRequest) async throws -> Data
}
