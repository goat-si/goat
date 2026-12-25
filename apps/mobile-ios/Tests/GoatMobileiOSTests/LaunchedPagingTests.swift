import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The pages of an open group: what loads by itself, what can fail, and what the end of the list says.
@MainActor
final class LaunchedPagingTests: XCTestCase {
    private typealias Host = LaunchedHost
    private typealias Client = ScriptedGroupsClient

    private func sheet(_ client: Client?, _ counts: LaunchedGroupCounts) -> GroupSheetModel {
        GroupSheetModel(thread: Client.thread("lead").thread, counts: counts, client: client)
    }

    private func quiet(_ ids: Range<Int>, next: String?) -> LaunchedGroupPage {
        LaunchedGroupPage(threads: ids.map { Client.thread("q\($0)", at: Double(-$0)) }, nextCursor: next, remaining: 0)
    }

    // MARK: Nobody to ask

    func testAnOlderHostThatWentAwayLeavesNoListThatLooksComplete() async throws {
        let host = try await Host.connect(capabilities: ["launch_pages/1"]), viewModel = ThreadListFixtures.viewModel()
        let lead = Host.card("lead").merging(["children": ["total": 40, "running": 0, "needsYou": 0, "failed": 0, "done": 40]]) { $1 }
        await host.emit(["type": "cards_changed", "cards": [lead] + (0..<10).map { Host.card("c\($0)", launcher: "lead") }])
        await host.goAway()
        let threads = host.client.frames.liveThreads()
        viewModel.noteWorkspaceThreads(threads)
        let row = try XCTUnwrap(threads.first { $0.id == Host.scoped("lead") })
        XCTAssertNil(row.childCounts.group)
        let model = GroupSheetModel(thread: row, counts: LaunchedGroupCounts(total: 40), client: host.client)
        await viewModel.syncGroupSheet(model, client: host.client)
        await model.loadMore()
        XCTAssertEqual(model.threads.count, 10)
        XCTAssertEqual(model.end, .failed)

        // The host is back, and the sheet goes on by itself.
        let next = await host.connectAgain()
        await next.sayHello(["launch_pages/1"])
        viewModel.noteWorkspaceThreads(next.client.frames.liveThreads())
        await viewModel.syncGroupSheet(model, client: next.client)
        let request = try await next.sheetRequest()
        XCTAssertEqual((request["projectPage"] as? [String: Any])?["kind"] as? String, "children")
        model.close()
    }

    func testWithoutAListToAskOnlyAFullListIsComplete() async {
        let client = Client()
        client.sources = []
        let short = sheet(client, LaunchedGroupCounts(total: 3))
        short.takeLive([Client.thread("a"), Client.thread("b")], coordinator: nil, counts: nil, nested: [:])
        await short.loadMore()
        XCTAssertEqual(short.end, .failed, "one counted thread is missing, and nobody can be asked for it")
        short.takeLive(["a", "b", "c"].map { Client.thread($0) }, coordinator: nil, counts: nil, nested: [:])
        await short.loadMore()
        XCTAssertEqual(short.end, .complete, "it came with the list")

        client.isReachable = false
        let away = sheet(client, LaunchedGroupCounts(total: 1))
        away.takeLive([Client.thread("a")], coordinator: nil, counts: nil, nested: [:])
        await away.loadMore()
        XCTAssertEqual(away.end, .failed, "while the computer is away its count can be old")
        client.isReachable = true
        XCTAssertTrue(away.takeSources(of: client))
        await away.loadMore()
        XCTAssertEqual(away.end, .complete)
    }

    // MARK: Going on

    func testRunningGoesOnOverPagesWithoutRunningThreads() async {
        let client = Client(), model = sheet(client, LaunchedGroupCounts(total: 80, running: 1))
        client.queue(quiet(0..<25, next: "c1"))
        client.queue(quiet(25..<50, next: "c2"))
        client.queue(LaunchedGroupPage(threads: [Client.thread("runs", .working)], nextCursor: "c3", remaining: 5))
        await model.loadMore()
        XCTAssertEqual(model.threads.map(\.id), ["runs"])
        XCTAssertEqual(client.requests.map(\.cursor), [nil, "c1", "c2"])
        XCTAssertEqual(model.end, .complete)
    }

