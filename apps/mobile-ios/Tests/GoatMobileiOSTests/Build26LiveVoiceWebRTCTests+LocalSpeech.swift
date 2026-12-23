import XCTest
@testable import GoatMobileiOSCore

/// A call over local speech gets its answers from the chat (D2-NEW-06).
extension Build26LiveVoiceWebRTCTests {
    private func final(_ segment: String, _ text: String) -> String {
        #"{"kind":"caption","turnId":"t","role":"user","segmentId":"\#(segment)","utteranceId":"u","rev":1,"op":"final","text":"\#(text)"}"#
    }

    func testWhatThePersonSaysIsSentAndTheAnswerIsSpoken() async throws {
        let computer = Build26VoiceComputer([.localStt])
        let audio = Build26VoiceAudio()
        let chat = Build26Chat()
        let call = makeCall(computer, audio: audio, chat: chat)
        await call.startBestPcmSession(target: computer.target)
        let socket = try XCTUnwrap(computer.sockets.value.last)
        socket.frame(1, final("s1", "How are the tests?"))
        await wait { chat.asked == ["How are the tests?"] }
        await wait("The phone would hear itself") { audio.muted.value.last == true }
        XCTAssertEqual(call.phase, .thinking)
        chat.say("All")
        XCTAssertEqual(call.transcriptSegments.map(\.text), ["How are the tests?", "All"])
        socket.frame(2, final("s1", "How are the tests?"))
        speaker.holds = true
        chat.finish("All **green**.")
        await wait { call.phase == .speaking }
        XCTAssertEqual(speaker.spoken, ["All green."])
        XCTAssertEqual(call.transcriptSegments.last?.role, .assistant)
        XCTAssertTrue(call.canBargeIn)
        await call.bargeIn()
        await wait { call.phase == .listening && audio.muted.value.last == false }
        XCTAssertEqual(chat.asked.count, 1, "A repeated caption is not said twice")
        await call.endSession()
    }

    func testASilencedCallShowsTheAnswerWithoutSpeaking() async throws {
        let computer = Build26VoiceComputer([.localStt])
        let chat = Build26Chat()
        let call = makeCall(computer, chat: chat)
        await call.startBestPcmSession(target: computer.target)
        await call.toggleReplySilence()
        computer.sockets.value.last?.frame(1, final("s1", "Hi"))
        await wait { chat.asked.count == 1 }
        chat.finish("Hello")
        await wait { call.phase == .listening && call.transcriptSegments.count == 2 }
        XCTAssertEqual(speaker.spoken, [])
        await call.endSession()
    }

    func testAMessageThatCannotBeSentEndsTheCallInWords() async throws {
        let computer = Build26VoiceComputer([.localStt])
        let chat = Build26Chat()
        chat.failure = GoatCoreError.environmentOffline(environmentID: "env-1")
        let call = makeCall(computer, chat: chat)
        await call.startBestPcmSession(target: computer.target)
        computer.sockets.value.last?.frame(1, final("s1", "Hi"))
        await wait { call.phase == .error }
        XCTAssertEqual(call.errorCause, .hostOffline)
    }

    func testAProviderThatAnswersItselfIsNotAnsweredTwice() async throws {
        let computer = Build26VoiceComputer([.geminiPcm])
        let chat = Build26Chat()
        let call = makeCall(computer, chat: chat)
        await call.startBestPcmSession(target: computer.target)
        computer.sockets.value.last?.frame(1, final("s1", "Hi"))
        await wait { call.transcriptSegments.count == 1 }
        XCTAssertEqual(chat.asked, [])
        await call.endSession()
    }

    // MARK: - Reading the answer from the chat

    private typealias Line = LiveVoiceChatView.Line

    private func ask(_ pages: [LiveVoiceChatView], id: String? = "m2") async throws -> (answer: String?, partials: [String], sent: [String]) {
        var pages = pages[...]
        var partials: [String] = [], sent: [String] = []
        var clock = Date(timeIntervalSince1970: 0)
        let turns = LiveVoiceChatTurns(
            chat: { _ in .init(load: { pages.count > 1 ? pages.removeFirst() : pages.first! }, send: { sent.append($0); return id }) },
            pause: { _ in clock += 10 }, now: { clock }
        )
        let answer = try await turns.reply(
            to: "Now?", in: LiveVoiceV2Target(environmentID: "e", threadID: "t"), onPartial: { partials.append($0) }
        )
        return (answer, partials, sent)
    }

