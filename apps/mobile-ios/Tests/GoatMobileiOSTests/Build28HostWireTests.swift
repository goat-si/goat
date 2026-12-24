import XCTest
@testable import GoatMobileiOSCore

/// Build 28: what a computer says about its open tabs and requests, when the phone hears it from more than one side.
@MainActor
final class Build28HostWireTests: XCTestCase {
    // MARK: - Browser tabs (P1-1)

    private func owner(_ broker: LivePreviewRelayBroker, _ tab: String, _ sequence: Int, sub: String) {
        broker.handleFrame("browser_tab_owner", root: [
            "type": "browser_tab_owner", "subId": sub, "threadId": "thr", "tabId": tab, "owner": "agent", "sequence": sequence, "closed": false,
        ], environmentID: "env")
    }

    private func endMarker(_ broker: LivePreviewRelayBroker, sub: String, _ fields: [String: Any]) {
        broker.handleFrame(
            "browser_tab_owners_caught_up", root: ["subId": sub, "threadId": "thr", "ownerEpoch": "e"].merging(fields) { $1 }, environmentID: "env"
        )
    }

    private func tabs(_ broker: LivePreviewRelayBroker) -> [String] {
        broker.browserTabs(environmentID: "env", rawThreadID: "thr").map(\.id).sorted()
    }

    /// The host leaves `tabsComplete` out while its list may be short: just after its start, or with a desktop that sent no list.
    func testAnIncompleteTabListRemovesNothing() {
        for fields in [[:], ["tabsComplete": false], ["tabsComplete": NSNull()]] as [[String: Any]] {
            let broker = LivePreviewRelayBroker()
            owner(broker, "headless", 1, sub: "s1")
            owner(broker, "desktop", 2, sub: "s1")
            owner(broker, "desktop", 2, sub: "s2")
            endMarker(broker, sub: "s2", fields)
            XCTAssertEqual(tabs(broker), ["desktop", "headless"], "\(fields)")
            endMarker(broker, sub: "s3", fields)
            XCTAssertEqual(tabs(broker), ["desktop", "headless"], "a list without names, \(fields)")
        }
    }

    /// Names from an incomplete list say nothing about the complete one after it.
    func testAnEndMarkerAlwaysStartsTheNamesOver() {
        let broker = LivePreviewRelayBroker()
        owner(broker, "a", 1, sub: "s")
        owner(broker, "b", 2, sub: "s")
        endMarker(broker, sub: "s", [:])
        owner(broker, "b", 2, sub: "s")
        endMarker(broker, sub: "s", ["tabsComplete": true])
        XCTAssertEqual(tabs(broker), ["b"], "a was named only before the first end marker")
    }

    /// One list can be behind another. Its old record of an open tab still says that the tab is open.
    func testAnOldRecordStillNamesItsTab() {
        let broker = LivePreviewRelayBroker()
        owner(broker, "a", 7, sub: "s1")
        owner(broker, "a", 6, sub: "s2")
        endMarker(broker, sub: "s2", ["tabsComplete": true])
        XCTAssertEqual(tabs(broker), ["a"])
    }

    // MARK: - One request from its owner and from a hub (P1-2)

    private static let thread = "thr-worker"

    /// A phone paired to the computer that asks and to a hub that repeats its requests.
    private struct Pair {
        let stack: Build27LiveStack

        @MainActor static func make() async throws -> Pair {
            let stack = try await Build27LiveStack.make(["env-owner", "env-hub"])
            stack.bridge.rpcResponder = { _, _ in (true, "{}", nil) }
            return Pair(stack: stack)
        }

        @MainActor func list(_ environment: String, _ items: [[String: Any]]) async {
            stack.emit(environment, ["type": "inbox", "items": items])
            await stack.client.waitForDrainIdle()
        }

