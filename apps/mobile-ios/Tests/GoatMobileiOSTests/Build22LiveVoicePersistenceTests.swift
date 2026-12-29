import Foundation
import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif
@testable import GoatMobileiOSCore

/// Build 22 lane I12: a Live Voice call and a dictation outlive the thread that started them.
final class Build22LiveVoicePersistenceTests: XCTestCase {
    private let threadA = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-a", title: "Fix audio")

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

    // MARK: - P1-06: pill, presenter and metadata

    @MainActor
    func testOpenThreadShrinksTheCallToItsPillAndKeepsItRunning() async throws {
        let rig = VoiceRig()
        let store = rig.makeStore()
        let host = UUID()
        store.openOrResume(target: threadA, computerName: nil, client: rig.client, presenterID: host)
        XCTAssertFalse(store.isConnected)
        await rig.waitUntil { store.isConnected }
        let running = try XCTUnwrap(store.controller)
        XCTAssertTrue(store.isPresentingCall(from: host))

        var opened: GoatThreadRef?
        store.openThread("thr-b") { opened = $0 }

        XCTAssertEqual(opened, GoatThreadRef(environmentId: "env-1", threadId: "thr-b"))
        XCTAssertTrue(store.showsMinimizedPill)
        XCTAssertFalse(store.isPresentingCall(from: host))
        XCTAssertTrue(store.controller === running)
        XCTAssertEqual(rig.audio.teardownCount, 0)
        XCTAssertEqual(store.threadID, "thr-a")
        XCTAssertEqual(store.threadTitle, "Fix audio")
        XCTAssertEqual(store.machineID, "env-1")

        await running.setMuted(true)
        XCTAssertTrue(store.isMuted)
        XCTAssertEqual(LiveCallPillView.statusText(running), "Muted")
        let socket = try XCTUnwrap(rig.client.latestSocket)
        socket.emit(seq: 1, payload: #"{"kind":"phase","turnId":"t","outputGeneration":"g","input":"listening","output":"playing"}"#)
        await rig.waitUntil { store.isSpeaking }
        XCTAssertTrue(store.isSpeaking)

        store.expand()
        XCTAssertTrue(store.isPresentingCall(from: host))
        await store.endAndDismiss()
        XCTAssertEqual(rig.audio.teardownCount, 1)
        XCTAssertFalse(store.showsMinimizedPill)
    }

    #if os(macOS)

    /// A drag that starts on End used to hang up.
    @MainActor
    func testDraggingThePillByItsEndButtonNeverHangsUp() async throws {
        let rig = VoiceRig()
        let store = rig.makeStore()
        let model = SwitchingModel()
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 390, height: 700), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(
            rootView: SwitchingComposer(model: model, store: store).frame(width: 390, height: 700)
                .liveVoiceOverlayMount(store: store, dictation: GlobalVoiceInputStore())
        )
        window.orderFrontRegardless()
        defer { window.close() }
        await rig.settle { model.hostID != nil }
        store.openOrResume(target: threadA, computerName: nil, client: rig.client, presenterID: try XCTUnwrap(model.hostID))
        await rig.waitUntil { store.isConnected }
        store.minimize()
        await rig.settle { false }

        // The pill is 340pt wide, centred, 52pt below the top; End is its last 44pt.
        let end = CGPoint(x: 195 + 170 - 4 - 22, y: 700 - 52 - 26)
        func send(_ type: NSEvent.EventType, _ point: CGPoint) throws {
            window.sendEvent(try XCTUnwrap(NSEvent.mouseEvent(
                with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1
            )))
        }
        try send(.leftMouseDown, end)
        for step in 1...10 { try send(.leftMouseDragged, CGPoint(x: end.x, y: end.y - CGFloat(step) * 2)) }
        try send(.leftMouseUp, CGPoint(x: end.x, y: end.y - 20))
        await rig.settle { !store.isSessionActive }
        XCTAssertTrue(store.isSessionActive, "Dragging the pill must not end the call")

        try send(.leftMouseDown, end)
        try send(.leftMouseUp, end)
        await rig.settle { !store.isSessionActive }
        XCTAssertFalse(store.isSessionActive, "A plain click on End ends it, so the drag above did start on End")
    }

