import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 22 lane I12: a Live Voice call and a dictation outlive the thread that started them.
final class Build22LiveVoicePersistenceTests: XCTestCase {
    private let threadA = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-a", title: "Fix audio")
    private let threadB = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-b", title: "Write docs")

    // MARK: - P1-06: the call survives leaving its thread

    @MainActor
    func testOpeningLiveVoiceFromAnotherThreadReturnsToTheRunningCall() async throws {
        let rig = VoiceRig()
        let store = rig.makeStore()
        store.openOrResume(target: threadA, computerName: "Mac Studio", client: rig.client)
        await rig.waitUntil { store.controller?.phase == .listening }
        let running = try XCTUnwrap(store.controller)
        store.minimize()

        store.openOrResume(target: threadB, computerName: "Mac Studio", client: rig.client)
        await rig.waitUntil { rig.audio.teardownCount > 0 }

        XCTAssertTrue(store.controller === running, "RN openLiveCall expands the running call and never replaces it")
        XCTAssertEqual(store.activeTarget, threadA)
        XCTAssertEqual(rig.audio.teardownCount, 0)
        XCTAssertTrue(store.isExpanded)
        await store.endAndDismiss()
    }

    // MARK: - P2-23: typed replies

    @MainActor
    func testTypedReplyReportsAFailedSendSoTheTextIsKept() async throws {
        let rig = VoiceRig()
        let controller = rig.makeController()
        await controller.startSession(target: threadA, offer: .localStt(format: .pcm16, sampleRateHz: 16_000))
        let socket = try XCTUnwrap(rig.client.latestSocket)

        let sent = await controller.sendTypedInput("  run the tests  ")
        XCTAssertTrue(sent)
        XCTAssertTrue(socket.sentTexts.contains { $0.contains(#""kind":"typed_input""#) && $0.contains(#""text":"run the tests""#) })

        socket.failsTextSends = true
        let failed = await controller.sendTypedInput("are you there")
        XCTAssertFalse(failed, "A reply the socket refused must not be reported as sent")
        XCTAssertEqual(controller.phase, .listening, "A failed reply does not hang up")
        await controller.endSession()
    }
}

// MARK: - Test doubles

@MainActor
private final class VoiceRig {
    let client = RigVoiceClient()
    let audio = RigAudioManager()

    func makeStore() -> ThreadLiveVoiceSessionStore {
        let audio = audio
        return ThreadLiveVoiceSessionStore(audioManagerFactory: { audio }, permissionAuthorizer: RigPermission())
    }

    func makeController() -> LiveVoiceV2SessionController {
        LiveVoiceV2SessionController(client: client, audioManager: audio, permissionAuthorizer: RigPermission(), reconnectDelayNanoseconds: 0)
    }

    func waitUntil(_ condition: () -> Bool) async {
        for _ in 0..<256 {
            if condition() { return }
            await Task.yield()
        }
    }
}

private struct RigPermission: VoicePermissionAuthorizing {
    func requestMicrophonePermission() async -> VoicePermissionStatus { .granted }
}

private final class RigSocket: LiveVoiceSocketChannel, @unchecked Sendable {
    private let lock = NSLock()
    private var texts: [String] = []
    private var failsText = false
    private let pair = AsyncStream<LiveVoiceSocketEvent>.makeStream()

    var events: AsyncStream<LiveVoiceSocketEvent> { pair.stream }
    var sentTexts: [String] { lock.withLock { texts } }
    var failsTextSends: Bool {
        get { lock.withLock { failsText } }
        set { lock.withLock { failsText = newValue } }
    }

    func emit(seq: Int, payload: String) {
        pair.continuation.yield(.text(#"{"v":2,"sessionId":"i12-sess","epoch":"ep-1","seq":\#(seq),"scopeRevision":1,"payload":\#(payload)}"#))
    }

    func sendText(_ text: String) async throws {
        try lock.withLock {
            if failsText { throw LiveVoiceV2Error.transportUnavailable("refused") }
            texts.append(text)
        }
    }
    func sendBinary(_ data: Data) async throws {}
    func close(reason: String) async { pair.continuation.finish() }
}

private final class RigVoiceClient: GoatCoreLiveVoiceProviding, @unchecked Sendable {
    private let lock = NSLock()
    private var socket: RigSocket?
    private let unattached = ThreadUnattachedLiveVoiceProvider()
    private let features = LiveVoiceV2Features(canType: true, canSaveSummary: false, workScopes: [.thread], playbackFeedback: false, observations: [.thread])

    var latestSocket: RigSocket? { lock.withLock { socket } }

    func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        LiveVoiceV2Capabilities(features: features, transports: [.localStt], providers: [.local])
    }
    func createLiveVoiceV2Session(environmentID: String, request: LiveVoiceV2StartRequest) async throws -> LiveVoiceV2Started {
        LiveVoiceV2Started(
            sessionID: "i12-sess", epoch: "ep-1", scopeRevision: 1, acceptedFeatures: features,
            media: .localStt(format: .pcm16, sampleRateHz: 16_000), expiresAt: 1_900_000_000_000
        )
    }
    func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel {
        let next = RigSocket()
        lock.withLock { socket = next }
        return next
    }
    func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot { try await unattached.fetchLiveVoiceCapabilities(environmentID: environmentID) }
    func bargeInLiveVoiceSession(environmentID: String, sessionID: String, request: LiveVoiceBargeInRequest) async throws -> LiveVoiceBargeInResponse { try await unattached.bargeInLiveVoiceSession(environmentID: environmentID, sessionID: sessionID, request: request) }
    func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws {}
    func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot { try await unattached.fetchLiveVoiceByokProviders(environmentID: environmentID) }
    func saveLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider, apiKey: String) async throws -> LiveVoiceByokConfigSnapshot { try await unattached.saveLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider, apiKey: apiKey) }
    func removeLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider) async throws -> LiveVoiceByokConfigSnapshot { try await unattached.removeLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider) }
    func updateLiveVoiceByokSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot { try await unattached.updateLiveVoiceByokSettings(environmentID: environmentID, settings: settings) }
    func fetchLiveVoiceByokProviderVoices(environmentID: String, provider: LiveVoiceByokProvider) async throws -> [LiveVoiceVoiceOption] { [] }
    func synthesizeLiveVoiceByokTts(environmentID: String, request: LiveVoiceTtsRequest) async throws -> Data { Data() }
}

private final class RigAudioManager: LiveVoiceAudioSessionManaging, @unchecked Sendable {
    private let lock = NSLock()
    private var teardowns = 0
    private var speaker: [Bool] = []

    var teardownCount: Int { lock.withLock { teardowns } }
    var speakerRoutes: [Bool] { lock.withLock { speaker } }

    func activateFullDuplex(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {}
    func setMuted(_ muted: Bool) async {}
    func setSpeakerEnabled(_ enabled: Bool) async { lock.withLock { speaker.append(enabled) } }
    func enqueueDownlinkPcm16(_ data: Data, sampleRateHz: Int) async {}
    func cutAssistantPlayback() async {}
    func pauseForInterruption() async {}
    func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async { lock.withLock { teardowns += 1 } }
}
