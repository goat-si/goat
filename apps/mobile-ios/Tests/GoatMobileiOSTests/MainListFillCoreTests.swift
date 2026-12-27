#if canImport(GoatClientCore)
import Foundation
import GoatClientCore
import XCTest
@testable import GoatMobileiOSCore

/// The background fill with the core's own planner and counts, in the Simulator, against a host that holds many threads.
@MainActor
final class MainListFillCoreTests: XCTestCase {
    private typealias Host = LaunchedHost

    /// Answers group pages as the host does: newest first, at most what the phone asks for.
    @MainActor
    private final class Store {
        var groups: [(row: [String: Any], cards: [[String: Any]])] = []
        /// Groups whose next page fails, once.
        var failing: Set<String> = []
        private(set) var limits: [Int] = [], mostAtOnce = 0
        private var answered: Set<String> = []

        static func card(_ id: String, index: Int, project: String?, launcher: String? = nil) -> [String: Any] {
            var card = Host.card(id, launcher: launcher)
            card["projectId"] = project
            let time = Date(timeIntervalSince1970: 1_798_000_000 - Double(index) * 60)
            card["updatedAt"] = ISO8601DateFormatter().string(from: time)
            card["createdAt"] = ISO8601DateFormatter().string(from: time.addingTimeInterval(-3600))
            return card
        }

        func add(project: String, count: Int, from first: Int = 0) {
            let cards = (0..<count).map { Self.card("\(project)-\($0)", index: first + $0, project: project) }
            groups.append((MainListFillTests.project(project, total: count).merging(["latestActivityAt": cards.first?["updatedAt"] ?? NSNull()]) { $1 }, cards))
        }

        func add(goneOwner: String, count: Int) {
            groups.append((["groupKey": "thread:\(goneOwner)", "kind": "thread", "ownerThreadId": goneOwner, "ownerMissing": true, "total": count],
                           (0..<count).map { Self.card("\(goneOwner)-\($0)", index: 5000 + $0, project: "p0", launcher: goneOwner) }))
        }

        func hello(_ host: Host) async {
            await host.sayHello(Host.newHost)
            await host.emit(MainListFillTests.rollups(groups.map(\.row)))
            await host.emit(["type": "cards_caught_up", "subId": "cards"])
        }

        func serve(_ host: Host) async throws {
            while true {
                let open = host.frames("subscribe_cards").filter {
                    guard let id = $0["subId"] as? String else { return false }
                    return id.hasPrefix(LiveMainListReads.subIDPrefix) && !answered.contains(id)
                }
                guard let request = open.first, let id = request["subId"] as? String, let page = request["projectPage"] as? [String: Any],
                      let key = page["groupKey"] as? String, let limit = page["limit"] as? Int else { return }
                mostAtOnce = max(mostAtOnce, open.count)
                limits.append(limit)
                answered.insert(id)
                if failing.remove(key) != nil {
                    await host.emit(["type": "error", "subId": id, "code": "bad_frame", "message": "no"])
                    continue
                }
                let cards = groups.first { $0.row["groupKey"] as? String == key }?.cards ?? []
                let start = (page["before"] as? String).flatMap(Int.init) ?? 0, end = min(cards.count, start + limit)
                try await host.answer(request, cards: Array(cards[start..<end]), before: end < cards.count ? String(end) : nil, remaining: cards.count - end)
            }
        }
    }

    private func makeViewModel() -> ThreadsViewModel {
        let name = "MainListFillCoreTests-\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        let viewModel = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: name)!), tabFilter: ThreadsTabFilterStore())
        viewModel.preferences.toggle(.settled)
        return viewModel
    }

    private func layout(_ viewModel: ThreadsViewModel, _ host: Host) async -> ThreadListLayout {
        viewModel.syncMainListFill(client: host.client)
        await viewModel.loadPage { try await host.client.searchThreads(query: $0) }
        let threads = viewModel.listedThreads(workspaceThreads: host.client.frames.liveThreads())
        await viewModel.loadLifecycle(threads: threads, client: host.client)
        return viewModel.layout(threads: threads, selectedThreadID: nil)
    }

    /// Taps Show more to the end and returns the rows.
    private func rowsToTheEnd(_ viewModel: ThreadsViewModel, _ host: Host, _ store: Store) async throws -> [String] {
        for _ in 0..<80 {
            let shown = await layout(viewModel, host)
            guard viewModel.paging(layout: shown)?.offersMore == true else { return shown.rows.map { HostScopedThreadID.rawThreadID(from: $0.id) } }
            viewModel.showMore(client: host.client)
            try await store.serve(host)
        }
        XCTFail("Show more never came to an end")
        return []
    }