    @MainActor
    func testWithoutARootMountSwitchingThreadsEndsTheCall() async throws {
        let rig = VoiceRig()
        let store = rig.makeStore()
        let model = SwitchingModel()
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 390, height: 700), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: SwitchingComposer(model: model, store: store))
        window.contentView?.layoutSubtreeIfNeeded()
        defer { window.close() }
        await rig.settle { model.renderedThreadID != nil }
        store.openOrResume(target: threadA, computerName: nil, client: rig.client, presenterID: UUID())
        await rig.waitUntil { store.isConnected }
        model.threadID = "thr-b"
        await rig.settle { !store.isSessionActive }
        XCTAssertFalse(store.isSessionActive, "No pill would show the open microphone")
    }
    #endif

    // MARK: - P2-23: work cards and audio route

    func testWorkCardPreviewIsCutCleanlyAndACutRequestCannotBeApprovedUnread() throws {
        XCTAssertNil(LiveVoiceWorkPreview(summary: " \n "))
        let short = try XCTUnwrap(LiveVoiceWorkPreview(summary: "Run tests\non main"))
        XCTAssertEqual(short.text, "Run tests\non main")
        XCTAssertFalse(short.isTruncated)

        let long = try XCTUnwrap(LiveVoiceWorkPreview(summary: String(repeating: "👩‍👩‍👧 가", count: 200)))
        XCTAssertTrue(long.isTruncated)
        XCTAssertLessThanOrEqual(long.text.count, LiveVoiceWorkPreview.maxCharacters + 1)
        XCTAssertTrue(long.text.hasSuffix("…"))
        let tall = try XCTUnwrap(LiveVoiceWorkPreview(summary: "1\n2\n3\n4\n5\nrm -rf build"))
        XCTAssertEqual(tall.text, "1\n2\n3\n4\n5…")

        XCTAssertTrue(LiveVoiceV2WorkCardView.canApprove(short, showsFullText: false))
        XCTAssertFalse(LiveVoiceV2WorkCardView.canApprove(tall, showsFullText: false))
        XCTAssertTrue(LiveVoiceV2WorkCardView.canApprove(tall, showsFullText: true))
        XCTAssertFalse(LiveVoiceV2WorkCardView.canApprove(nil, showsFullText: true))
    }

    // MARK: - P2-56: app-wide dictation

    @MainActor
    func testAFailedDictationStaysOnThePillUntilRetriedOrDismissed() async {
        let store = GlobalVoiceInputStore()
        let host = UUID(), composer = UUID()
        let draft = DraftBox("")
        let voice = makeVoice(transcript: "")
        store.composerDidAppear(composer, ownerKey: "a", hostID: host, draft: draft.endpoint(owner: "a"))
        await store.start(voice, ownerKey: "a", label: "A", hostID: host)
        store.composerDidDisappear(composer, ownerKey: "a")
        await store.finish()
        XCTAssertEqual(store.floatingSession(hostID: host)?.voice.presentation.statusKind, .error)
        await store.retry()
        XCTAssertEqual(voice.state.phase, .recording)
        await store.finish()
        await store.cancel()
        XCTAssertNil(store.session)
        XCTAssertEqual(voice.state.phase, .idle)
    }

    // MARK: - One microphone

    @MainActor
    func testACallAndADictationNeverTakeTheMicrophoneFromEachOther() async {
        let voice = makeVoice(transcript: "hi", blocker: "End the live voice call before dictating.")
        await voice.start()
        XCTAssertEqual(voice.state.phase, .error)
        XCTAssertEqual(voice.state.errorMessage, "End the live voice call before dictating.")

        let rig = VoiceRig()
        let blocked = rig.makeController(isMicrophoneTaken: true)
        await blocked.startBestPcmSession(target: threadA)
        XCTAssertEqual(blocked.errorCause, .micBusy)
        XCTAssertNil(rig.client.latestSocket)
    }

    // MARK: - Rendering

    @MainActor
    private func makeVoice(transcript: String, blocker: String? = nil) -> VoiceInputViewModel {
        VoiceInputViewModel(
            permissionAuthorizer: RigPermission(),
            recorder: RigRecorder(),
            transcriber: RigTranscriber(text: transcript),
            meterIntervalNanoseconds: 0,
            microphoneBlocker: { _ in blocker }
        )
    }
}

@Observable
@MainActor
private final class SwitchingModel {
    var threadID = "thr-a"
    var showsComposer = true
    @ObservationIgnored var renderedThreadID: String?
    @ObservationIgnored var hostID: UUID?
}

/// Attaches the call presentation exactly as the composer does.
private struct SwitchingComposer: View {
    @Environment(\.liveVoiceRootHostID) private var rootHostID
    let model: SwitchingModel
    let store: ThreadLiveVoiceSessionStore
    @State private var composerID = UUID()

    var body: some View {
        VStack {
            if model.showsComposer {
                Text(model.threadID)
                    .modifier(ThreadLiveVoicePresentationModifier(
                        store: store,
                        presenterID: composerID,
                        ownsLifecycle: rootHostID == nil,
                        boundThreadID: rootHostID == nil ? model.threadID : nil,
                        onOpenThread: nil
                    ))
                    .onChange(of: model.threadID, initial: true) { _, next in
                        model.renderedThreadID = next
                        model.hostID = rootHostID
                    }
            }
        }
    }
}

@MainActor
private final class DraftBox {
    var text: String
    init(_ text: String) { self.text = text }

    func endpoint(owner: String) -> VoiceDraftEndpoint {
        VoiceDraftEndpoint(
            read: { VoiceDraftSnapshot(ownerKey: owner, text: self.text, selectionStart: self.text.count, selectionEnd: self.text.count, revision: 0) },
            commit: { text, _ in self.text = text }
        )
    }
}

private actor RigRecorder: VoiceAudioRecording {
    func prepareToRecord() async throws {}
    func startRecording(maxDurationSeconds: Int) async throws {}
    func stopRecording() async throws -> URL? { FileManager.default.temporaryDirectory.appendingPathComponent("i12-\(UUID().uuidString).wav") }
    func cancelRecording() async {}
    func sampleDecibels() async -> Double? { -20 }
}

private struct RigTranscriber: VoiceAudioTranscribing {
    let text: String
    var location: VoiceTranscriptionLocation { .thisDevice }
    var locale: String { "en-US" }
    func prepare() async throws {}
    func transcribe(audioURL: URL) async throws -> String { text }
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

    func makeController(isMicrophoneTaken: Bool = false) -> LiveVoiceV2SessionController {
        LiveVoiceV2SessionController(
            client: client,
            audioManager: audio,
            permissionAuthorizer: RigPermission(),
            reconnectDelayNanoseconds: 0,
            isMicrophoneTaken: { _ in isMicrophoneTaken }
        )
    }

    /// Turns the main run loop until SwiftUI delivered its updates.
    func settle(until condition: () -> Bool) async {
        for _ in 0..<400 {
            if condition() { return }
            await withCheckedContinuation { turn in DispatchQueue.main.async { turn.resume() } }
        }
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
