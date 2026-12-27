import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The Threads list of a host that first sends only its active threads, a few recent ones and counts for the rest.
@MainActor
final class ThreadsBrowsePagingTests: XCTestCase {
    private typealias Host = LaunchedHost

    /// The first answer: four running threads of a project that has forty, and no page to continue from.
    static func firstAnswer(projectTotal: Int = 40) -> [[String: Any]] {
        let cards = (0..<4).map { index -> [String: Any] in
            Host.card("active-\(index)", running: true).merging(["projectId": "p1"]) { $1 }
        }
        return [
            ["type": "cards_changed", "subId": "cards", "cards": cards],
            ["type": "group_rollups", "subId": "cards", "epoch": "e1", "seq": 1, "reset": true, "groupCount": 1,
             "totals": ["total": projectTotal, "running": 4, "needsYou": 0, "failedUnread": 0, "unread": 0],
             "rows": [["groupKey": "project:p1", "kind": "project", "projectId": "p1", "total": projectTotal, "running": 4, "needsYou": 0,
                       "failedUnread": 0, "unread": 0, "latestActivityAt": "2026-12-24T08:00:00Z", "latestSeq": 40]]],
            ["type": "card_page", "subId": "cards", "pages": [] as [Any]],
            ["type": "cards_caught_up", "subId": "cards"],
        ]
    }

    private func makeViewModel() -> ThreadsViewModel {
        let name = "ThreadsBrowsePagingTests-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        return ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults), tabFilter: ThreadsTabFilterStore())
    }

    /// The answer in two pages: thirty threads, then the last six.
    private func fill() -> MainListFillTests.Script {
        MainListFillTests.Script([
            MainListRead(token: 1, groupKey: "project:p1", projectID: "p1", projectPageJSON: "{}"),
            MainListRead(token: 2, groupKey: "project:p1", projectID: "p1", projectPageJSON: "{}"),
        ], ends: [2])
    }

    private func page(_ range: Range<Int>) -> [[String: Any]] {
        range.map { Host.card("quiet-\($0)").merging(["projectId": "p1"]) { $1 } }
    }

    private func connect(_ script: MainListFillTests.Script) async throws -> Host {
        let host = try await Host.connect { client, _ in client.frames.mainListFills.makePlanner = { _ in script } }
        await host.sayHello(Host.newHost)
        for frame in Self.firstAnswer() { await host.emit(frame) }
        return host
    }

    private func listed(_ viewModel: ThreadsViewModel, _ host: Host) async -> (rows: Int, paging: ThreadListPaging?) {
        viewModel.syncMainListFill(client: host.client)
        viewModel.pageLimit = 100
        await viewModel.loadPage { try await host.client.searchThreads(query: $0) }
        let layout = viewModel.layout(threads: viewModel.listedThreads(workspaceThreads: host.client.frames.liveThreads()), selectedThreadID: nil)
        return (layout.rows.count, viewModel.paging(layout: layout))
    }

    func testThreadsTheHostCountsButDidNotSendAreListed() async throws {
        let script = fill()
        script.fill = MainListFill(isComplete: false, isLoading: true)
        let host = try await connect(script)
        let viewModel = makeViewModel()
        let first = await listed(viewModel, host)
        XCTAssertEqual(first.rows, 4)
        XCTAssertEqual(first.paging?.loading, true, "the list does not look complete while the rest is on its way")

        func request(_ index: Int) -> [String: Any] {
            host.frames("subscribe_cards").filter { ($0["subId"] as? String)?.hasPrefix(LiveMainListReads.subIDPrefix) == true }[index]
        }
        try await host.answer(request(0), cards: page(0..<30), before: "c1", remaining: 6)
        let half = await listed(viewModel, host)
        XCTAssertEqual(half.rows, 34)
        try await host.answer(request(1), cards: page(30..<36), before: nil, remaining: 0)
        script.fill = MainListFill()
        let whole = await listed(viewModel, host)
        XCTAssertEqual(whole.rows, 40, "the host counts forty")
        XCTAssertNotEqual(whole.paging?.offersMore, true)
    }

    func testAFailedFillShowsRetryUntilItWorked() async throws {
        let script = fill()
        script.fill = MainListFill(isComplete: false, hasFailed: true)
        let host = try await connect(script)
        let viewModel = makeViewModel()
        let failed = await listed(viewModel, host)
        XCTAssertEqual(failed.rows, 4, "what is here stays")
        XCTAssertEqual(failed.paging?.failed, true)
        XCTAssertEqual(failed.paging?.offersMore, true)

        let before = host.frames("subscribe_cards").count
        viewModel.showMore(client: host.client)
        XCTAssertEqual(host.frames("subscribe_cards").count, before + 1, "Retry asks again")
    }

    func testBeyondTheLimitTheListOffersMoreWithoutANumber() async throws {
        let script = fill()
        script.fill = MainListFill(isComplete: false)
        let host = try await connect(script)
        let viewModel = makeViewModel()
        let state = await listed(viewModel, host)
        XCTAssertEqual(state.paging?.label, GoatL10n.sourceText("Show more"))
    }
}
