import Observation
import XCTest
@testable import GoatMobileiOSCore

/// A call over WebRTC from its offer to its end, with the page played by the test.
extension Build26LiveVoiceWebRTCTests {
    func testMuteSilenceAndStopReachThePage() async throws {
        let computer = Build26VoiceComputer([.codexWebrtc])
        let (call, peer) = try await connected(computer)
        await call.setMuted(true)
        XCTAssertEqual(peer.sent.last, LiveVoiceRtcCommand(mute: true))
        await call.setMuted(false)
        await call.toggleReplySilence()
        XCTAssertEqual(peer.sent.last, LiveVoiceRtcCommand(speaker: false))
        await call.toggleReplySilence()
        XCTAssertEqual(peer.sent.last, LiveVoiceRtcCommand(speaker: true))
        let socket = try XCTUnwrap(computer.sockets.value.last)
        socket.frame(1, #"{"kind":"phase","turnId":"t","outputGeneration":"g1","input":"listening","output":"playing"}"#)
        await wait { call.phase == .speaking }
        await call.bargeIn()
        XCTAssertEqual(peer.sent.last, LiveVoiceRtcCommand(cut: true))
        XCTAssertTrue(socket.controls("interrupt").last?.contains(#""outputGeneration":"g1""#) == true)
        socket.frame(2, #"{"kind":"phase","turnId":"t","outputGeneration":"g2","input":"listening","output":"playing"}"#)
        await wait("The next reply is heard") { peer.sent.last == LiveVoiceRtcCommand(cut: false) }
        await call.endSession()
    }

    func testEveryReconnectMakesANewOffer() async throws {
        let computer = Build26VoiceComputer([.codexWebrtc])
        let (call, first) = try await connected(computer)
        computer.sockets.value.last?.drop()
        await wait { computer.requests.value.count == 2 && self.peers.made.last?.sent.isEmpty == false }
        let second = try XCTUnwrap(peers.made.last)
        XCTAssertFalse(second === first)
        XCTAssertEqual(first.stops, 1)
        XCTAssertNotEqual(computer.requests.value[0].media, computer.requests.value[1].media)
        XCTAssertEqual(second.sent.last?.answer, "v=0 answer 2")
        XCTAssertEqual(call.phase, .reconnecting)
        let oldTimer = try XCTUnwrap(call.elapsedTimerTask)
        withObservationTracking { _ = call.elapsedSeconds } onChange: {
            guard Task.isCancelled else { return }
            XCTFail("The replaced timer advanced the call clock")
            Task { @MainActor in await call.endSession() }
        }
        second.onEvent?(.connected)
        await wait { call.phase == .listening }
        await oldTimer.value
        await call.endSession()
    }

    func testAMicrophoneThePhoneRefusesEndsTheCallWithItsReason() async {
        for cause in [LiveVoiceErrorCause.micDenied, .micBusy] {
            peers.first = .failed(cause)
            let computer = Build26VoiceComputer([.codexWebrtc, .localStt])
            let call = makeCall(computer)
            await call.startBestPcmSession(target: computer.target)
            XCTAssertEqual(call.errorCause, cause)
            XCTAssertEqual(computer.requests.value.count, 0)
        }
    }

    func testAStoppedReplysLateWordsAreNotReported() {
        var channel = LiveVoiceOpenAIChannel(targetRef: "bot:b", isBot: true, canPropose: true)
        XCTAssertEqual(channel.receive(#"{"type":"response.created","response":{"id":"r1"}}"#), [.replyStarted])
        XCTAssertEqual(channel.cancelReply().count, 2)
        XCTAssertEqual(channel.receive(#"{"type":"response.output_audio_transcript.delta","response_id":"r1","item_id":"i","delta":"x"}"#), [])
        XCTAssertEqual(channel.receive(#"{"type":"response.created","response":{"id":"r2"}}"#), [.replyStarted])
        XCTAssertEqual(channel.receive(#"{"type":"response.done","response":{"id":"r1","status":"cancelled"}}"#), [], "r2 is playing")
        XCTAssertEqual(channel.receive(#"{"type":"response.done","response":{"id":"r2","status":"completed"}}"#), [.replyEnded])
        let long = String(repeating: "a", count: 241)
        let refused = channel.receive(#"{"type":"response.function_call_arguments.done","call_id":"c","name":"delegate_to_thread","arguments":"{\"text\":\"\#(long)\"}"}"#)
        XCTAssertFalse(refused.contains { if case .propose = $0 { true } else { false } })
    }

    // MARK: - A locked phone

    func testUnlockingBringsBackTheMicrophoneAndALostConnection() async throws {
        let computer = Build26VoiceComputer([.codexWebrtc])
        let (call, first) = try await connected(computer)
        await call.handleBackgroundTransition()
        XCTAssertEqual(first.sent.last, LiveVoiceRtcCommand(mute: true))
        XCTAssertFalse(call.isMuted, "The person did not mute the call")
        computer.sockets.value.last?.drop()
        await wait { call.phase == .reconnecting }
        XCTAssertEqual(first.stops, 1, "The old page would hold the microphone until the phone is unlocked")
        for _ in 0..<200 { await Task.yield() }
        XCTAssertEqual(computer.requests.value.count, 1, "A locked phone does not start a microphone")
        await call.handleForegroundTransition()
        await wait { computer.requests.value.count == 2 && self.peers.made.last?.sent.isEmpty == false }
        XCTAssertEqual(peers.made.last?.sent.last?.mute, false)
        peers.made.last?.onEvent?(.connected)
        await wait { call.phase == .listening }
        await call.endSession()
    }

    func testLockingThePhoneDuringAReconnectKeepsTheCall() async throws {
        let computer = Build26VoiceComputer([.codexWebrtc])
        let (call, _) = try await connected(computer)
        computer.sockets.value.last?.drop()
        await wait { computer.requests.value.count == 2 && self.peers.made.last?.sent.isEmpty == false }
        await call.handleBackgroundTransition()
        peers.made.last?.onEvent?(.failed(nil))
        await wait { self.peers.made.last?.stops == 1 }
        XCTAssertEqual(call.phase, .reconnecting)
        await call.handleForegroundTransition()
        await wait { computer.requests.value.count == 3 && self.peers.made.last?.sent.isEmpty == false }
        peers.made.last?.onEvent?(.connected)
        await wait { call.phase == .listening }
        await call.endSession()
    }

    func testAStoreKeepsItsCallWhileThePhoneIsLocked() async throws {
        let computer = Build26VoiceComputer([.geminiPcm])
        let store = ThreadLiveVoiceSessionStore(audioManagerFactory: { Build26VoiceAudio() }, permissionAuthorizer: Build26Microphone())
        store.openOrResume(target: computer.target, computerName: nil, client: computer)
        await wait { store.isConnected }
        await store.handleBackgroundTransition()
        XCTAssertTrue(store.isSessionActive)
        XCTAssertNotNil(store.activeTarget)
        await store.handleForegroundTransition()
        XCTAssertTrue(store.isConnected)
        await store.endAndDismiss()
    }
}
