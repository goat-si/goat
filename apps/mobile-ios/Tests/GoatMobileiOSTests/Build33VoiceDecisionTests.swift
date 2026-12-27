import XCTest
@testable import GoatMobileiOSCore

/// Build 33, lane L6: an answer in a call counts once the computer has it.
@MainActor
final class Build33VoiceDecisionTests: XCTestCase {
    private final class Socket: LiveVoiceSocketChannel, LiveVoiceSocketChannelFactory, Sendable {
        let refuses = Build24Box(false)
        let sent = Build24Box<[String]>([])
        private let pair = AsyncStream<LiveVoiceSocketEvent>.makeStream()

        var events: AsyncStream<LiveVoiceSocketEvent> { pair.stream }
        func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel { self }
        func sendText(_ text: String) async throws {
            if refuses.value { throw LiveVoiceV2Error.transportUnavailable("refused") }
            sent.value.append(text)
        }
        func sendBinary(_ data: Data) async throws {}
        func close(reason: String) async { pair.continuation.finish() }
        func work(_ request: String, seq: Int) {
            pair.continuation.yield(.text(
                #"{"v":2,"sessionId":"s1","epoch":"e","seq":\#(seq),"scopeRevision":1,"payload":{"kind":"work","jobId":"j-\#(request)","revision":1,"state":"needs_confirmation","targetRef":"thread:thr-a","title":"Send it?","summary":"Send it","links":[],"requestId":"\#(request)","actions":["approve","decline"]}}"#
            ))
        }
        var decisions: [String] { sent.value.filter { $0.contains(#""kind":"decide""#) } }
    }

    private func call() async -> (LiveVoiceV2SessionController, Socket) {
        let computer = Build26VoiceComputer([.geminiPcm]), socket = Socket()
        let call = LiveVoiceV2SessionController(
            client: computer, audioManager: Build26VoiceAudio(), permissionAuthorizer: Build26Microphone(), socketFactory: socket,
            reconnectDelayNanoseconds: 0, isMicrophoneTaken: { _ in false },
            parts: LiveVoiceCallParts(makeRtcPeer: { _ in nil }, replySpeaker: Build26Speaker(), chosenTransport: { nil })
        )
        await call.startBestPcmSession(target: computer.target)
        socket.work("r1", seq: 1)
        socket.work("r2", seq: 2)
        let deadline = ContinuousClock.now + .seconds(10)
        while call.workItems.count < 2, ContinuousClock.now < deadline { await Task.yield() }
        XCTAssertEqual(call.pendingApprovalCount, 2)
        return (call, socket)
    }

    func testAnAnswerThatWasNotSentCanBeGivenAgain() async {
        for approve in [true, false] {
            let (call, socket) = await call()
            socket.refuses.value = true
            await call.decideWork(requestID: "r1", approve: approve)
            XCTAssertEqual(call.pendingApprovalCount, 2, "The call still waits for this answer")
            XCTAssertEqual(call.unsentDecisionIDs, ["r1"], "Only this card says that it was not sent")

            socket.refuses.value = false
            await call.decideWork(requestID: "r1", approve: approve)
            XCTAssertEqual(socket.decisions.count, 1, "The second tap reaches the computer")
            XCTAssertEqual(call.pendingApprovalCount, 1)
            XCTAssertEqual(call.unsentDecisionIDs, [])
            await call.decideWork(requestID: "r1", approve: approve)
            XCTAssertEqual(socket.decisions.count, 1, "A sent answer is not sent twice")
            await call.endSession()
        }
    }

    func testTheNoteSpeaksEveryLanguageOfTheApp() {
        let notes = ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"].map { LiveVoiceUnsentDecisionNote.text(Locale(identifier: $0)) }
        XCTAssertEqual(notes.first, "Not sent. Check the call and try again.")
        XCTAssertEqual(Set(notes).count, 9)
    }
}