        /// What the last answer said, and the socket it went to.
        @MainActor func lastAnswer() throws -> (params: [String: Any], socket: String) {
            let sent = try XCTUnwrap(stack.bridge.recordedRPCs.last { $0.method == "resolve_request" })
            return (try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sent.paramsJSON)), sent.socketID)
        }
    }

    private func question(_ id: String) -> [String: Any] {
        [
            "id": "pending:\(Self.thread):\(id)", "source": "pending_request", "kind": "question", "status": "open", "title": "Which database?",
            "from": ["threadId": Self.thread], "dock": ["threadId": Self.thread, "requestId": id],
            "pending": ["threadId": Self.thread, "requestId": id, "questions": [[
                "id": "q-db", "header": "DB", "question": "Which database?",
                "options": [["label": "Postgres", "description": ""], ["label": "SQLite", "description": ""]],
            ] as [String: Any]]] as [String: Any],
            "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-24T00:00:00Z",
        ]
    }

    private func decision(_ id: String) -> [String: Any] {
        [
            "id": "decision:\(Self.thread):\(id)", "source": "decision", "kind": "decision", "status": "open", "title": "Ship it?",
            "from": ["threadId": Self.thread], "dock": ["threadId": Self.thread, "requestId": id],
            "options": [["id": "opt-ship", "label": "Ship"], ["id": "opt-wait", "label": "Wait"]],
            "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-24T00:00:00Z",
        ]
    }

    /// The hub names the request and leaves its question and options out.
    private func summary(_ kind: String, _ id: String) -> [String: Any] {
        var wire = Build27InboxHost.summary(kind, kind)
        wire["machine"] = ["nodeId": "node-env-owner", "name": "env-owner"]
        wire["dock"] = ["threadId": Self.thread, "requestId": id]
        return wire
    }

    func testTheOwnersOwnQuestionAnswersANotificationReply() async throws {
        for hubLast in [false, true] {
            let pair = try await Pair.make()
            if hubLast { await pair.list("env-owner", [question("req-1")]) }
            await pair.list("env-hub", [summary("question", "req-1")])
            if !hubLast { await pair.list("env-owner", [question("req-1")]) }
            XCTAssertEqual(pair.stack.client.frames.inboxResolutionMeta(for: "req-1")?.firstQuestionID, "q-db", "hub last: \(hubLast)")

            try await pair.stack.client.answerDecision(decisionID: "req-1", answer: "Postgres")
            let sent = try pair.lastAnswer()
            XCTAssertEqual(sent.params["answers"] as? [String: String], ["q-db": "Postgres"], "hub last: \(hubLast)")
            XCTAssertEqual(sent.socket, pair.stack.sockets["env-owner"], "the computer that asks gets the answer")
            XCTAssertNil(sent.params["machine"])
        }
    }

    func testAnOptionOfTheOwnersDecisionIsPickedByItsId() async throws {
        for hubLast in [false, true] {
            let pair = try await Pair.make()
            if hubLast { await pair.list("env-owner", [decision("req-2")]) }
            await pair.list("env-hub", [summary("decision", "req-2")])
            if !hubLast { await pair.list("env-owner", [decision("req-2")]) }

            try await pair.stack.client.answerDecision(decisionID: "req-2", answer: "ship")
            let sent = try pair.lastAnswer().params
            XCTAssertEqual(sent["outcome"] as? String, "decided", "hub last: \(hubLast)")
            XCTAssertEqual(sent["optionId"] as? String, "opt-ship", "hub last: \(hubLast)")
        }
    }

    /// The phone lost its own connection to the computer that asks. The hub lists the request without its question, so the phone
    /// reads the thread through the hub and answers the same way.
    func testTheHubCarriesTheAnswerWhileTheOwnerIsAway() async throws {
        let asked = try XCTUnwrap((question("req-1")["pending"] as? [String: Any])?["questions"])
        let log: [[String: Any]] = [
            ["seq": 1, "at": "2026-12-24T00:00:00Z", "type": "item.completed", "runId": "run-1",
             "item": ["type": "user_input_request", "id": "item-1", "questions": asked] as [String: Any]],
            ["seq": 2, "at": "2026-12-24T00:00:00Z", "type": "request.opened", "requestId": "req-1", "runId": "run-1", "itemId": "item-1",
             "kind": "question", "summary": "Which database?"],
        ]
        let page = LiveGoatCoreClientProjections.encodeJSON(["page": ["threadId": Self.thread, "lines": log, "hasMore": false] as [String: Any]])
        for hubLast in [false, true] {
            let pair = try await Pair.make()
            pair.stack.bridge.rpcResponder = { method, _ in (true, method == "read_page" ? page : "{}", nil) }
            if hubLast { await pair.list("env-owner", [question("req-1")]) }
            await pair.list("env-hub", [summary("question", "req-1")])
            if !hubLast { await pair.list("env-owner", [question("req-1")]) }
            pair.stack.bridge.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(
                environmentID: "env-owner", socketID: pair.stack.sockets["env-owner"] ?? "", state: "closed", detail: nil
            )], hasMore: false))
            await pair.stack.client.waitForDrainIdle()

            try await pair.stack.client.answerDecision(decisionID: "req-1", answer: "Postgres")
            let read = try XCTUnwrap(pair.stack.bridge.recordedRPCs.last { $0.method == "read_page" })
            XCTAssertEqual(read.socketID, pair.stack.sockets["env-hub"], "hub last: \(hubLast)")
            let sent = try pair.lastAnswer()
            XCTAssertEqual(sent.socket, pair.stack.sockets["env-hub"], "hub last: \(hubLast)")
            XCTAssertEqual((sent.params["machine"] as? [String: Any])?["nodeId"] as? String, "node-env-owner")
            XCTAssertEqual(sent.params["answers"] as? [String: String], ["q-db": "Postgres"], "hub last: \(hubLast)")
        }
    }

    /// Each computer's list replaces only what that computer said before.
    func testAListOfOneComputerNeverErasesTheRecordOfAnother() async throws {
        let pair = try await Pair.make(), frames = pair.stack.client.frames
        await pair.list("env-owner", [question("req-1")])
        await pair.list("env-hub", [summary("question", "req-1")])
        await pair.list("env-hub", [])
        XCTAssertEqual(frames.inboxResolutionMeta(for: "req-1")?.firstQuestionID, "q-db", "the hub no longer lists it")

        await pair.list("env-hub", [summary("question", "req-1")])
        await pair.list("env-owner", [])
        let left = try XCTUnwrap(frames.inboxResolutionMeta(for: "req-1"), "the hub still lists it")
        XCTAssertEqual(left.environmentID, "env-hub")
        XCTAssertNil(left.firstQuestionID)

        await pair.list("env-owner", [question("req-1")])
        frames.clearEnvironment("env-hub")
        XCTAssertEqual(frames.inboxResolutionMeta(for: "req-1")?.environmentID, "env-owner", "the phone was unpaired from the hub")
        frames.clearEnvironment("env-owner")
        XCTAssertNil(frames.inboxResolutionMeta(for: "req-1"))
    }

    /// A request id can repeat on an unrelated thread. The id alone is then no answer to which one is meant, so nothing is sent.
    func testAnEqualRequestIdOfAnotherThreadIsNeverGuessed() async throws {
        let pair = try await Pair.make()
        await pair.list("env-owner", [question("1")])
        var other = summary("question", "1")
        other["from"] = ["threadId": "thr-other"]
        other["dock"] = ["threadId": "thr-other", "requestId": "1"]
        await pair.list("env-hub", [other])
        XCTAssertNil(pair.stack.client.frames.inboxResolutionMeta(for: "1"))
        do {
            try await pair.stack.client.answerDecision(decisionID: "1", answer: "Postgres")
            XCTFail("two threads have this request id")
        } catch let error as InboxAnswerError {
            XCTAssertEqual(error.refusal, .Ambiguous)
        }
        XCTAssertFalse(pair.stack.bridge.recordedRPCs.contains { $0.method == "resolve_request" })

        let named = InboxAnswerRef(environmentID: "env-owner", threadID: Self.thread, requestID: "1").decisionID
        try await pair.stack.client.answerDecision(decisionID: named, answer: "Postgres")
        let sent = try pair.lastAnswer()
        XCTAssertEqual(sent.params["threadId"] as? String, Self.thread)
        XCTAssertEqual(sent.socket, pair.stack.sockets["env-owner"])
    }

    // MARK: - Titles from the feed, per machine (P2-5)

    private let here = TurnThreadCardsContext(threadID: "env::thr_here", environmentID: "env", machineNodeID: "node-1", machineName: "Studio")

    private func card(_ title: String?, host: String? = nil, node: String? = nil, placed: Bool = true) -> ThreadFeedTurnThreadCard {
        ThreadFeedTurnThreadCard(threadID: "thr_same", title: title, childKind: .subthread, hostLabel: host, nodeID: node, placed: placed)
    }

    private func index(_ cards: [ThreadFeedTurnThreadCard]) -> CrossThreadTitleIndex {
        CrossThreadTitleIndex(entries: cards.enumerated().map { offset, card in
            .activity(ThreadFeedActivity(
                id: "a\(offset)", createdAt: Date(timeIntervalSince1970: 0), runID: nil, kind: .dynamicTool, lifecycle: .completed,
                turnThreadCards: [card]
            ))
        }, context: here)
    }

    func testTwoMachinesWithOneThreadIdKeepTheirOwnTitles() {
        let titles = index([card("On A", host: "Alpha", node: "node-a"), card("On B", host: "Beta", node: "node-b")])
        XCTAssertEqual(titles.title(for: card(nil, node: "node-a")), "On A")
        XCTAssertEqual(titles.title(for: card(nil, node: "node-b")), "On B")
        XCTAssertEqual(titles.title(for: card(nil, host: "alpha")), "On A", "a name counts when no id is there")
        XCTAssertEqual(titles.title(of: "thr_same", machines: ["Beta (node-b)"]), "On B")
        XCTAssertEqual(titles.title(of: "goat2-remote:node-a:thr_same"), "On A")
        XCTAssertNil(titles.title(for: card(nil, node: "node-c")), "a third machine has a thread of its own")
        XCTAssertNil(titles.title(for: card(nil)), "so has this one")
        XCTAssertNil(titles.title(of: "thr_same"), "nobody said which of the two it is")
    }

    func testOnlyAnUnknownMachineFallsBackToTheThreadId() {
        let one = index([card("On A", host: "Alpha", node: "node-a")])
        XCTAssertEqual(one.title(of: "thr_same"), "On A", "the machine is unknown and the feed knows one thread")
        XCTAssertEqual(one.title(for: card(nil, placed: false)), "On A", "the host did not say where")
        XCTAssertNil(one.title(for: card(nil, node: "node-b")))
        let unsaid = index([card("Somewhere", placed: false)])
        XCTAssertEqual(unsaid.title(for: card(nil, node: "node-b")), "Somewhere", "the feed did not say where")
    }

    /// A launch here names no machine, a later send names this one by id or by name.
    func testThisMachineIsOneMachineHoweverItIsNamed() {
        for named in [card("Fix login"), card("Fix login", node: "node-1"), card("Fix login", host: "studio")] {
            let titles = index([named])
            for asked in [card(nil), card(nil, host: "Studio"), card(nil, node: "node-1")] {
                XCTAssertEqual(titles.title(for: asked), "Fix login", "\(named) \(asked)")
            }
            XCTAssertEqual(titles.title(of: "thr_same", machines: ["env"]), "Fix login")
            XCTAssertNil(titles.title(for: card(nil, node: "node-b")), "\(named)")
        }
    }

    func testTheLaterTitleOfOneMachineWins() {
        let titles = index([card("Old", node: "node-a"), card("Other", node: "node-b"), card("New", node: "node-a")])
        XCTAssertEqual(titles.title(for: card(nil, node: "node-a")), "New")
        XCTAssertEqual(titles.title(for: card(nil, node: "node-b")), "Other")
    }
}
