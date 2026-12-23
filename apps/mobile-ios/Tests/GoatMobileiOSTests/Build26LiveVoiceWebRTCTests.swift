import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26, lane X1: GPT Live over WebRTC, local speech that answers, and calls that survive a locked phone.
@MainActor
final class Build26LiveVoiceWebRTCTests: XCTestCase {
    let peers = Build26Peers()
    let speaker = Build26Speaker()

    func makeCall(
        _ computer: Build26VoiceComputer, audio: Build26VoiceAudio = Build26VoiceAudio(), chat: Build26Chat? = nil, awake: VoiceScreenAwake? = nil
    ) -> LiveVoiceV2SessionController {
        LiveVoiceV2SessionController(
            client: computer, audioManager: audio, permissionAuthorizer: Build26Microphone(),
            reconnectDelayNanoseconds: 0, isMicrophoneTaken: { _ in false },
            parts: LiveVoiceCallParts(makeRtcPeer: peers.make, chatTurns: chat, replySpeaker: speaker, screenAwake: awake)
        )
    }

    /// Up to 10 s, giving way to the work it waits for.
    func wait(_ what: String = "", line: UInt = #line, until done: @escaping @MainActor () -> Bool) async {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while !done(), ContinuousClock.now < deadline { await Task.yield() }
        let isDone = done()
        XCTAssertTrue(isDone, what, line: line)
    }

    func connected(_ computer: Build26VoiceComputer, audio: Build26VoiceAudio = Build26VoiceAudio()) async throws -> (LiveVoiceV2SessionController, Build26Peer) {
        let call = makeCall(computer, audio: audio)
        await call.startBestPcmSession(target: computer.target)
        let peer = try XCTUnwrap(peers.made.last)
        peer.onEvent?(.connected)
        await wait("connected") { call.phase == .listening }
        return (call, peer)
    }

    // MARK: - Choosing the connection (BO-06)

    /// The computer gives itself 35 s to reach the provider (realtime/http.rs), so the phone waits at least as long.
    func testThePhoneWaitsAsLongAsTheComputerMayTake() {
        XCTAssertGreaterThanOrEqual(LiveVoiceV2Wire.sessionStartTimeoutMs, 35_000)
    }

    func testLocalSpeechNeverReplacesAnOfferedLiveProvider() async {
        for live in [LiveVoiceV2Transport.codexWebrtc, .openaiWebrtc] {
            let computer = Build26VoiceComputer([.localStt, live])
            let call = makeCall(computer)
            await call.startBestPcmSession(target: computer.target)
            XCTAssertFalse(computer.requests.value.contains { $0.media.transport == .localStt }, "\(live)")
            await call.endSession()
        }
    }

    // MARK: - A locked phone (D2-NEW-08)

    func testLockingThePhoneMutesTheCallAndKeepsIt() async throws {
        let computer = Build26VoiceComputer([.geminiPcm])
        let audio = Build26VoiceAudio()
        let call = makeCall(computer, audio: audio)
        await call.startBestPcmSession(target: computer.target)
        let socket = try XCTUnwrap(computer.sockets.value.last)
        await call.handleBackgroundTransition()
        XCTAssertTrue(call.phase.isActiveSession, "\(call.phase)")
        XCTAssertEqual(audio.muted.value.last, true, "Nothing is heard while the phone is locked")
        XCTAssertTrue(socket.controls("stop").isEmpty)
        XCTAssertTrue(socket.closes.value.isEmpty)
        await call.endSession()
    }

    // MARK: - Voice settings (D2-NEW-49)

    func testVoiceSettingsAreNotSavedBeforeTheyLoaded() async {
        let computer = Build26VoiceComputer([])
        let model = LiveVoiceByokViewModel(client: computer, environmentID: "env-1")
        await model.selectHearingProvider(.local)
        await model.selectSpeakingProvider(.auto)
        await model.selectVoice(provider: .openai, voiceID: "cedar")
        await model.selectModel(provider: .openai, modelID: "gpt-realtime")
        XCTAssertEqual(computer.savedSettings.value.count, 0, "Saving now would replace the voices and models kept there")
        await model.load()
        await model.selectVoice(provider: .openai, voiceID: "cedar")
        XCTAssertEqual(computer.savedSettings.value.last?.voices["openai"], "cedar")
        XCTAssertEqual(computer.savedSettings.value.last?.models["gemini"], "kept-model")
    }

    // MARK: - Silence replies (D2-NEW-48)

    #if os(macOS)
    func testTheCallOffersToSilenceReplies() async {
        let computer = Build26VoiceComputer([.geminiPcm])
        let call = makeCall(computer)
        await call.startBestPcmSession(target: computer.target)
        let screen = Build25Screen(LiveVoiceV2OverlayView(
            controller: call, byokViewModel: LiveVoiceByokViewModel(client: computer, environmentID: "env-1"),
            target: computer.target, onDismiss: {}
        ), size: CGSize(width: 390, height: 900))
        defer { screen.close() }
        XCTAssertTrue(screen.labels.contains("Silence replies"), "\(screen.labels)")
        await call.endSession()
    }
    #endif
}
