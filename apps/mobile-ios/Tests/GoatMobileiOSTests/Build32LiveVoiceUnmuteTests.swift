import Foundation
import WebKit
import XCTest
@testable import GoatMobileiOSCore
#if os(iOS)
import AVFoundation
#endif

/// Build 32, lane L6: a call that was unmuted stays unmuted, and Unmute always reaches the microphone.
@MainActor
final class Build32LiveVoiceUnmuteTests: XCTestCase {
    private let peers = Build26Peers()

    private func makeCall(
        _ computer: Build26VoiceComputer, audio: any LiveVoiceAudioSessionManaging = Build26VoiceAudio(), chat: Build26Chat? = nil,
        makePeer: (@MainActor (Bool) -> (any LiveVoiceRtcPeer)?)? = nil
    ) -> LiveVoiceV2SessionController {
        LiveVoiceV2SessionController(
            client: computer, audioManager: audio, permissionAuthorizer: Build26Microphone(),
            reconnectDelayNanoseconds: 0, isMicrophoneTaken: { _ in false },
            parts: LiveVoiceCallParts(
                makeRtcPeer: makePeer ?? peers.make, chatTurns: chat, replySpeaker: Build26Speaker(), chosenTransport: { nil }
            )
        )
    }

    private func wait(_ what: String = "", line: UInt = #line, until done: @escaping @MainActor () -> Bool) async {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while !done(), ContinuousClock.now < deadline { await Task.yield() }
        let isDone = done()
        XCTAssertTrue(isDone, what, line: line)
    }

    private func connected(
        _ computer: Build26VoiceComputer, audio: any LiveVoiceAudioSessionManaging = Build26VoiceAudio()
    ) async throws -> (LiveVoiceV2SessionController, Build26Peer) {
        let call = makeCall(computer, audio: audio)
        await call.startBestPcmSession(target: computer.target)
        let peer = try XCTUnwrap(peers.made.last)
        peer.onEvent?(.connected)
        await wait("connected") { call.phase == .listening }
        return (call, peer)
    }

    /// What the page posts. A message the phone does not know ends the call, as in the app.
    private func say(_ raw: String, _ peer: Build26Peer) { peer.onEvent?(LiveVoiceRtcEvent(raw) ?? .failed(nil)) }

    // MARK: - The page owns the microphone

    /// The page's microphone interrupts the app's own audio session. That is not the person muting the call.
    func testThePageTakingTheMicrophoneDoesNotMuteTheCall() async throws {
        let computer = Build26VoiceComputer([.codexWebrtc])
        let audio = Build32Audio()
        let (call, peer) = try await connected(computer, audio: audio)
        let sent = peer.sent.count
        audio.emit(.interruptionBegan)
        for _ in 0..<200 { await Task.yield() }
        await call.handleAudioInterruption(began: true, shouldResume: false)
        XCTAssertFalse(call.isMuted, "Nobody muted this call")
        XCTAssertEqual(peer.sent.count, sent, "The page keeps its microphone")
        XCTAssertEqual(audio.pauses.value, 0)
        await call.endSession()
    }

    /// The interruption arrives while the page opens the microphone, before the call is up.
    func testACallDoesNotStartMuted() async throws {
        let computer = Build26VoiceComputer([.codexWebrtc])
        let audio = Build32Audio()
        let call = makeCall(computer, audio: audio, makePeer: { [peers] forwards in
            audio.emit(.interruptionBegan)
            return peers.make(forwards)
        })
        await call.startBestPcmSession(target: computer.target)
        peers.made.last?.onEvent?(.connected)
        await wait { call.phase == .listening }
        await call.handleAudioInterruption(began: true, shouldResume: false)
        XCTAssertFalse(call.isMuted)
        await call.endSession()
    }

    /// Taking the app's session back would stop the page's microphone, and the page taking it back would mute the call again.
    func testUnmuteLeavesTheAudioSessionToThePage() async throws {
        let computer = Build26VoiceComputer([.codexWebrtc])
        let audio = Build32Audio()
        audio.interruptsOnActivation = true
        let (call, peer) = try await connected(computer, audio: audio)
        await call.handleAudioInterruption(began: true, shouldResume: false)
        await call.setMuted(true)
        await call.toggleMute()
        for _ in 0..<200 { await Task.yield() }
        XCTAssertFalse(call.isMuted, "Unmute stays")
        XCTAssertEqual(peer.sent.last, LiveVoiceRtcCommand(mute: false))
        XCTAssertEqual(audio.webRTCActivations.value, 1, "Only the start of the call activates the app's session")
        await call.handleAudioInterruption(began: false, shouldResume: true)
        XCTAssertEqual(audio.webRTCActivations.value, 1)
        await call.endSession()
    }

    // MARK: - The system takes the page's microphone

