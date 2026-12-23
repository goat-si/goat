import XCTest
@testable import GoatMobileiOSCore

/// Build 26, thread screen: older messages of a fork, requests a fork inherited, and patient reads (RP-01, D1-NEW-55).
@MainActor
final class Build26ThreadHistoryTests: XCTestCase {
    private nonisolated static func json(_ value: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(value) }

    private nonisolated static func fork(_ parent: [[String: Any]], through: Int, own: [[String: Any]], next: [String: Any]?) -> String {
        var history: [String: Any] = ["status": "resolved", "segments": [[
            "threadId": "thr-parent", "epoch": "e1", "through": through, "contextLines": [], "lines": parent,
        ]]]
        history["nextCursor"] = next
        return json(["type": "page", "threadId": "thr-1", "lines": own, "hasMore": false, "inheritedHistory": history])
    }

    /// The fork's own log starts at line 1, and most of the conversation before it is still on the machine.
    func testScrollingUpInAForkGoesOnIntoItsParent() async throws {
        let host = try await SlowNetHost()
        let cursor: [String: Any] = ["v": 1, "threadId": "thr-1", "epoch": "e2", "lineageHash": String(repeating: "a", count: 64), "segment": 0, "through": 1]
        // Both logs count from 1, so the messages differ by id and time.
        var own = SlowNetHost.message(1, "After the fork", user: true)
        own.merge(["at": "2026-12-22T02:00:00Z", "item": ["id": "own", "type": "user_message", "messageId": "own", "text": "After the fork"]]) { _, new in new }
        let newest = Self.fork([SlowNetHost.message(2, "The parent's answer")], through: 2, own: [own], next: cursor)
        let older = Self.fork([SlowNetHost.message(1, "Before the fork", user: true)], through: 1, own: [], next: nil)
        host.bridge.inner.rpcStructuredResponder = { method, params in
            guard method == "read_page" else { return (true, "{}", nil, nil) }
            return (true, LiveGoatCoreClientProjections.parseJSONObject(params)?["inheritedCursor"] == nil ? newest : older, nil, nil)
        }
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        while vm.hasMoreHistory {
            guard await vm.loadOlderHistory() else { break }
        }
        XCTAssertEqual(vm.messages.map(\.body), ["Before the fork", "The parent's answer", "After the fork"])
        XCTAssertFalse(vm.hasMoreHistory)
    }

    /// The parent still waits for this answer. The fork cannot give it, so it does not ask.
    func testAnOpenRequestOfTheParentIsNotAskedInTheFork() async throws {
        let host = try await SlowNetHost()
        var question = SlowNetHost.approval(4)
        question.merge(["requestId": "ask-1", "kind": "question", "questions": [["id": "q", "question": "Which one?"]]]) { _, new in new }
        let settled: [String: Any] = ["seq": 6, "type": "request.resolved", "at": "2026-12-22T01:00:00Z", "requestId": "req-old", "outcome": "accept"]
        var old = SlowNetHost.approval(5)
        old["requestId"] = "req-old"
        let parent = [SlowNetHost.message(2, "The parent's answer"), SlowNetHost.approval(3), question, old, settled]
        let page = Self.fork(parent, through: 6, own: [SlowNetHost.message(1, "After the fork", user: true)], next: nil)
        host.bridge.inner.rpcStructuredResponder = { method, _ in (true, method == "read_page" ? page : "{}", nil, nil) }
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        XCTAssertEqual(ThreadPendingRequests.approvals(in: vm.messages).map(\.decisionID), [])
        XCTAssertTrue(ThreadPendingRequests.questions(in: vm.messages).isEmpty)
        XCTAssertFalse(vm.awaitingQuestionAnswer, "the fork's composer stays open")
        XCTAssertFalse(vm.hasOpenApproval)
        XCTAssertEqual(vm.messages.compactMap(\.inlineApproval).map(\.resolutionLabel), ["Approved"], "a settled one stays as history")

        // Its own request is asked.
        let ownPage = Self.fork([SlowNetHost.message(2)], through: 2, own: [SlowNetHost.message(1), SlowNetHost.approval(2)], next: nil)
        host.bridge.inner.rpcStructuredResponder = { method, _ in (true, method == "read_page" ? ownPage : "{}", nil, nil) }
        await vm.refreshSilently()
        XCTAssertEqual(ThreadPendingRequests.approvals(in: vm.messages).map(\.decisionID), ["req-1"])
    }

    /// Older lines wait as long as the first page does. 15 s was the limit of every request.
    func testOlderLinesWaitAsLongAsTheFirstPage() async throws {
        let host = try await SlowNetHost()
        host.client.threadOpens.timing.pageTimeout = .seconds(30)
        host.client.threadOpens.timing.activePageTimeout = .seconds(60)
        let newest = SlowNetHost.page(SlowNetHost.messages(171...200), hasMore: true), older = SlowNetHost.page(SlowNetHost.messages(101...170), hasMore: true)
        host.bridge.inner.rpcStructuredResponder = { method, params in
            guard method == "read_page" else { return (true, "{}", nil, nil) }
            let before = (LiveGoatCoreClientProjections.parseJSONObject(params)?["before"] as? NSNumber)?.int64Value ?? 0
            return (true, before > 200 ? newest : older, nil, nil)
        }
        _ = try await host.client.readThread(threadID: SlowNetHost.threadID, machineID: "env-1", over: .nothing)
        _ = try await host.client.fillThread(threadID: SlowNetHost.threadID, machineID: "env-1", limit: 70)
        let reads = host.bridge.inner.recordedRPCs.filter { $0.method == "read_page" }.compactMap(\.timeoutMs)
        XCTAssertEqual(reads.count, 2)
        XCTAssertTrue(reads.allSatisfy { $0 >= 60_000 }, "\(reads)")
    }

    /// The background fill and the screen's own can ask for the same lines. The second answer changes nothing.
    func testTheSameOlderPageTwiceKeepsTheWayToOlderMessages() {
        let store = ThreadHistoryPageStore()
        _ = store.mergeLatestPageParsed(scopedThreadID: "t", pageJSON: SlowNetHost.page(SlowNetHost.messages(171...200), hasMore: true))
        let older = SlowNetHost.page(SlowNetHost.messages(101...170), hasMore: true)
        for _ in 0..<2 {
            let merged = store.prependOlderPageParsed(scopedThreadID: "t", requestedBeforeSeq: 171, olderPageJSON: older)
            XCTAssertTrue(merged.page.hasMore)
            XCTAssertEqual(merged.page.oldestSeq, 101)
        }
    }

    /// The card says a question waits and the first page does not hold it. The page shows, and the older lines follow.
    func testAStalledFillDoesNotHoldTheFirstPage() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog([SlowNetHost.approval(1)] + SlowNetHost.messages(2...60))
        host.sendCard(["openAsks": 1])
        host.client.threadOpens.timing.pageTimeout = .seconds(20)
        host.client.threadOpens.timing.activePageTimeout = .seconds(20)
        let vm = host.screen()
        host.bridge.holdsOlderPages = true
        let opening = Task { await vm.load() }
        await eventually("the first page shows") { vm.isDetailLoaded }
        XCTAssertFalse(vm.hasOpenApproval)
        host.bridge.holdsOlderPages = false
        host.bridge.answerHeldPages()
        await opening.value
        await eventually("the question arrives") { vm.hasOpenApproval }
    }
}