    func testANewCountOrFilterLoadsWithoutARowOnScreen() async {
        let client = Client(), model = sheet(client, LaunchedGroupCounts(total: 30, running: 1))
        model.takeLive([Client.thread("a", .working)], coordinator: nil, counts: nil, nested: [:])
        XCTAssertTrue(client.requests.isEmpty)
        client.queue(LaunchedGroupPage(threads: [Client.thread("b", .working)], nextCursor: "c1", remaining: 28))
        model.takeLive([Client.thread("a", .working)], coordinator: nil, counts: LaunchedGroupCounts(total: 30, running: 2), nested: [:])
        XCTAssertEqual(model.end, .loads)
        await model.loadMore()
        XCTAssertEqual(Set(model.threads.map(\.id)), ["a", "b"])
        XCTAssertEqual(client.requests.count, 1)
        client.queue(quiet(0..<23, next: nil))
        model.filter = .all
        XCTAssertEqual(model.end, .loads)
        await model.loadMore()
        XCTAssertEqual(model.threads.count, 25)
    }

    func testTheEndOfTheListAsksAgainAfterAPageWithoutNewRows() async {
        let client = Client(), model = sheet(client, LaunchedGroupCounts(total: 60))
        client.queue(quiet(0..<25, next: "c1"))
        client.queue(quiet(0..<25, next: "c2"))
        client.queue(quiet(25..<50, next: nil))
        await model.loadMore()
        let first = model.pagesLoaded
        await model.loadMore()
        XCTAssertEqual(model.threads.count, 25, "every thread of that page was here")
        XCTAssertEqual(model.end, .loads)
        XCTAssertGreaterThan(model.pagesLoaded, first, "the footer on screen loads again when this goes up")
        await model.loadMore()
        XCTAssertEqual(model.threads.count, 50)
        XCTAssertEqual(model.end, .complete)
    }

    func testARowThatScrollsAwayDoesNotStopTheLoad() async {
        let client = Client(), model = sheet(client, LaunchedGroupCounts(total: 60))
        client.queue(quiet(0..<25, next: nil))
        client.failsWhenCancelled = true
        let row = Task { await model.loadMore() }
        client.onLoad = { row.cancel() }
        await row.value
        XCTAssertFalse(model.loadFailed)
        XCTAssertEqual(model.threads.count, 25)
    }

    func testNothingRunsIsNotSaidWhileTheLineCountsRunningThreads() async {
        let client = Client(), model = sheet(client, LaunchedGroupCounts(total: 2, running: 13))
        client.queue(quiet(0..<2, next: nil))
        await model.loadMore()
        XCTAssertTrue(model.threads.isEmpty)
        XCTAssertEqual(model.end, .failed)
        client.queue(LaunchedGroupPage(threads: [Client.thread("runs", .working)]))
        await model.retry()
        XCTAssertEqual(client.requests.map(\.cursor), [nil, nil], "it starts with the first page again")
        XCTAssertEqual(model.threads.map(\.id), ["runs"])
        model.filter = .all
        XCTAssertEqual(model.threads.count, 3, "what was loaded before stays")
    }

    func testAGroupThatWasReadIsEmptyInUnreadUntilNewsCome() async {
        let counts = LaunchedGroupCounts(total: 40, unread: 30), client = Client(), model = sheet(client, counts)
        client.queue(LaunchedGroupPage(threads: [Client.thread("a", unread: true)]))
        await model.loadMore()
        model.noteRead(model.unreadThreads, whole: counts)
        XCTAssertEqual(model.end, .complete)
        XCTAssertFalse(model.canMarkAllRead)
        model.takeLive([], coordinator: nil, counts: counts, nested: [:])
        XCTAssertEqual(model.counts.unread, 0, "the same count as at the tap")
        model.takeLive([], coordinator: nil, counts: LaunchedGroupCounts(total: 40, unread: 1), nested: [:])
        XCTAssertEqual(model.counts.unread, 1)
    }

    // MARK: Sheets over sheets

    func testClosingAGroupInsideAGroupGoesBackToIt() async {
        let store = LaunchedSheetsStore(), client = PreviewGoatCoreClient(), counts = LaunchedGroupCounts(total: 1)
        store.openGroup(Client.thread("a").thread, counts: counts, client: client)
        guard case .group(let first)? = store.open else { return XCTFail("no sheet") }
        first.takeLive([Client.thread("b")], coordinator: nil, counts: nil, nested: [:])
        store.openInside(Client.thread("b").thread, counts: counts, client: client)
        store.openInside(Client.thread("c").thread, counts: counts, client: client)
        XCTAssertEqual(store.openGroups.map(\.id), ["a", "b", "c"])
        store.closeInside(from: 1)
        XCTAssertEqual(store.openGroups.map(\.id), ["a", "b"])
        store.closeInside(from: 0)
        XCTAssertEqual(store.openGroups.map(\.id), ["a"])
        XCTAssertEqual(first.threads.map(\.id), ["b"], "the sheet below is as it was")
        store.openInside(Client.thread("b").thread, counts: counts, client: client)
        store.open = nil
        XCTAssertTrue(store.openGroups.isEmpty && store.inside.isEmpty)
    }
}
