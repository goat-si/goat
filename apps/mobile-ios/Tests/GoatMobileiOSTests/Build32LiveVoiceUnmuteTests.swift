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
}