    func testThreeHundredThreadsAreAllReachedInBothOrdersAlsoAfterAReconnect() async throws {
        let store = Store()
        for index in 0..<6 { store.add(project: "p\(index)", count: 50, from: index * 7) }
        let host = try await Host.connect()
        await store.hello(host)
        try await store.serve(host)
        XCTAssertTrue(host.client.mainListFill(machineID: nil).isComplete)
        XCTAssertTrue(host.client.mainListFill(machineID: Host.env).isComplete)
        XCTAssertLessThanOrEqual(store.mostAtOnce, 3)
        let viewModel = makeViewModel()
        let first = await layout(viewModel, host)
        XCTAssertEqual(first.settledCount, 300, "the number is the host's")
        XCTAssertEqual(first.rows.count, 10)
        XCTAssertEqual(viewModel.paging(layout: first)?.remainingLabel, "290 left")

        await host.goAway()
        XCTAssertFalse(host.client.mainListFill(machineID: nil).hasFailed, "a lost connection is not a failed page")
        let next = await host.connectAgain()
        await store.hello(next)
        XCTAssertFalse(next.client.mainListFill(machineID: nil).isComplete, "every group is read again")
        let during = await layout(viewModel, next)
        XCTAssertEqual(during.settledCount, 300, "the rows stay meanwhile")
        XCTAssertEqual(viewModel.paging(layout: during)?.remainingLabel, "290+ left")
        try await store.serve(next)

        let byActivity = try await rowsToTheEnd(viewModel, next, store)
        XCTAssertEqual(Set(byActivity).count, 300)
        XCTAssertEqual(byActivity.first, "p0-0")
        viewModel.sort = .created
        let byCreation = try await rowsToTheEnd(viewModel, next, store)
        XCTAssertEqual(Set(byCreation), Set(byActivity))
    }

    func testBeyondTheLimitTheRestComesWithShowMore() async throws {
        let store = Store()
        for index in 0..<7 { store.add(project: "p\(index)", count: 100, from: index * 3) }
        let host = try await Host.connect()
        await store.hello(host)
        try await store.serve(host)
        let fill = host.client.mainListFill(machineID: nil)
        XCTAssertFalse(fill.isComplete)
        XCTAssertTrue(fill.canLoadMore)
        let viewModel = makeViewModel()
        let shown = await layout(viewModel, host)
        XCTAssertEqual(shown.settledCount, 500)
        XCTAssertEqual(viewModel.paging(layout: shown)?.remainingLabel, "490+ left")
        let rows = try await rowsToTheEnd(viewModel, host, store)
        XCTAssertEqual(Set(rows).count, 700)
        XCTAssertTrue(host.client.mainListFill(machineID: nil).isComplete)
    }

    /// 450 threads of a project and 155 whose coordinator is gone: the project comes whole, the others with Show more.
    func testThreadsWithoutACoordinatorLeaveRoomForTheProjects() async throws {
        let store = Store()
        store.add(goneOwner: "boss", count: 155)
        store.add(project: "p0", count: 450)
        let host = try await Host.connect()
        await store.hello(host)
        try await store.serve(host)
        func held(_ prefix: String) -> Int { host.client.frames.liveThreads().count { HostScopedThreadID.rawThreadID(from: $0.id).hasPrefix(prefix) } }
        XCTAssertEqual(held("p0-"), 450)
        let viewModel = makeViewModel()
        let rows = try await rowsToTheEnd(viewModel, host, store)
        XCTAssertEqual(Set(rows).count, 605)
    }

    func testAFailedGroupKeepsItsRowsAndRetryFinishesIt() async throws {
        let store = Store()
        store.add(project: "p0", count: 120)
        store.add(project: "p1", count: 5)
        store.failing = ["project:p0"]
        let host = try await Host.connect()
        await store.hello(host)
        try await store.serve(host)
        XCTAssertTrue(host.client.mainListFill(machineID: nil).hasFailed)
        let viewModel = makeViewModel()
        let failed = await layout(viewModel, host)
        XCTAssertEqual(failed.settledCount, 5, "the other group is there")
        XCTAssertEqual(viewModel.paging(layout: failed)?.failed, true)
        let rows = try await rowsToTheEnd(viewModel, host, store)
        XCTAssertEqual(Set(rows).count, 125)
    }

    /// A coordinator that only the fill brought has its line in the shelf, with the host's count, and the line opens its sheet.
    func testACoordinatorFromTheFillOpensItsSheetFromTheShelf() async throws {
        let store = Store()
        store.add(project: "p0", count: 3)
        store.groups.append((["groupKey": "thread:p0-1", "kind": "thread", "ownerThreadId": "p0-1", "total": 1809], []))
        let host = try await Host.connect()
        await store.hello(host)
        try await store.serve(host)
        let viewModel = makeViewModel()
        let shown = await layout(viewModel, host)
        let line = try XCTUnwrap(shown.items.compactMap { if case .launchGroup(let group) = $0 { group } else { nil } }.first)
        XCTAssertEqual(line.parentID, Host.scoped("p0-1"))
        XCTAssertEqual(line.counts.total, 1809)
        XCTAssertEqual(shown.settledCount, 3, "the coordinator stands in the shelf")
        viewModel.openGroupSheet(line.thread, counts: line.counts, client: host.client)
        XCTAssertEqual(viewModel.launchedSheets.openGroups.count, 1)
    }
}
#endif
