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
}
