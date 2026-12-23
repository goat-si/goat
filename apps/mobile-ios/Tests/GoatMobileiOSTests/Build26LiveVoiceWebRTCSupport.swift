import Foundation
@testable import GoatMobileiOSCore

/// A computer for the Build 26 voice tests. It offers the given connections and records what the phone asks of it.
final class Build26VoiceComputer: GoatCoreLiveVoiceProviding, @unchecked Sendable {
    let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-a", title: "Fix audio")
    let transports: Build24Box<[LiveVoiceV2Transport]>
    let requests = Build24Box<[LiveVoiceV2StartRequest]>([])
    let sockets = Build24Box<[Build26VoiceSocket]>([])
    let savedSettings = Build24Box<[LiveVoiceSettings]>([])
    let hostSettings = LiveVoiceSettings(
        hearingProvider: .local, speakingProvider: .auto, voices: ["openai": "marin"], models: ["gemini": "kept-model"]
    )
    private let rest = ThreadUnattachedLiveVoiceProvider()
    private let features = LiveVoiceV2Features(
        canType: true, canSaveSummary: false, workScopes: [.thread], playbackFeedback: false, observations: [.thread]
    )

    init(_ transports: [LiveVoiceV2Transport]) { self.transports = Build24Box(transports) }

    func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        LiveVoiceV2Capabilities(features: features, transports: transports.value, providers: [])
    }
    func createLiveVoiceV2Session(environmentID: String, request: LiveVoiceV2StartRequest) async throws -> LiveVoiceV2Started {
        requests.value.append(request)
        let media: LiveVoiceV2Media = switch request.media {
        case .codexWebrtc: .codexWebrtc(answer: "v=0 answer \(requests.value.count)")
        case .openaiWebrtc: .openaiWebrtc(answer: "v=0 answer \(requests.value.count)")
        case .geminiPcm: .geminiPcm(format: .pcm16, sampleRateHz: 24_000)
        case .xaiPcm: .xaiPcm(format: .pcm16, sampleRateHz: 24_000)
        case .localStt: .localStt(format: .pcm16, sampleRateHz: 16_000)
        }
        return LiveVoiceV2Started(
            sessionID: "s\(requests.value.count)", epoch: "e", scopeRevision: 1, acceptedFeatures: features,
            media: media, expiresAt: 1_900_000_000_000
        )
    }
    func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel {
        let socket = Build26VoiceSocket(sessionID: sessionID)
        sockets.value.append(socket)
        return socket
    }
    func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot {
        try await rest.fetchLiveVoiceCapabilities(environmentID: environmentID)
    }
    func bargeInLiveVoiceSession(
        environmentID: String, sessionID: String, request: LiveVoiceBargeInRequest
    ) async throws -> LiveVoiceBargeInResponse {
        try await rest.bargeInLiveVoiceSession(environmentID: environmentID, sessionID: sessionID, request: request)
    }
    func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws {}
    func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot { snapshot(hostSettings) }
    func saveLiveVoiceByokProviderKey(
        environmentID: String, provider: LiveVoiceByokProvider, apiKey: String
    ) async throws -> LiveVoiceByokConfigSnapshot { snapshot(hostSettings) }
    func removeLiveVoiceByokProviderKey(
        environmentID: String, provider: LiveVoiceByokProvider
    ) async throws -> LiveVoiceByokConfigSnapshot { snapshot(hostSettings) }
    func updateLiveVoiceByokSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot {
        savedSettings.value.append(settings)
        return snapshot(settings)
    }
    func fetchLiveVoiceByokProviderVoices(
        environmentID: String, provider: LiveVoiceByokProvider
    ) async throws -> [LiveVoiceVoiceOption] { [] }
    func synthesizeLiveVoiceByokTts(environmentID: String, request: LiveVoiceTtsRequest) async throws -> Data { Data() }

    private func snapshot(_ settings: LiveVoiceSettings) -> LiveVoiceByokConfigSnapshot {
        LiveVoiceByokConfigSnapshot(consumerOauthProxyingAllowed: false, providers: [], settings: settings)
    }
}

final class Build26VoiceSocket: LiveVoiceSocketChannel, Sendable {
    let sessionID: String
    let sent = Build24Box<[String]>([])
    let closes = Build24Box<[String]>([])
    private let pair = AsyncStream<LiveVoiceSocketEvent>.makeStream()

    init(sessionID: String) { self.sessionID = sessionID }

    var events: AsyncStream<LiveVoiceSocketEvent> { pair.stream }
    func sendText(_ text: String) async throws { sent.value.append(text) }
    func sendBinary(_ data: Data) async throws {}
    func close(reason: String) async { closes.value.append(reason); pair.continuation.finish() }

    func drop() { pair.continuation.yield(.closed(code: 1006, reason: "drop")) }
    func frame(_ seq: Int, _ payload: String) {
        pair.continuation.yield(.text(
            #"{"v":2,"sessionId":"\#(sessionID)","epoch":"e","seq":\#(seq),"scopeRevision":1,"payload":\#(payload)}"#
        ))
    }
    func controls(_ kind: String) -> [String] { sent.value.filter { $0.contains(#""kind":"\#(kind)""#) } }
}

struct Build26Microphone: VoicePermissionAuthorizing {
    func requestMicrophonePermission() async -> VoicePermissionStatus { .granted }
}

/// The phone's audio, without hardware.
final class Build26VoiceAudio: LiveVoiceAudioSessionManaging, Sendable {
    let activations = Build24Box(0)
    let teardowns = Build24Box(0)
    let muted = Build24Box<[Bool]>([])
    func activateFullDuplex(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {
        activations.value += 1
    }
    func setMuted(_ next: Bool) async { muted.value.append(next) }
    func setSpeakerEnabled(_ enabled: Bool) async {}
    func cutAssistantPlayback() async {}
    func pauseForInterruption() async {}
    func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async { teardowns.value += 1 }
}
