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

    /// A message to a busy chat is listed at once and waits. What the running turn still writes is not its answer.
    func testABusyChatsRunningTurnIsNotTheAnswer() async throws {
        for named in [true, false] {
            func reply(_ id: String, _ text: String, _ run: String) -> Line {
                Line(id: id, author: .assistant, text: text, runID: named ? run : nil)
            }
            let old = [Line(id: "m0", author: .person, text: "Refactor"), reply("a0", "Starting", "r0")]
            let mine = Line(id: "m2", author: .person, text: "Now?"), other = Line(id: "m9", author: .person, text: "And later?")
            let last = reply("a1", "Refactor finished.", "r0")
            func view(_ lines: [Line], _ isRunning: Bool, _ run: String, _ waiting: Set<String> = []) -> LiveVoiceChatView {
                .init(lines: old + lines, isRunning: isRunning, latestRunID: named ? run : nil, waitingIDs: waiting)
            }
            let result = try await ask([
                view([], true, "r0"),
                view([mine], true, "r0", ["m2"]),
                view([mine, last], true, "r0", ["m2"]),
                view([mine, last], false, "r0", ["m2"]),
                view([mine, last], true, "r1"),
                view([mine, last, reply("a2", "All green.", "r1")], false, "r1"),
            ])
            XCTAssertEqual(result.answer, "All green.", "named \(named)")
            XCTAssertEqual(result.partials, ["All green."], "named \(named)")

            // Another message waits behind this one, so it is listed before this one's answer.
            let queue = try await ask([
                view([], false, "r0"),
                view([mine, other], true, "r1", ["m9"]),
                view([mine, other, reply("a2", "Loo", "r1")], true, "r1", ["m9"]),
                view([mine, other, reply("a2", "Looks good.", "r1")], true, "r1", ["m9"]),
                view([mine, other, reply("a2", "Looks good.", "r1"), reply("a3", "Later then.", "r2")], true, "r2"),
            ])
            XCTAssertEqual(queue.answer, "Looks good.", "named \(named)")
        }
    }

    /// Every turn writes its live text into a row of the same name.
    func testTheLiveTextOfAnEarlierTurnDoesNotHideThisOnes() async throws {
        let mine = Line(id: "m2", author: .person, text: "Now?")
        func tail(_ text: String) -> Line { Line(id: "streaming-tail", author: .assistant, text: text, isStreaming: true) }
        let result = try await ask([
            .init(lines: [tail("Refac")], isRunning: true),
            .init(lines: [mine, tail("Refactor")], isRunning: true, waitingIDs: ["m2"]),
            .init(lines: [mine, tail("All")], isRunning: true),
            .init(lines: [mine, Line(id: "a2", author: .assistant, text: "All green.")], isRunning: false),
        ])
        XCTAssertEqual(result.partials, ["All", "All green."])
        XCTAssertEqual(result.answer, "All green.")
    }

    func testWhatIsSaidAsTheCallGoesQuietIsNotSent() async throws {
        for locks in [true, false] {
            let computer = Build26VoiceComputer([.localStt])
            let chat = Build26Chat()
            let call = makeCall(computer, chat: chat)
            await call.startBestPcmSession(target: computer.target)
            if locks { await call.handleBackgroundTransition() } else { await call.setMuted(true) }
            computer.sockets.value.last?.frame(1, final("s1", "Delete the branch"))
            await wait { call.transcriptSegments.count == 1 }
            if locks { await call.handleForegroundTransition() } else { await call.setMuted(false) }
            computer.sockets.value.last?.frame(2, final("s1", "Delete the branch"))
            computer.sockets.value.last?.frame(3, final("s2", "Hello"))
            await wait { !chat.asked.isEmpty }
            XCTAssertEqual(chat.asked, ["Hello"], "locks \(locks)")
            await call.endSession()
        }
    }

    func testAPhoneCallThatInterruptsIsNotTalkedOver() async throws {
        let computer = Build26VoiceComputer([.localStt])
        let chat = Build26Chat()
        let call = makeCall(computer, chat: chat)
        await call.startBestPcmSession(target: computer.target)
        computer.sockets.value.last?.frame(1, final("s1", "Hi"))
        await wait { !chat.asked.isEmpty }
        await call.handleAudioInterruption(began: true, shouldResume: false)
        chat.finish("Hello")
        await wait { call.transcriptSegments.last?.text == "Hello" && call.phase == .listening }
        XCTAssertEqual(speaker.spoken, [])
        await call.endSession()
    }

    func testAnswersStayWithTheirQuestionsAcrossAReconnect() async throws {
        let computer = Build26VoiceComputer([.localStt])
        let chat = Build26Chat()
        let call = makeCall(computer, chat: chat)
        await call.startBestPcmSession(target: computer.target)
        computer.sockets.value.last?.frame(1, final("s1", "First?"))
        await wait { chat.asked.count == 1 }
        computer.sockets.value.last?.drop()
        await wait { call.reconnectCount == 1 }
        chat.finish("One.")
        await wait { call.phase == .listening }
        computer.sockets.value.last?.frame(1, final("s1", "Second?"))
        await wait { chat.asked.count == 2 }
        chat.finish("Two.")
        await wait { call.transcriptSegments.count == 4 }
        XCTAssertEqual(call.transcriptSegments.map(\.text), ["First?", "One.", "Second?", "Two."])
        await call.endSession()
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

    /// The same path while the chat is busy, from the log the computer keeps.
    func testTheLiveClientWaitsForItsOwnTurn() async throws {
        typealias Bots = Build22BotsFullParityTests
        let hub = try await Bots().hub()
        let reads = Build24Box(0), isSent = Build24Box(false), notifies = Build24Box(false), round = Build24Box(0)
        hub.answer("send_input") { _ in
            isSent.value = true
            return (true, #"{"inputId":"in-1"}"#, nil, nil)
        }
        hub.answer("read_page") { params in
            func line(_ seq: Int, _ type: String, _ more: [String: Any]) -> [String: Any] {
                ["seq": seq, "at": "2026-12-23T00:00:00Z", "type": type].merging(more) { first, _ in first }
            }
            func said(_ seq: Int, _ run: String, _ text: String) -> [String: Any] {
                if notifies.value { return line(seq, "user.notified", ["runId": run, "kind": "result", "text": text]) }
                return line(seq, "item.completed", ["runId": run, "item": ["id": "a\(seq)", "type": "assistant_message", "text": text, "status": "completed"]])
            }
            func input(_ seq: Int, _ id: String, _ text: String, starts: Bool) -> [String: Any] {
                line(seq, "input.accepted", ["inputId": id, "from": ["kind": "user"], "createdBy": "user", "text": text, "mode": "followup", "startsRun": starts])
            }
            func delivered(_ seq: Int, _ id: String, _ run: String) -> [String: Any] {
                line(seq, "input.delivered", ["inputId": id, "runId": run, "as": "turn", "outcome": "accepted"])
            }
            // Long turns: the start of each, and the message itself, leave the newest page before the turn ends.
            func work(_ first: Int, _ run: String) -> [[String: Any]] {
                (first..<(first + 120)).map { seq in
                    line(seq, "item.completed", ["runId": run, "item": ["id": "c\(seq)", "type": "command_execution", "command": "ls", "status": "completed"]])
                }
            }
            let log: [[String: Any]] = [
                input(1, "in-0", "Refactor", starts: true), line(2, "run.started", ["runId": "r0", "inputIds": ["in-0"]]), delivered(3, "in-0", "r0"),
                input(4, "in-1", "How are the tests?", starts: false),
            ] + work(5, "r0") + [
                said(125, "r0", "Refactor finished."), line(126, "run.finished", ["runId": "r0", "outcome": "completed"]),
                line(127, "run.started", ["runId": "r1", "inputIds": ["in-1"]]), delivered(128, "in-1", "r1"), said(129, "r1", "Let me look."),
            ] + work(130, "r1") + [
                said(250, "r1", "All green."), line(251, "run.finished", ["runId": "r1", "outcome": "completed"]),
            ]
            if isSent.value { reads.value += 1 }
            // Every line near a change of turns, larger steps through the work.
            let steps = [4, 60, 118, 124, 125, 126, 127, 128, 129, 130, 190, 240, 249, 250, 251]
            let shown = isSent.value ? steps[min(steps.count - 1, reads.value - 1)] : 3
            let page: [String: Any] = [
                "type": "page", "threadId": params["threadId"] ?? "", "lines": Array(log.prefix(shown).suffix(100)), "hasMore": shown > 100,
                // Each round writes the log of the thread anew.
                "epoch": "e\(round.value)",
            ]
            return (true, LiveGoatCoreClientProjections.encodeJSON(page), nil, nil)
        }
        let client: LiveGoatCoreClient = hub.client
        let bot = LiveVoiceV2Target(environmentID: Bots.hub, threadID: "thr-helper", botID: "helper")
        // A bot also speaks to the person through a notice in place of a message.
        for (target, isNotice) in [(LiveVoiceV2Target(environmentID: Bots.hub, threadID: "thr-1"), false), (bot, false), (bot, true)] {
            isSent.value = false
            round.value += 1
            reads.value = 0
            notifies.value = isNotice
            let turns = try XCTUnwrap(LiveVoiceChatTurns(client: client, pause: { _ in await Task.yield() }))
            var partials: [String] = []
            let answer = try await turns.reply(to: "How are the tests?", in: target, onPartial: { partials.append($0) })
            XCTAssertEqual(answer, "All green.", target.threadID)
            XCTAssertEqual(partials.last, "All green.", target.threadID)
            XCTAssertFalse(partials.contains("Refactor finished."), "\(target.threadID) \(partials)")
        }
    }
}
