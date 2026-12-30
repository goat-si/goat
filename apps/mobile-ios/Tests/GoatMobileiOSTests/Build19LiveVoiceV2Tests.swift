#if canImport(AVFoundation)
import AVFoundation
#endif
import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 19 P0-C8 + P1-C10 regression tests for iOS Live Voice V2 real AVAudioEngine/PlayerNode,
/// downlink/uplink binary PCM routing, barge-in flush, interruption/recovery, and Thread Detail entry.
final class Build19LiveVoiceV2Tests: XCTestCase {

    // MARK: - P0-C8: Uplink Binary PCM Routing, Strict FIFO Queue, Backpressure & Error Recovery

    func testUplinkQueueEnforcesStrictFifoAndAccurateBackpressureDropCount() async {
        let queue = LiveVoiceUplinkQueue(capacity: 2)
        let c1 = Data([1, 0])
        let c2 = Data([2, 0])
        let c3 = Data([3, 0])

        XCTAssertFalse(queue.enqueue(c1))
        XCTAssertFalse(queue.enqueue(c2))
        XCTAssertTrue(queue.enqueue(c3), "3rd chunk into cap-2 queue must evict oldest chunk")
        XCTAssertEqual(queue.droppedCount, 1)

        let firstOut = await queue.next()
        let secondOut = await queue.next()
        XCTAssertEqual(firstOut, c2)
        XCTAssertEqual(secondOut, c3)
        queue.finish()
        let done = await queue.next()
        XCTAssertNil(done)
    }

    // MARK: - P0-C8: Interruption Recovery, Discovery Cancellation & Per-Env Capability Refresh

    @MainActor
    func testStartBestPcmSessionCancellationMidDiscoveryAndRetryRefreshesCapabilities() async throws {
        let client = Build19MockLiveVoiceClient()
        let audio = Build19MockLiveVoiceAudioManager()
        let controller = LiveVoiceV2SessionController(
            client: client,
            audioManager: audio,
            permissionAuthorizer: Build19StaticPermissionAuthorizer(status: .granted),
            reconnectDelayNanoseconds: 0
        )
        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Discovery Guard")

        // 1. Suspend capability discovery, then endSession() concurrently: mic must NEVER activate.
        client.suspendNextCapabilities = true
        let startTask = Task { @MainActor in
            await controller.startBestPcmSession(target: target)
        }
        await waitUntil { client.hasPendingCapabilitiesContinuation }
        XCTAssertEqual(controller.phase, .connecting, "Must enter .connecting before capability discovery awaits")

        await controller.endSession(reason: "user_cancelled_discovery")
        client.resumePendingCapabilities(with: .success(client.defaultCapabilities))
        await startTask.value

        XCTAssertEqual(controller.phase, .idle)
        XCTAssertEqual(audio.activateCount, 0, "Cancelled discovery must never activate microphone")

        // 2. Initial local_stt-only capabilities -> retryLastSession refreshes capabilities and upgrades to gemini_pcm.
        client.overrideTransports = [.localStt]
        await controller.startBestPcmSession(target: target)
        XCTAssertEqual(client.lastStartRequest?.media, .localStt(format: .pcm16, sampleRateHz: 16_000))

        client.overrideTransports = [.geminiPcm, .localStt]
        await controller.retryLastSession(fallbackTarget: target)
        XCTAssertEqual(
            client.lastStartRequest?.media,
            .geminiPcm(format: .pcm16, sampleRateHz: 16_000),
            "retryLastSession must refresh capabilities so newly configured BYOK providers are negotiated"
        )
        await controller.endSession()
    }

    // MARK: - Helpers

    @MainActor
    private func waitUntil(maxYields: Int = 96, condition: () -> Bool) async {
        for _ in 0..<maxYields {
            if condition() { return }
            await Task.yield()
        }
    }
}

// MARK: - Test Doubles

private struct Build19StaticPermissionAuthorizer: VoicePermissionAuthorizing {
    let status: VoicePermissionStatus
    func requestMicrophonePermission() async -> VoicePermissionStatus { status }
}

private final class Build19MockLiveVoiceSocket: LiveVoiceSocketChannel, @unchecked Sendable {
    private let lock = NSLock()
    private let pair: (stream: AsyncStream<LiveVoiceSocketEvent>, continuation: AsyncStream<LiveVoiceSocketEvent>.Continuation)
    private var _sentTexts: [String] = []
    private var _sentBinaries: [Data] = []
    private var _closed = false
    private var _failNextBinarySend = false

