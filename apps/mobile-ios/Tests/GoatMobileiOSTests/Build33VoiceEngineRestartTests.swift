import AVFoundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 33, lane L6: a call whose audio engine does not start again must not look alive.
@MainActor
final class Build33VoiceEngineRestartTests: XCTestCase {
    private struct NoEngine: Error {}

    // MARK: - The audio manager

    func testAFailedRestartIsReportedEveryTimeUntilOneWorks() async throws {
        let fails = Build24Box(false), starts = Build24Box(0)
        let audio = AVFoundationLiveVoiceAudioManager(hardwareMode: .headlessEngine, startEngine: { _ in
            starts.value += 1
            if fails.value { throw NoEngine() }
        })
        try await audio.activateFullDuplex(speakerEnabled: true, onEvent: { _ in })
        fails.value = true
        for _ in 0..<2 {
            do {
                try await audio.recoverFromConfigurationChange()
                XCTFail("The call has no engine, and nobody was told")
            } catch { XCTAssertTrue(error is NoEngine) }
        }
        fails.value = false
        try await audio.recoverFromConfigurationChange()
        XCTAssertEqual(starts.value, 4)
        await audio.enqueueDownlinkPcm16(Data(repeating: 1, count: 640), sampleRateHz: 16_000)
        let pending = await audio.audioDiagnosticsSnapshot().pendingDownlinkBuffers
        XCTAssertEqual(pending, 1, "The reply is heard again")
        await audio.deactivateAndTeardown(reason: .userEnded)
    }

    func testACallWithoutTheEngineHasNothingToRestart() async throws {
        let starts = Build24Box(0)
        let audio = AVFoundationLiveVoiceAudioManager(hardwareMode: .headlessEngine, startEngine: { _ in starts.value += 1 })
        try await audio.activateForWebRTC(speakerEnabled: true, onEvent: { _ in })
        try await audio.recoverFromConfigurationChange()
        XCTAssertEqual(starts.value, 0)
        await audio.deactivateAndTeardown(reason: .userEnded)
    }

    // MARK: - The call

    private final class Audio: LiveVoiceAudioSessionManaging, Sendable {
        let failures = Build24Box(0), restarts = Build24Box(0), activations = Build24Box(0), pauses = Build24Box(0), teardowns = Build24Box(0)
        let interruptsOnFailure = Build24Box(false)
        private let handler = Build24Box<(@Sendable (LiveVoiceAudioEvent) -> Void)?>(nil)

        func emit(_ event: LiveVoiceAudioEvent) { handler.value?(event) }
        func activateFullDuplex(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {
            activations.value += 1
            handler.value = onEvent
        }
        func recoverFromConfigurationChange() async throws {
            // Counted last, so a test that saw the count can change `failures`.
            defer { restarts.value += 1 }
            guard failures.value > 0 else { return }
            failures.value -= 1
            if interruptsOnFailure.value { emit(.interruptionBegan) }
            throw NoEngine()
        }
        func setMuted(_ muted: Bool) async {}
        func setSpeakerEnabled(_ enabled: Bool) async {}
        func cutAssistantPlayback() async {}
        func pauseForInterruption() async { pauses.value += 1 }
        func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async { teardowns.value += 1 }
    }

    private func call(_ audio: Audio) async -> LiveVoiceV2SessionController {
        let computer = Build26VoiceComputer([.geminiPcm])
        let call = LiveVoiceV2SessionController(
            client: computer, audioManager: audio, permissionAuthorizer: Build26Microphone(),
            reconnectDelayNanoseconds: 0, isMicrophoneTaken: { _ in false },
            parts: LiveVoiceCallParts(makeRtcPeer: { _ in nil }, replySpeaker: Build26Speaker(), chosenTransport: { nil })
        )
        await call.startBestPcmSession(target: computer.target)
        XCTAssertEqual(call.phase, .listening)
        return call
    }

    private func wait(_ what: String, line: UInt = #line, until done: @MainActor () -> Bool) async {
        let deadline = ContinuousClock.now + .seconds(10)
        while !done(), ContinuousClock.now < deadline { await Task.yield() }
        XCTAssertTrue(done(), what, line: line)
    }

    func testTheCallTriesAgainAndGoesOn() async {
        let audio = Audio(), call = await call(audio)
        for round in 1...2 {
            audio.failures.value = 2
            audio.emit(.engineConfigurationChanged)
            await wait("the third try works") { audio.restarts.value == 3 * round }
            XCTAssertTrue(call.phase.isActiveSession, "An earlier failure that was repaired does not count")
            XCTAssertNil(call.errorCause)
        }
        await call.endSession()
    }

    func testTheCallEndsAndSaysSoWhenAudioStaysAway() async {
        let audio = Audio(), call = await call(audio)
        audio.failures.value = .max
        audio.emit(.engineConfigurationChanged)
        await wait("the call ends") { call.phase == .error && audio.teardowns.value == 1 }
        XCTAssertEqual(audio.restarts.value, 3)
        XCTAssertEqual(call.errorCause, .micBusy)
        XCTAssertEqual(call.errorCause?.recoveryAction, .retry, "The card offers Try Again")
    }

    /// A phone call takes the audio: the engine fails first and the interruption is told right after.
    func testAnInterruptionPausesTheCallInsteadOfEndingIt() async {
        let audio = Audio(), call = await call(audio)
        audio.failures.value = .max
        audio.interruptsOnFailure.value = true
        audio.emit(.engineConfigurationChanged)
        await wait("paused") { audio.pauses.value == 1 }
        for _ in 0..<500 { await Task.yield() }
        XCTAssertEqual(audio.restarts.value, 1, "Nothing restarts during a phone call")
        XCTAssertTrue(call.phase.isActiveSession)
        audio.emit(.interruptionEnded(shouldResume: true))
        await wait("the call has its audio back") { audio.activations.value == 2 && !call.isAudioPausedForInterruption }
        XCTAssertTrue(call.phase.isActiveSession)
        await call.endSession()
    }
}
