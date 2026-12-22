import Foundation
import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#endif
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

    @MainActor
    func testReplyFieldKeepsItsTextUntilTheHostTookIt() async throws {
        let rig = VoiceRig()
        let controller = rig.makeController()
        await controller.startSession(target: threadA, offer: .localStt(format: .pcm16, sampleRateHz: 16_000))
        let socket = try XCTUnwrap(rig.client.latestSocket)
        let reply = LiveVoiceTypedReply()
        reply.open(subject: "Deploy")
        XCTAssertFalse(reply.canSend)
        reply.text = "use staging"

        socket.failsTextSends = true
        await reply.send(with: controller)
        XCTAssertTrue(reply.isOpen)
        XCTAssertTrue(reply.didFail)
        XCTAssertEqual(reply.text, "use staging")

        socket.failsTextSends = false
        await reply.send(with: controller)
        XCTAssertFalse(reply.isOpen)
        XCTAssertEqual(reply.text, "")
        XCTAssertTrue(controller.phase.isActiveSession)
        await controller.endSession()
    }

    // MARK: - P1-06: pill, presenter and metadata

    @MainActor
    func testOpenThreadShrinksTheCallToItsPillAndKeepsItRunning() async throws {
        let rig = VoiceRig()
        let store = rig.makeStore()
        let host = UUID()
        store.openOrResume(target: threadA, computerName: nil, client: rig.client, hostID: host, presenterID: host)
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

        store.expand(from: host)
        XCTAssertTrue(store.isPresentingCall(from: host))
        await store.endAndDismiss()
        XCTAssertEqual(rig.audio.teardownCount, 1)
        XCTAssertFalse(store.showsMinimizedPill)
    }

    @MainActor
    func testACallPresentedInASheetMovesToTheRootPillWhenTheSheetCloses() async throws {
        let rig = VoiceRig()
        let store = rig.makeStore()
        let host = UUID(), composer = UUID()
        XCTAssertEqual(LiveVoicePresenter.resolve(rootHostID: host, composerID: composer, isInsidePresentedLayer: false), host)
        XCTAssertEqual(LiveVoicePresenter.resolve(rootHostID: host, composerID: composer, isInsidePresentedLayer: true), composer)
        XCTAssertEqual(LiveVoicePresenter.resolve(rootHostID: nil, composerID: composer, isInsidePresentedLayer: false), composer)

        store.openOrResume(target: threadA, computerName: nil, client: rig.client, hostID: host, presenterID: composer)
        await rig.waitUntil { store.isConnected }
        store.presentedLayersDidClose(hostID: UUID())
        XCTAssertTrue(store.isPresentingCall(from: composer), "Another window's sheets do not matter")
        store.presentedLayersDidClose(hostID: host)
        XCTAssertTrue(store.showsMinimizedPill)
        XCTAssertEqual(rig.audio.teardownCount, 0)
        store.expand(from: host)
        XCTAssertTrue(store.isPresentingCall(from: host))
        await store.endAndDismiss()
    }

    #if os(macOS)
    @MainActor
    func testRootMountGivesComposersItsHostAndSwitchingThreadsKeepsTheCall() async throws {
        let rig = VoiceRig()
        let store = rig.makeStore()
        let model = SwitchingModel()
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 390, height: 700), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(
            rootView: SwitchingComposer(model: model, store: store).liveVoiceOverlayMount(store: store, dictation: GlobalVoiceInputStore())
        )
        window.contentView?.layoutSubtreeIfNeeded()
        defer { window.close() }
        await rig.settle { model.hostID != nil }
        let host = try XCTUnwrap(model.hostID)

        store.openOrResume(target: threadA, computerName: nil, client: rig.client, hostID: host, presenterID: host)
        await rig.waitUntil { store.isConnected }
        store.minimize()
        model.threadID = "thr-b"
        await rig.settle { model.renderedThreadID == "thr-b" }
        XCTAssertEqual(model.renderedThreadID, "thr-b")
        XCTAssertTrue(store.isSessionActive, "With the root mount a call outlives its thread")
        model.showsComposer = false
        await rig.settle { false }
        XCTAssertTrue(store.isSessionActive, "The call also outlives the composer")
        await store.endAndDismiss()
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

    func testWorkCardOpensItsLinkedThreadAndOffersTypeWhenTheHostAsks() {
        func work(_ state: LiveVoiceV2WorkState = .running, target: String, links: [LiveVoiceV2Link] = [], actions: [LiveVoiceV2Action] = []) -> LiveVoiceV2Work {
            LiveVoiceV2Work(jobID: "j", revision: 1, state: state, targetRef: target, title: "Work", links: links, actions: actions)
        }
        let link = LiveVoiceV2Link(kind: .thread, targetRef: "bot:goat:thread:thr-9", label: "Thread")
        let preview = LiveVoiceV2Link(kind: .preview, targetRef: "thread:nope", label: "Preview")
        XCTAssertEqual(work(target: "thread:thr-1", links: [preview, link]).openableThreadID, "thr-9")
        XCTAssertEqual(work(target: "thread:thr-1").openableThreadID, "thr-1")
        XCTAssertNil(work(target: "bot:goat").openableThreadID)
        XCTAssertNil(work(target: "thread:").openableThreadID)
        XCTAssertTrue(work(.needsInput, target: "thread:t").asksForReply)
        XCTAssertTrue(work(target: "thread:t", actions: [.reply]).asksForReply)
        XCTAssertFalse(work(target: "thread:t").asksForReply)
    }

    @MainActor
    func testSpeakerToggleReachesTheAudioSession() async {
        let rig = VoiceRig()
        let controller = rig.makeController()
        await controller.startSession(target: threadA, offer: .localStt(format: .pcm16, sampleRateHz: 16_000))
        await controller.toggleSpeaker()
        XCTAssertFalse(controller.isSpeakerEnabled)
        await controller.toggleSpeaker()
        XCTAssertEqual(rig.audio.speakerRoutes, [false, true])
        await controller.endSession()
    }

    #if os(iOS)
    func testEarpieceRouteDropsTheSpeakerDefault() {
        XCTAssertTrue(AVFoundationLiveVoiceAudioManager.categoryOptions(speakerEnabled: true).contains(.defaultToSpeaker))
        XCTAssertFalse(AVFoundationLiveVoiceAudioManager.categoryOptions(speakerEnabled: false).contains(.defaultToSpeaker))
    }
    #endif

    // MARK: - P2-56: app-wide dictation

    @MainActor
    func testDictationFinishedFromThePillLandsInTheDraftItStartedIn() async throws {
        let store = GlobalVoiceInputStore()
        let host = UUID(), composer = UUID()
        let draft = DraftBox("Please")
        let voice = makeVoice(transcript: "fix the tests")
        store.composerDidAppear(composer, ownerKey: "a", draft: draft.endpoint(owner: "a"))
        await store.start(voice, ownerKey: "a", label: "Fix audio", hostID: host)
        XCTAssertEqual(voice.state.phase, .recording)
        XCTAssertNil(store.floatingSession(hostID: host), "Its composer already shows the controls")

        store.composerDidDisappear(composer, ownerKey: "a")
        XCTAssertEqual(store.floatingSession(hostID: host)?.label, "Fix audio")
        XCTAssertNil(store.floatingSession(hostID: UUID()), "Only the window that started it shows the pill")
        XCTAssertTrue(store.isBusy(outside: "b"))

        let other = makeVoice(transcript: "no")
        store.composerDidAppear(UUID(), ownerKey: "b", draft: DraftBox("").endpoint(owner: "b"))
        await store.start(other, ownerKey: "b", label: "Docs", hostID: host)
        XCTAssertEqual(other.state.phase, .idle, "One dictation at a time")

        let transcript = await store.finish()
        XCTAssertEqual(transcript, "fix the tests")
        XCTAssertEqual(draft.text, "Please fix the tests")
        XCTAssertNil(store.session)
        XCTAssertFalse(store.isBusy)
    }

    @MainActor
    func testAReturningComposerShowsItsOwnRecordingAndAPushedCopyKeepsFocus() async {
        let store = GlobalVoiceInputStore()
        let host = UUID(), first = UUID(), second = UUID()
        let draft = DraftBox("")
        let voice = makeVoice(transcript: "hi")
        store.composerDidAppear(first, ownerKey: "a", draft: draft.endpoint(owner: "a"))
        await store.start(voice, ownerKey: "a", label: "A", hostID: host)
        store.composerDidAppear(second, ownerKey: "a", draft: draft.endpoint(owner: "a"))
        store.composerDidDisappear(first, ownerKey: "a")
        XCTAssertNil(store.floatingSession(hostID: host))
        XCTAssertTrue(store.voiceInput(for: "a") === voice)
        XCTAssertNil(store.voiceInput(for: "b"))

        store.composerDidDisappear(second, ownerKey: "a")
        XCTAssertNotNil(store.floatingSession(hostID: host))
        await store.cancel()
        XCTAssertNil(store.floatingSession(hostID: host))
        XCTAssertEqual(voice.state.phase, .cancelled)
        XCTAssertEqual(draft.text, "")
    }

    @MainActor
    func testAFailedDictationStaysOnThePillUntilRetriedOrDismissed() async {
        let store = GlobalVoiceInputStore()
        let host = UUID(), composer = UUID()
        let draft = DraftBox("")
        let voice = makeVoice(transcript: "")
        store.composerDidAppear(composer, ownerKey: "a", draft: draft.endpoint(owner: "a"))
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
        let voice = makeVoice(transcript: "hi", isLiveCallActive: true)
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

    /// Set I12_SNAPSHOT_DIR to keep the images.
    @MainActor
    func testVoiceSurfacesRenderInLightAndDark() async throws {
        let rig = VoiceRig()
        let store = rig.makeStore()
        let host = UUID()
        store.openOrResume(target: threadA, computerName: "Mac Studio", client: rig.client, hostID: host, presenterID: host)
        await rig.waitUntil { store.isConnected }
        let controller = try XCTUnwrap(store.controller)
        let byok = try XCTUnwrap(store.byokViewModel)
        let socket = try XCTUnwrap(rig.client.latestSocket)
        socket.emit(seq: 1, payload: #"{"kind":"work","jobId":"j1","revision":1,"state":"needs_confirmation","targetRef":"thread:thr-b","title":"Send to Write docs?","summary":"Update the setup guide with the new install steps, then run the link checker and post the result.\n2\n3\n4\n5\n6","links":[],"requestId":"r1","actions":["approve","decline"]}"#)
        socket.emit(seq: 2, payload: #"{"kind":"work","jobId":"j2","revision":1,"state":"needs_input","targetRef":"thread:thr-b","title":"Which branch should I use?","summary":"main or release","links":[],"actions":["reply","open"]}"#)
        await rig.waitUntil { controller.workItems.count == 2 }
        XCTAssertEqual(controller.workItems.count, 2)

        let dictation = GlobalVoiceInputStore()
        let composer = UUID()
        dictation.composerDidAppear(composer, ownerKey: "a", draft: DraftBox("").endpoint(owner: "a"))
        await dictation.start(makeVoice(transcript: "x"), ownerKey: "a", label: "Fix audio", hostID: host)
        dictation.composerDidDisappear(composer, ownerKey: "a")

        let reply = LiveVoiceTypedReply()
        reply.open(subject: "Which branch should I use?")
        let cards = VStack(spacing: 10) {
            ForEach(controller.workItems) { work in
                LiveVoiceV2WorkCardView(work: work, canType: true, onOpenThread: { _ in }, onType: {}, onDecide: { _, _ in })
            }
            LiveVoiceTypedReplyField(reply: reply, canType: true, onSend: {})
        }.padding(16)
        try render("overlay", LiveVoiceV2OverlayView(
            controller: controller, byokViewModel: byok, target: threadA, computerName: "Mac Studio",
            handlesBackgroundTransitions: false, onMinimize: {}, onDismiss: {}, onOpenThread: { _ in }
        ), size: CGSize(width: 390, height: 844))
        try render("cards", cards, size: CGSize(width: 390, height: 460))
        store.minimize()
        try render("call-pill", LiveCallPillView(store: store).padding(16), size: CGSize(width: 390, height: 84))
        await controller.setMuted(true)
        try render("call-pill-muted", LiveCallPillView(store: store).padding(16), size: CGSize(width: 390, height: 84))
        for expanded in [false, true] {
            try render(expanded ? "dictation-open" : "dictation", HStack {
                Spacer()
                EdgeDictationPillView(store: dictation, hostID: host, isExpanded: .constant(expanded))
            }, size: CGSize(width: 390, height: 76))
        }
        await store.endAndDismiss()
        await dictation.cancel()
    }

    @MainActor
    private func render(_ name: String, _ view: some View, size: CGSize) throws {
        for (scheme, palette) in [("light", GoatColorPalette.light), ("dark", GoatColorPalette.dark)] {
            let content = view.frame(width: size.width, height: size.height)
                .background(palette.screen.color)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme == "dark" ? .dark : .light)
            #if os(macOS)
            let host = NSHostingView(rootView: content)
            host.frame = CGRect(origin: .zero, size: size)
            host.layoutSubtreeIfNeeded()
            let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: bitmap)
            if let dir = ProcessInfo.processInfo.environment["I12_SNAPSHOT_DIR"] {
                try bitmap.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name)-\(scheme).png"))
            }
            #else
            XCTAssertNotNil(ImageRenderer(content: content).cgImage)
            #endif
        }
    }

    @MainActor
    private func makeVoice(transcript: String, isLiveCallActive: Bool = false) -> VoiceInputViewModel {
        VoiceInputViewModel(
            permissionAuthorizer: RigPermission(),
            recorder: RigRecorder(),
            transcriber: RigTranscriber(text: transcript),
            meterIntervalNanoseconds: 0,
            isLiveCallActive: { isLiveCallActive }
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