    func testTheAnswerIsTheOneToThisMessage() async throws {
        let old = [Line(id: "m0", author: .person, text: "Now?"), Line(id: "m1", author: .assistant, text: "Earlier")]
        let mine = Line(id: "m2", author: .person, text: "Now?")
        for id in ["m2", nil] {
            let result = try await ask([
                .init(lines: old, isRunning: false),
                .init(lines: old, isRunning: false),
                .init(lines: old + [mine], isRunning: false),
                .init(lines: old + [mine, Line(id: "m3", author: .assistant, text: "Loo", isStreaming: true)], isRunning: true),
                .init(lines: old + [mine, Line(id: "m3", author: .assistant, text: "Looking"), Line(id: "m4", author: .assistant, text: "Done")], isRunning: true),
                .init(lines: old + [mine, Line(id: "m3", author: .assistant, text: "Looking"), Line(id: "m4", author: .assistant, text: "Done")], isRunning: false),
            ], id: id)
            XCTAssertEqual(result.answer, "Done")
            XCTAssertEqual(result.partials, ["Loo", "Done"])
            XCTAssertEqual(result.sent, ["Now?"])
        }
    }

    func testATurnWithoutWordsAndAChatThatNeverStartsBothEnd() async throws {
        let mine = Line(id: "m2", author: .person, text: "Now?")
        let stopped = try await ask([
            .init(lines: [], isRunning: false), .init(lines: [mine], isRunning: true), .init(lines: [mine], isRunning: false),
        ])
        XCTAssertNil(stopped.answer)
        let silent = try await ask([.init(lines: [], isRunning: false)])
        XCTAssertNil(silent.answer)
    }

    /// The shipping path: the live client's own message call and the page it reads, for a thread and for a bot.
    func testTheLiveClientSendsAndReadsTheAnswer() async throws {
        typealias Bots = Build22BotsFullParityTests
        let hub = try await Bots().hub()
        let sent = Build24Box<String?>(nil)
        hub.answer("send_input") { params in
            sent.value = params["text"] as? String
            return (true, #"{"inputId":"in-1"}"#, nil, nil)
        }
        hub.answer("read_page") { params in
            var lines: [[String: Any]] = []
            if let text = sent.value {
                let at = "2026-12-23T00:00:00Z"
                lines = [
                    ["seq": 1, "at": at, "type": "input.accepted", "inputId": "in-1", "from": ["kind": "user"], "createdBy": "user",
                     "text": text, "mode": "followup", "startsRun": true],
                    ["seq": 2, "at": at, "type": "run.started", "runId": "r1", "inputIds": ["in-1"]],
                    ["seq": 3, "at": at, "type": "input.delivered", "inputId": "in-1", "runId": "r1", "as": "turn", "outcome": "accepted"],
                    ["seq": 4, "at": at, "type": "item.completed", "runId": "r1",
                     "item": ["id": "a1", "type": "assistant_message", "text": "All green.", "status": "completed"]],
                    ["seq": 5, "at": at, "type": "run.finished", "runId": "r1", "outcome": "completed"],
                ]
            }
            let page: [String: Any] = ["type": "page", "threadId": params["threadId"] ?? "", "lines": lines, "hasMore": false]
            return (true, LiveGoatCoreClientProjections.encodeJSON(page), nil, nil)
        }
        let turns = try XCTUnwrap(LiveVoiceChatTurns(client: hub.client))
        for target in [
            LiveVoiceV2Target(environmentID: Bots.hub, threadID: "thr-1"),
            LiveVoiceV2Target(environmentID: Bots.hub, threadID: "thr-helper", botID: "helper"),
        ] {
            sent.value = nil
            let answer = try await turns.reply(to: "How are the tests?", in: target, onPartial: { _ in })
            XCTAssertEqual(answer, "All green.", target.threadID)
            let call = try XCTUnwrap(hub.calls("send_input").last)
            XCTAssertEqual(call["threadId"] as? String, target.threadID)
            XCTAssertEqual(call["text"] as? String, "How are the tests?")
            XCTAssertEqual(call["mode"] as? String, "followup", "Speech never cuts into a running turn")
        }
        XCTAssertEqual(hub.calls("send_input").count, 2)
        XCTAssertNil(LiveVoiceChatTurns(client: Build26VoiceComputer([])), "A client without chats")
    }
}