    var events: AsyncStream<LiveVoiceSocketEvent> { pair.stream }
    var sentTexts: [String] { lock.withLock { _sentTexts } }
    var sentBinaries: [Data] { lock.withLock { _sentBinaries } }
    var failNextBinarySend: Bool {
        get { lock.withLock { _failNextBinarySend } }
        set { lock.withLock { _failNextBinarySend = newValue } }
    }

    init() {
        var cont: AsyncStream<LiveVoiceSocketEvent>.Continuation!
        let stream = AsyncStream<LiveVoiceSocketEvent> { cont = $0 }
        self.pair = (stream, cont)
    }

    func emitText(_ raw: String) { pair.continuation.yield(.text(raw)) }
    func emitBinary(_ data: Data) { pair.continuation.yield(.binary(data)) }
    func emitClosed(code: UInt16 = 1006, reason: String = "drop") {
        pair.continuation.yield(.closed(code: code, reason: reason))
        pair.continuation.finish()
    }

    func sendText(_ text: String) async throws { lock.withLock { _sentTexts.append(text) } }
    func sendBinary(_ data: Data) async throws {
        let shouldFail = lock.withLock { () -> Bool in
            if _failNextBinarySend {
                _failNextBinarySend = false
                return true
            }
            _sentBinaries.append(data)
            return false
        }
        if shouldFail {
            throw LiveVoiceV2Error.transportUnavailable("Simulated binary write failure")
        }
    }
    func close(reason: String) async {
        let shouldFinish = lock.withLock { () -> Bool in
            guard !_closed else { return false }
            _closed = true
            return true
        }
        if shouldFinish { pair.continuation.finish() }
    }
}

private final class Build19MockLiveVoiceClient: GoatCoreLiveVoiceProviding, @unchecked Sendable {
    private let lock = NSLock()
    private var _latestSocket: Build19MockLiveVoiceSocket?
    private var _lastStartRequest: LiveVoiceV2StartRequest?
    private var _suspendNextCapabilities = false
    private var _pendingCapabilitiesContinuation: CheckedContinuation<LiveVoiceV2Capabilities, any Error>?
    private var _overrideTransports: [LiveVoiceV2Transport]?

    var latestSocket: Build19MockLiveVoiceSocket? { lock.withLock { _latestSocket } }
    var lastStartRequest: LiveVoiceV2StartRequest? { lock.withLock { _lastStartRequest } }
    var suspendNextCapabilities: Bool {
        get { lock.withLock { _suspendNextCapabilities } }
        set { lock.withLock { _suspendNextCapabilities = newValue } }
    }
    var hasPendingCapabilitiesContinuation: Bool { lock.withLock { _pendingCapabilitiesContinuation != nil } }
    var overrideTransports: [LiveVoiceV2Transport]? {
        get { lock.withLock { _overrideTransports } }
        set { lock.withLock { _overrideTransports = newValue } }
    }

    var defaultCapabilities: LiveVoiceV2Capabilities {
        let transports = lock.withLock { _overrideTransports } ?? [.geminiPcm, .xaiPcm, .localStt]
        return LiveVoiceV2Capabilities(
            features: LiveVoiceV2Features(canType: true, canSaveSummary: false, workScopes: [.thread], playbackFeedback: true, observations: [.thread]),
            transports: transports,
            providers: [.gemini, .xai, .local]
        )
    }

    func resumePendingCapabilities(with result: Result<LiveVoiceV2Capabilities, any Error>) {
        let cont = lock.withLock { () -> CheckedContinuation<LiveVoiceV2Capabilities, any Error>? in
            let c = _pendingCapabilitiesContinuation
            _pendingCapabilitiesContinuation = nil
            return c
        }
        cont?.resume(with: result)
    }

