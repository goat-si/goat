import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The background fill of the main list, with a scripted host. Which page comes next is the core's part and scripted here.
@MainActor
final class MainListFillTests: XCTestCase {
    private typealias Host = LaunchedHost

    /// Hands out the given reads, one for each call of `nextReads`.
    final class Script: MainListFillPlanner, @unchecked Sendable {
        private let lock = NSLock()
        private let reads: [MainListRead]
        private var queue: [MainListRead] = [], ends: Set<UInt64>, fails: [UInt64] = [], begins = 0
        var fill = MainListFill()

        init(_ reads: [MainListRead], ends: Set<UInt64>) { (self.reads, self.ends) = (reads, ends) }
        var began: Int { lock.withLock { begins } }
        var failed: [UInt64] { lock.withLock { fails } }
        func begin() { lock.withLock { begins += 1; queue = reads } }
        func nextReads() -> [MainListRead] { lock.withLock { queue.isEmpty ? [] : [queue.removeFirst()] } }
        func finish(_ token: UInt64, cardPageJSON: String) -> Bool { lock.withLock { ends.contains(token) } }
        func fail(_ token: UInt64) { lock.withLock { fails.append(token) } }
        func retry() { lock.withLock { queue = reads } }
        func more() { lock.withLock { queue = reads } }
        func state(nodeID: String?, isWholeHost: Bool) -> MainListFill { fill }
    }

    private func read(_ token: UInt64, project: String = "p1", before: String? = nil) -> MainListRead {
        MainListRead(token: token, groupKey: "project:\(project)", projectID: project,
                     projectPageJSON: "{\"kind\":\"group\",\"groupKey\":\"project:\(project)\",\"limit\":100,\"before\":\(before.map { "\"\($0)\"" } ?? "null")}")
    }

    private func card(_ id: String, running: Bool = false, title: String? = nil, pinned: Bool = false) -> [String: Any] {
        var card = Host.card(id, running: running).merging(["projectId": "p1"]) { $1 }
        if let title { card["title"] = title }
        if pinned { card["pinnedAt"] = "2026-12-24T08:00:00Z" }
        return card
    }

    private func connect(_ script: Script) async throws -> Host {
        let host = try await Host.connect { client, _ in client.frames.mainListFills.makePlanner = { _ in script } }
        await host.sayHello(Host.newHost)
        return host
    }

    private func answer(_ host: Host, _ cards: [[String: Any]]) async {
        await host.emit(["type": "cards_changed", "subId": "cards", "cards": cards])
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
    }

    private func requests(_ host: Host) -> [[String: Any]] {
        host.frames("subscribe_cards").filter { ($0["subId"] as? String)?.hasPrefix(LiveMainListReads.subIDPrefix) == true }
    }

    private func shown(_ host: Host) -> Set<String> {
        Set(host.client.frames.liveThreads().map { HostScopedThreadID.rawThreadID(from: $0.id) })
    }

    func testTheFillStartsAfterTheAnswerAndItsThreadsAreListed() async throws {
        let host = try await connect(Script([read(1), read(2, before: "c1")], ends: [2]))
        await host.emit(["type": "cards_changed", "subId": "cards", "cards": [card("active", running: true)]])
        XCTAssertTrue(requests(host).isEmpty, "the first answer goes first")
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        let first = try XCTUnwrap(requests(host).first)
        XCTAssertEqual((first["projectPage"] as? [String: Any])?["limit"] as? Int, 100)
        XCTAssertEqual(first["includeRemote"] as? Bool, false)

        try await host.answer(first, cards: (0..<30).map { card("a\($0)") }, before: "c1", remaining: 6)
        XCTAssertEqual(shown(host).count, 31)
        XCTAssertEqual(requests(host).count, 2, "the next page follows by itself")
        try await host.answer(requests(host)[1], cards: (0..<6).map { card("b\($0)") }, before: nil, remaining: 0)
        XCTAssertEqual(shown(host).count, 37)
        XCTAssertEqual(host.frames("unsubscribe").count, 2)
    }

    func testAnAnswerThatEndsTwiceFillsOnce() async throws {
        let script = Script([read(1)], ends: [1])
        let host = try await connect(script)
        await answer(host, [])
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        XCTAssertEqual(script.began, 1)
        XCTAssertEqual(requests(host).count, 1)
    }

    func testAFailedPageRemovesNothingAndRetryReadsAgain() async throws {
        let script = Script([read(1)], ends: [1])
        let host = try await connect(script)
        await answer(host, [card("kept")])
        let subID = try XCTUnwrap(requests(host).first?["subId"] as? String)
        await host.emit(["type": "error", "subId": subID, "code": "bad_frame", "message": "no"])
        XCTAssertEqual(script.failed, [1])
        XCTAssertEqual(shown(host), ["kept"])
        host.client.retryMainListFill()
        XCTAssertEqual(requests(host).count, 2)
    }

    func testAfterAReconnectTheRowsStayUntilTheirGroupWasReadToItsEnd() async throws {
        let host = try await connect(Script([read(1)], ends: [1]))
        await answer(host, [])
        try await host.answer(requests(host)[0], cards: ["old", "gone", "pinned", "open"].map { card($0, pinned: $0 == "pinned") }, before: nil, remaining: 0)
        XCTAssertEqual(shown(host), ["old", "gone", "pinned", "open"])

        await host.goAway()
        let next = await host.connectAgain()
        await next.sayHello(Host.newHost)
        await answer(next, [])
        XCTAssertEqual(shown(next), ["old", "gone", "pinned", "open"], "an answer without them says nothing about quiet rows")
        let again = try XCTUnwrap(requests(next).last)
        // "gone" is not on the page. "new" arrives live while the page is on its way.
        await next.emit(["type": "card_changed", "subId": "cards", "card": card("new")])
        try await next.answer(again, cards: [card("old", title: "Renamed"), card("open")], before: nil, remaining: 0)
        XCTAssertEqual(shown(next), ["old", "pinned", "open", "new"])
        XCTAssertEqual(next.client.frames.liveThreads().first { $0.id == Host.scoped("old") }?.title, "Renamed")
    }

    func testAThreadThatFinishedMeanwhileStopsRunningAtOnce() async throws {
        let host = try await connect(Script([read(1)], ends: [1]))
        await answer(host, [card("busy", running: true)])
        await host.goAway()
        let next = await host.connectAgain()
        await next.sayHello(Host.newHost)
        await answer(next, [])
        XCTAssertEqual(shown(next), [], "it is not shown as running until its page brings it back")
    }

    func testAnOlderHostIsNotFilled() async throws {
        let script = Script([read(1)], ends: [1])
        let host = try await Host.connect { client, _ in client.frames.mainListFills.makePlanner = { _ in script } }
        await host.sayHello(["launch_pages/1"])
        await answer(host, [card("one")])
        XCTAssertEqual(script.began, 0)
        XCTAssertTrue(requests(host).isEmpty)
    }
}
