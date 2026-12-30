import XCTest
@testable import GoatMobileiOSCore

/// A call over local speech gets its answers from the chat (D2-NEW-06).
extension Build26LiveVoiceWebRTCTests {

    // MARK: - Reading the answer from the chat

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