    func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        let shouldSuspend = lock.withLock { () -> Bool in
            if _suspendNextCapabilities {
                _suspendNextCapabilities = false
                return true
            }
            return false
        }
        if shouldSuspend {
            return try await withCheckedThrowingContinuation { cont in
                lock.withLock { _pendingCapabilitiesContinuation = cont }
            }
        }
        return defaultCapabilities
    }

    func createLiveVoiceV2Session(environmentID: String, request: LiveVoiceV2StartRequest) async throws -> LiveVoiceV2Started {
        lock.withLock { _lastStartRequest = request }
        let media: LiveVoiceV2Media
        switch request.media {
        case .geminiPcm: media = .geminiPcm(format: .pcm16, sampleRateHz: 24_000)
        case .xaiPcm: media = .xaiPcm(format: .pcm16, sampleRateHz: 24_000)
        case .localStt(_, let rate): media = .localStt(format: .pcm16, sampleRateHz: rate)
        case .codexWebrtc: media = .codexWebrtc(answer: "v=0")
        case .openaiWebrtc: media = .openaiWebrtc(answer: "v=0")
        }
        return LiveVoiceV2Started(
            sessionID: "b19-sess-1",
            epoch: "ep-1",
            scopeRevision: 1,
            acceptedFeatures: LiveVoiceV2Features(canType: true, canSaveSummary: false, workScopes: [.thread], playbackFeedback: true, observations: [.thread]),
            media: media,
            expiresAt: 1_800_000_000_000
        )
    }

    func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel {
        // Mirror PenLiveVoiceSocketChannel.waitUntilOpen(): fail immediately if invoked on a cancelled task.
        try Task.checkCancellation()
        let socket = Build19MockLiveVoiceSocket()
        lock.withLock { _latestSocket = socket }
        return socket
    }

    func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot {
        LiveVoiceCapabilitiesSnapshot(consumerOauthProxyingAllowed: false, modes: [], transports: [], activeSessionCount: 0, maxConcurrentSessions: 1)
    }
    func bargeInLiveVoiceSession(environmentID: String, sessionID: String, request: LiveVoiceBargeInRequest) async throws -> LiveVoiceBargeInResponse {
        LiveVoiceBargeInResponse(sessionID: sessionID, accepted: true, cancelledTurnID: 1, activeTurnID: 2, state: .interrupted)
    }
    func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws {}
    func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot {
        LiveVoiceByokConfigSnapshot(consumerOauthProxyingAllowed: false, providers: [], settings: LiveVoiceSettings())
    }
    func saveLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider, apiKey: String) async throws -> LiveVoiceByokConfigSnapshot {
        LiveVoiceByokConfigSnapshot(consumerOauthProxyingAllowed: false, providers: [], settings: LiveVoiceSettings())
    }
    func removeLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider) async throws -> LiveVoiceByokConfigSnapshot {
        LiveVoiceByokConfigSnapshot(consumerOauthProxyingAllowed: false, providers: [], settings: LiveVoiceSettings())
    }
    func updateLiveVoiceByokSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot {
        LiveVoiceByokConfigSnapshot(consumerOauthProxyingAllowed: false, providers: [], settings: settings)
    }
    func fetchLiveVoiceByokProviderVoices(environmentID: String, provider: LiveVoiceByokProvider) async throws -> [LiveVoiceVoiceOption] { [] }
    func synthesizeLiveVoiceByokTts(environmentID: String, request: LiveVoiceTtsRequest) async throws -> Data { Data() }
}

private final class Build19MockLiveVoiceAudioManager: LiveVoiceAudioSessionManaging, @unchecked Sendable {
    private let lock = NSLock()
    private var handler: (@Sendable (LiveVoiceAudioEvent) -> Void)?
    private var _enqueuedDownlink: [(data: Data, sampleRateHz: Int)] = []
    private var _activateCount = 0
    private var _pauseCount = 0
    private var _cutPlaybackCount = 0
    private var _teardownCount = 0
    private var _failNextActivation = false

    var enqueuedDownlink: [(data: Data, sampleRateHz: Int)] { lock.withLock { _enqueuedDownlink } }
    var activateCount: Int { lock.withLock { _activateCount } }
    var pauseCount: Int { lock.withLock { _pauseCount } }
    var cutPlaybackCount: Int { lock.withLock { _cutPlaybackCount } }
    var teardownCount: Int { lock.withLock { _teardownCount } }
    var failNextActivation: Bool {
        get { lock.withLock { _failNextActivation } }
        set { lock.withLock { _failNextActivation = newValue } }
    }

    func emit(_ event: LiveVoiceAudioEvent) {
        let cb = lock.withLock { handler }
        cb?(event)
    }

    func activateFullDuplex(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {
        let shouldFail = lock.withLock { () -> Bool in
            if _failNextActivation {
                _failNextActivation = false
                return true
            }
            _activateCount += 1
            handler = onEvent
            return false
        }
        if shouldFail {
            throw LiveVoiceV2Error.transportUnavailable("Simulated activation failure")
        }
    }
    func setMuted(_ muted: Bool) async {}
    func setSpeakerEnabled(_ enabled: Bool) async {}
    func enqueueDownlinkPcm16(_ data: Data, sampleRateHz: Int) async {
        lock.withLock { _enqueuedDownlink.append((data, sampleRateHz)) }
    }
    func cutAssistantPlayback() async {
        lock.withLock { _cutPlaybackCount += 1 }
    }
    func pauseForInterruption() async {
        lock.withLock { _pauseCount += 1 }
    }
    func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async {
        lock.withLock {
            _teardownCount += 1
            handler = nil
        }
    }
}