    func testASystemInterruptionShowsMutedAndGivesTheMicrophoneBack() async throws {
        let (call, peer) = try await connected(Build26VoiceComputer([.codexWebrtc]))
        say(#"{"interrupted":true}"#, peer)
        await wait("A phone call has the microphone") { call.isMuted }
        say(#"{"interrupted":false}"#, peer)
        await wait("The person never muted the call") { !call.isMuted && call.phase == .listening }
        XCTAssertEqual(peer.sent.last, LiveVoiceRtcCommand(mute: false))
        await call.endSession()
    }

    func testUnmuteAsksThePageForAnInterruptedMicrophone() async throws {
        let (call, peer) = try await connected(Build26VoiceComputer([.codexWebrtc]))
        say(#"{"interrupted":true}"#, peer)
        await wait { call.isMuted }
        call.interruptedAt = .now.advanced(by: .seconds(-1))
        await call.toggleMute()
        XCTAssertFalse(call.isMuted)
        XCTAssertEqual(peer.sent.last, LiveVoiceRtcCommand(mute: false))
        say(#"{"interrupted":true}"#, peer)
        await wait("The page could not open it, so the button says so") { call.isMuted }
        await call.endSession()
    }

    func testTheSystemNeverOpensAMicrophoneThePersonMuted() async throws {
        let (call, peer) = try await connected(Build26VoiceComputer([.codexWebrtc]))
        await call.setMuted(true)
        say(#"{"interrupted":true}"#, peer)
        say(#"{"interrupted":false}"#, peer)
        peer.onEvent?(.level(0.3))
        for _ in 0..<200 { await Task.yield() }
        XCTAssertTrue(call.isMuted)
        XCTAssertTrue(call.phase.isActiveSession)
        XCTAssertEqual(peer.sent.last(where: { $0.mute != nil })?.mute, true)
        await call.endSession()
    }

    func testAnInterruptionEndsWithItsConnection() async throws {
        let computer = Build26VoiceComputer([.codexWebrtc])
        let (call, first) = try await connected(computer)
        say(#"{"interrupted":true}"#, first)
        await wait { call.isMuted }
        computer.sockets.value.last?.drop()
        await wait { computer.requests.value.count == 2 && self.peers.made.last?.sent.isEmpty == false }
        XCTAssertEqual(peers.made.last?.sent.last?.mute, false, "The old page cannot say any more that its interruption is over")
        XCTAssertFalse(call.isMuted)
        await call.endSession()
    }

    func testAMoveToAnotherThreadKeepsOnlyThePersonsMute() async throws {
        for personMuted in [false, true] {
            let computer = Build26VoiceComputer([.codexWebrtc])
            let (call, first) = try await connected(computer)
            if personMuted { await call.setMuted(true) }
            say(#"{"interrupted":true}"#, first)
            await wait { call.isMuted }
            for _ in 0..<200 { await Task.yield() }
            let next = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-b", title: "Next")
            await call.startBestPcmSession(target: next, continuesCall: true)
            XCTAssertEqual(call.isMuted, personMuted)
            XCTAssertEqual(peers.made.last?.sent.last?.mute, personMuted)
            await call.endSession()
        }
    }

    // MARK: - Calls that use the app's own microphone

    /// The interruption arrives just before a tap on Mute. Nobody reads the new label that fast.
    func testATapOnMuteNeverUnmutes() async throws {
        let (call, peer) = try await connected(Build26VoiceComputer([.codexWebrtc]))
        say(#"{"interrupted":true}"#, peer)
        await wait { call.isMuted }
        call.interruptedAt = .now
        await call.toggleMute()
        say(#"{"interrupted":false}"#, peer)
        await wait { !call.isMicrophoneInterrupted }
        XCTAssertTrue(call.isMuted, "The person pressed Mute")
        await call.toggleMute()
        XCTAssertFalse(call.isMuted)
        await call.endSession()
    }

    func testAFallbackToTheNativeMicrophoneStillYieldsToAPhoneCall() async throws {
        peers.first = .unsupported
        let computer = Build26VoiceComputer([.codexWebrtc, .geminiPcm])
        let audio = Build32Audio()
        let call = makeCall(computer, audio: audio)
        await call.startBestPcmSession(target: computer.target)
        XCTAssertEqual(call.phase, .listening)
        await call.handleAudioInterruption(began: true, shouldResume: false)
        XCTAssertTrue(call.isMuted)
        XCTAssertEqual(audio.pauses.value, 1)
        await call.setMuted(false)
        XCTAssertFalse(call.isMuted)
        XCTAssertEqual(audio.activations.value, 2)
        await call.endSession()
    }

    func testACancelledAnswerOpensTheMicrophoneAgain() async throws {
        let computer = Build26VoiceComputer([.localStt])
        let chat = Build26Chat()
        chat.failure = CancellationError()
        let audio = Build26VoiceAudio()
        let call = makeCall(computer, audio: audio, chat: chat)
        await call.startBestPcmSession(target: computer.target)
        computer.sockets.value.last?.frame(
            1, #"{"kind":"caption","turnId":"t","role":"user","segmentId":"s1","utteranceId":"u","rev":1,"op":"final","text":"Hi"}"#
        )
        await wait { !chat.asked.isEmpty }
        await wait("The call listens again") { call.phase == .listening && audio.muted.value.last == false }
        XCTAssertFalse(call.isMicrophoneClosed)
        await call.endSession()
    }

    // MARK: - The page in the system's web view

    /// WebKit's own mock microphone. Muting the capture from outside gives the page the same events as an interruption. It does not
    /// suspend the capture unit as iOS does.
    func testUnmuteRestartsACaptureTheSystemStopped() async throws {
        let peer = LiveVoiceRtcWebPeer(forwardsProviderEvents: false)
        var events: [LiveVoiceRtcEvent] = []
        peer.onEvent = { if case .level = $0 { return }; events.append($0) }
        peer.start()
        let view = try XCTUnwrap(peer.webView)
        view.configuration.preferences.setValue(true, forKey: "mockCaptureDevicesEnabled")
        // WebKit keeps a hidden page waiting for its microphone. On the phone the peer is in the app's window.
        #if os(macOS)
        view.setValue(false, forKey: "windowOcclusionDetectionEnabled")
        let window = NSWindow(
            contentRect: CGRect(x: 0, y: 0, width: 2, height: 2), styleMask: .borderless, backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        window.ignoresMouseEvents = true
        window.contentView?.addSubview(view)
        window.orderFrontRegardless()
        defer { window.close() }
        #else
        try XCTSkipIf(view.window == nil, "This test host has no window")
        #endif
        await wait("offer") { !events.isEmpty }
        guard case .offer? = events.first else { return XCTFail("\(events)") }
        peer.send(LiveVoiceRtcCommand(mute: false))
        await wait("capturing") { view.microphoneCaptureState == .active }

        await view.setMicrophoneCaptureState(.muted)
        await wait("The page says that the system took the microphone") {
            LiveVoiceRtcEvent(#"{"interrupted":true}"#).map { events.last == $0 } ?? false
        }
        XCTAssertEqual(view.microphoneCaptureState, .muted)

        peer.send(LiveVoiceRtcCommand(mute: false))
        await wait("Unmute starts it again") { view.microphoneCaptureState == .active }
        await wait("and the page says so") { LiveVoiceRtcEvent(#"{"interrupted":false}"#).map { events.last == $0 } ?? false }

        // A muted person still hears the replies after an interruption.
        peer.send(LiveVoiceRtcCommand(mute: true))
        _ = try await view.callAsyncJavaScript(
            "audio.srcObject = new AudioContext().createMediaStreamDestination().stream; await audio.play(); audio.pause();",
            contentWorld: .page
        )
        await view.setMicrophoneCaptureState(.muted)
        await wait("interrupted again") { LiveVoiceRtcEvent(#"{"interrupted":true}"#).map { events.last == $0 } ?? false }
        await view.setMicrophoneCaptureState(.active)
        await wait("over again") { LiveVoiceRtcEvent(#"{"interrupted":false}"#).map { events.last == $0 } ?? false }
        let isPlaying = try await view.callAsyncJavaScript("return !audio.paused", contentWorld: .page) as? Bool
        XCTAssertEqual(isPlaying, true)
        peer.stop()
    }

    #if os(iOS)
    // MARK: - The system's notification

    func testTheSystemsInterruptionOfTheAppSessionDoesNotMuteAWebRTCCall() async throws {
        let computer = Build26VoiceComputer([.codexWebrtc])
        let (call, peer) = try await connected(computer, audio: AVFoundationLiveVoiceAudioManager())
        for _ in 0..<3 {
            NotificationCenter.default.post(
                name: AVAudioSession.interruptionNotification, object: AVAudioSession.sharedInstance(),
                userInfo: [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.began.rawValue]
            )
            for _ in 0..<2_000 { await Task.yield() }
            XCTAssertFalse(call.isMuted)
            await call.setMuted(true)
            await call.setMuted(false)
            XCTAssertFalse(call.isMuted)
            XCTAssertEqual(peer.sent.last, LiveVoiceRtcCommand(mute: false))
        }
        await call.endSession()
    }
    #endif
}

/// Audio whose events the test sends. On a phone, activating the app's session makes the page take the microphone back.
private final class Build32Audio: LiveVoiceAudioSessionManaging, Sendable {
    let activations = Build24Box(0)
    let webRTCActivations = Build24Box(0)
    let pauses = Build24Box(0)
    private let interrupts = Build24Box(false)
    private let handler = Build24Box<(@Sendable (LiveVoiceAudioEvent) -> Void)?>(nil)

    var interruptsOnActivation: Bool {
        get { interrupts.value }
        set { interrupts.value = newValue }
    }

    func emit(_ event: LiveVoiceAudioEvent) { handler.value?(event) }
    func activateFullDuplex(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {
        activations.value += 1
        handler.value = onEvent
    }
    func activateForWebRTC(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {
        webRTCActivations.value += 1
        handler.value = onEvent
        if interrupts.value { onEvent(.interruptionBegan) }
    }
    func setMuted(_ muted: Bool) async {}
    func setSpeakerEnabled(_ enabled: Bool) async {}
    func cutAssistantPlayback() async {}
    func pauseForInterruption() async { pauses.value += 1 }
    func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async { handler.value = nil }
}
