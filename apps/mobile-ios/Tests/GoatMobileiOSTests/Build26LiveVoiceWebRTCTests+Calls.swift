import XCTest
@testable import GoatMobileiOSCore

/// A call over WebRTC from its offer to its end, with the page played by the test.
extension Build26LiveVoiceWebRTCTests {
    private func object(_ json: String) throws -> NSDictionary {
        try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(json) as NSDictionary?)
    }

    func testAChatGPTCallConnectsThroughThePage() async throws {
        let computer = Build26VoiceComputer([.localStt, .geminiPcm, .openaiWebrtc, .codexWebrtc])
        let audio = Build26VoiceAudio()
        let call = makeCall(computer, audio: audio)
        await call.startBestPcmSession(target: computer.target)
        let peer = try XCTUnwrap(peers.made.last)
        let request = try XCTUnwrap(computer.requests.value.last)
        guard case .codexWebrtc(let offer) = request.media else { return XCTFail("\(request.media)") }
        XCTAssertTrue(offer.hasPrefix("v=0 offer"))
        XCTAssertFalse(peer.forwards, "The computer hears this provider itself")
        XCTAssertEqual(audio.activations.value, 0, "The page has the microphone, so the native engine stays off")
        XCTAssertEqual(audio.webRTCActivations.value, 1)
        XCTAssertEqual(peer.sent.last, LiveVoiceRtcCommand(answer: "v=0 answer 1", mute: false, speaker: true))
        XCTAssertEqual(call.phase, .connecting, "Nothing can be heard yet")
        peer.onEvent?(.connected)
        await wait { call.phase == .listening }
        peer.onEvent?(.level(0.5))
        await wait { call.audioLevel == 0.5 }
        let socket = try XCTUnwrap(computer.sockets.value.last)
        socket.frame(1, #"{"kind":"caption","turnId":"t","role":"user","segmentId":"s1","utteranceId":"u","rev":1,"op":"final","text":"Hello"}"#)
        await wait { call.transcriptSegments.last?.text == "Hello" }
        await call.endSession()
        XCTAssertEqual(peer.stops, 1)
        XCTAssertEqual(socket.controls("stop").count, 1)
    }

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
        second.onEvent?(.connected)
        await wait { call.phase == .listening }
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

    func testAWebViewWithoutWebRTCUsesTheNextConnection() async throws {
        peers.first = .unsupported
        let computer = Build26VoiceComputer([.codexWebrtc, .geminiPcm])
        let audio = Build26VoiceAudio()
        let call = makeCall(computer, audio: audio)
        await call.startBestPcmSession(target: computer.target)
        XCTAssertEqual(computer.requests.value.map(\.media.transport), [.geminiPcm])
        XCTAssertEqual(audio.activations.value, 1, "Now the native engine records")
        XCTAssertEqual(call.phase, .listening)
        await call.endSession()

        let only = Build26VoiceComputer([.openaiWebrtc])
        let stuck = makeCall(only)
        await stuck.startBestPcmSession(target: only.target)
        XCTAssertEqual(stuck.errorCause, .connectionUnsupported)
    }

    func testAnOpenAICallReportsWhatThePhoneHears() async throws {
        let computer = Build26VoiceComputer([.openaiWebrtc])
        let (call, peer) = try await connected(computer)
        let socket = try XCTUnwrap(computer.sockets.value.last)
        XCTAssertTrue(peer.forwards)
        peer.onEvent?(.channelOpen)
        await wait { peer.channel.count == 1 }
        let session = try XCTUnwrap(try object(peer.channel[0])["session"] as? NSDictionary)
        XCTAssertNil(session["instructions"], "The computer set them")
        XCTAssertEqual((session["tools"] as? [NSDictionary])?.compactMap { $0["name"] as? String }, ["steer_current_thread", "end_call"])

        for event in [
            #"{"type":"input_audio_buffer.speech_started","item_id":"i1"}"#,
            #"{"type":"input_audio_buffer.speech_stopped","item_id":"i1"}"#,
            #"{"type":"conversation.item.input_audio_transcription.completed","item_id":"i1","transcript":"Run it"}"#,
            #"{"type":"response.created","response":{"id":"r1"}}"#,
            #"{"type":"response.output_audio_transcript.delta","response_id":"r1","item_id":"i2","delta":"Sure"}"#,
            #"{"type":"response.output_audio_transcript.done","item_id":"i2","transcript":"No reply id"}"#,
            #"{"type":"response.function_call_arguments.done","call_id":"c1","name":"steer_current_thread","arguments":"{\"text\":\"Run the tests\"}"}"#,
        ] { peer.onEvent?(.provider(event)) }
        await wait { peer.channel.count == 3 }
        let reported = try socket.controls("provider_event").map { try XCTUnwrap(try object($0)["args"] as? NSDictionary) }
        XCTAssertEqual(reported, [
            ["type": "speech_start", "itemId": "i1"],
            ["type": "speech_end", "itemId": "i1"],
            ["type": "final", "itemId": "i1", "role": "user", "text": "Run it"],
            ["type": "delta", "itemId": "i2", "responseId": "r1", "role": "assistant", "delta": "Sure"],
            ["type": "tool_proposal", "callId": "c1", "targetRef": "thread:thr-a", "goal": "Run the tests"],
        ])
        XCTAssertTrue(peer.channel[1].contains("waiting_for_on_screen_approval"))
        XCTAssertTrue(call.canType)
        let typed = await call.sendTypedInput("And push")
        XCTAssertTrue(typed)
        XCTAssertTrue(peer.channel[3].contains("And push"))
        XCTAssertTrue(socket.controls("typed_input").isEmpty, "This connection of the computer takes no typed text")
        peer.onEvent?(.provider(#"{"type":"response.function_call_arguments.done","call_id":"c2","name":"end_call","arguments":"{}"}"#))
        await wait { call.phase == .idle }
        XCTAssertEqual(peer.stops, 1)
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

    func testTypingWaitsForTheProvidersChannelAndFitsTheComputersLimit() async throws {
        let computer = Build26VoiceComputer([.openaiWebrtc])
        computer.canType.value = false
        let (call, peer) = try await connected(computer)
        XCTAssertFalse(call.canType, "The page would drop it")
        let early = await call.sendTypedInput("Too early")
        XCTAssertFalse(early)
        peer.onEvent?(.channelOpen)
        await wait { call.canType }
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}"
        let sent = await call.sendTypedInput(String(repeating: family, count: 1_200))
        XCTAssertTrue(sent)
        let report = try XCTUnwrap(computer.sockets.value.last?.controls("provider_event").last)
        let text = try XCTUnwrap((try object(report)["args"] as? NSDictionary)?["text"] as? String)
        XCTAssertLessThanOrEqual(text.unicodeScalars.count, 8_192, "The computer ends a call over a longer text")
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

    // MARK: - The screen stays on (D2-NEW-09)

    func testTheScreenStaysOnDuringACallAndGetsItsSettingBack() async {
        for before in [false, true] {
            let timer = Build24Box(before)
            let awake = VoiceScreenAwake(read: { timer.value }, write: { timer.value = $0 })
            let computer = Build26VoiceComputer([.geminiPcm])
            let call = makeCall(computer, awake: awake)
            await call.startBestPcmSession(target: computer.target)
            XCTAssertTrue(timer.value)
            await call.endSession()
            XCTAssertEqual(timer.value, before)
        }
    }

    func testTheScreenSettingComesBackWhenItsOwnersAreGone() async {
        let timer = Build24Box(false)
        let awake = VoiceScreenAwake(read: { timer.value }, write: { timer.value = $0 })
        let call = VoiceScreenAwake.Hold(awake)
        var dictation: VoiceInputViewModel? = VoiceInputViewModel(initialState: .idle, screenAwake: awake)
        call.set(true)
        XCTAssertTrue(timer.value)
        call.set(false)
        XCTAssertFalse(timer.value)
        dictation = nil
        var lost: VoiceScreenAwake.Hold? = VoiceScreenAwake.Hold(awake)
        lost?.set(true)
        XCTAssertTrue(timer.value)
        lost = nil
        await wait { !timer.value }
        _ = (dictation, lost)
    }

    // MARK: - Silence replies in every language

    func testSilenceRepliesIsTranslatedEverywhere() {
        for word in ["Silence replies", "Speak replies", "Replies silenced"] {
            XCTAssertEqual(LiveVoiceL10n(Locale(identifier: "en"))(word), word)
            for language in GoatSupportedLocale.allCases where language != .en {
                XCTAssertNotEqual(LiveVoiceL10n(Locale(identifier: language.rawValue))(word), word, language.rawValue)
            }
        }
    }
}
