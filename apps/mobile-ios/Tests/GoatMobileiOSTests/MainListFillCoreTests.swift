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
    final class Store {
        var groups: [(row: [String: Any], cards: [[String: Any]])] = []
        /// Pages that fail once, by group and first thread.
        var failing: Set<String> = []
        private(set) var limits: [Int] = [], mostAtOnce = 0
        private var answered: Set<String> = []

        static func card(_ id: String, index: Int, project: String?, launcher: String? = nil) -> [String: Any] {
            var card = LaunchedHost.card(id, launcher: launcher)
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

        func hello(_ host: LaunchedHost) async {
            await host.sayHello(LaunchedHost.newHost)
            await host.emit(MainListFillTests.rollups(groups.map(\.row)))
            await host.emit(["type": "cards_caught_up", "subId": "cards"])
        }

        func serve(_ host: LaunchedHost) async throws {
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
                let cards = groups.first { $0.row["groupKey"] as? String == key }?.cards ?? []
                let start = (page["before"] as? String).flatMap(Int.init) ?? 0, end = min(cards.count, start + limit)
                if failing.remove("\(key) \(start)") != nil {
                    await host.emit(["type": "error", "subId": id, "code": "bad_frame", "message": "no"])
                    continue
                }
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

    /// Whichever page fails, the ones before it still count.
    func testAFailedPageKeepsItsRowsAndRetryFinishesTheGroup() async throws {
        for failing in [0, 100] {
            let store = Store()
            store.add(project: "p0", count: 120)
            store.add(project: "p1", count: 5)
            store.failing = ["project:p0 \(failing)"]
            let host = try await Host.connect()
            await store.hello(host)
            try await store.serve(host)
            XCTAssertTrue(host.client.mainListFill(machineID: nil).hasFailed)
            let viewModel = makeViewModel()
            let failed = await layout(viewModel, host)
            XCTAssertEqual(failed.settledCount, 5 + failing, "what came is there")
            host.client.retryMainListFill()
            try await store.serve(host)
            let rows = try await rowsToTheEnd(viewModel, host, store)
            XCTAssertEqual(Set(rows).count, 125, "page at \(failing)")
            XCTAssertTrue(host.client.mainListFill(machineID: nil).isComplete)
        }
    }

    /// The last thread of a project goes while the phone is away. The host has no row for an empty group.
    func testAThreadWhoseWholeGroupWentAwayLeavesTheList() async throws {
        let store = Store()
        store.add(project: "p0", count: 3)
        store.add(project: "p1", count: 1)
        let host = try await Host.connect()
        await store.hello(host)
        try await store.serve(host)
        XCTAssertEqual(host.client.frames.liveThreads().count, 4)
        await host.goAway()
        let away = host.client.mainListFill(machineID: nil)
        XCTAssertFalse(away.isLoading, "nothing loads while the computer is away")
        XCTAssertFalse(away.isComplete)
        store.groups.removeLast()
        let next = await host.connectAgain()
        await store.hello(next)
        try await store.serve(next)
        XCTAssertEqual(Set(next.client.frames.liveThreads().map { HostScopedThreadID.rawThreadID(from: $0.id) }), ["p0-0", "p0-1", "p0-2"])
    }

    /// The frames of a real connection run through two queues. A linked machine starts over while every frame is held back: the reset,
    /// its cards, its counts and the pages after them apply in their order, and no thread leaves the list at any moment.
    func testALinkedMachineThatStartsOverLosesNoRowThroughTheRealQueues() async throws {
        let host = try await Host.connect(), node = "node-b"
        let queues = UniFFINativeClientBridge.InboundFrameDispatcher(labelPrefix: "si.goat.test.list")
        let seen = Seen()
        func cards(_ prefix: String, _ count: Int, linked: Bool) -> [[String: Any]] {
            (0..<count).map { Store.card("\(prefix)-\($0)", index: $0, project: "p1").merging(linked ? ["machine": ["nodeId": node, "name": "Laptop"]] : [:]) { $1 } }
        }
        let own = cards("own", 5, linked: false), linked = cards("linked", 60, linked: true)
        func counts(_ total: Int, linked: Bool) -> [String: Any] {
            MainListFillTests.rollups([MainListFillTests.project("p1", total: total)]).merging(linked ? ["nodeId": node] : [:]) { $1 }
        }
        /// As the bridge hands a frame of the socket on.
        func receive(_ frame: [String: Any]) {
            let json = LiveGoatCoreClientProjections.encodeJSON(frame), envelope = UniFFINativeClientBridge.InboundFrameLaneClassifier.classifyEnvelope(rawJSON: json)
            let fake = host.fake, socketID = host.socketID, frames = host.client.frames
            let deliver: @Sendable (String) -> Void = { json in
                fake.emitInboundFrame(environmentID: Host.env, socketID: socketID, rawJSON: json)
                seen.note(Set(frames.liveThreads().map { HostScopedThreadID.rawThreadID(from: $0.id) }))
            }
            if envelope.lane == .bulk {
                queues.enqueueBulk(environmentID: Host.env, socketID: socketID, attachmentEpoch: 1, frameType: envelope.frameType ?? "", rawJSON: json,
                                   isStale: { _, _, _ in false }, deliver: { deliver($0.rawJSON) })
            } else {
                queues.enqueue(lane: envelope.lane) { deliver(json) }
            }
        }
        /// Every frame waits in its queue, and the urgent one is let go first.
        func holdingBack(_ frames: () throws -> Void) async throws {
            let gate = DispatchSemaphore(value: 0)
            queues.bulkQueue.async { gate.wait() }
            try frames()
            await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in queues.urgentQueue.async { done.resume() } }
            gate.signal()
            await queues.waitUntilIdle()
            await host.client.waitForDrainIdle()
        }
        var answered: Set<String> = []
        func servePages() async throws {
            while true {
                let open = host.frames("subscribe_cards").filter {
                    guard let id = $0["subId"] as? String else { return false }
                    return id.hasPrefix(LiveMainListReads.subIDPrefix) && answered.insert(id).inserted
                }
                if open.isEmpty { return }
                try await holdingBack {
                    for request in open {
                        let page = try XCTUnwrap(request["projectPage"] as? [String: Any]), limit = try XCTUnwrap(page["limit"] as? Int)
                        let all = page["nodeId"] as? String == node ? linked : own, start = (page["before"] as? String).flatMap(Int.init) ?? 0
                        let end = min(all.count, start + limit)
                        for card in all[start..<end] { receive(["type": "card_changed", "subId": request["subId"]!, "card": card]) }
                        receive(["type": "card_page", "subId": request["subId"]!,
                                 "pages": [["before": end < all.count ? String(end) : NSNull(), "remaining": all.count - end] as [String: Any]]])
                    }
                }
            }
        }
        await host.sayHello(Host.newHost)
        await host.emit(counts(5, linked: false))
        await host.emit(counts(60, linked: true))
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        try await servePages()
        let everything = Set((own + linked).compactMap { $0["id"] as? String })
        XCTAssertEqual(Set(host.client.frames.liveThreads().map { HostScopedThreadID.rawThreadID(from: $0.id) }), everything)
        XCTAssertTrue(host.client.mainListFill(machineID: nil).isComplete)

        seen.clear()
        try await holdingBack {
            receive(["type": "cards_reset", "subId": "cards", "reason": "epoch_changed", "epoch": "e2", "machine": ["nodeId": node, "name": "Laptop"]])
            receive(counts(60, linked: true).merging(["epoch": "e2"]) { $1 })
            receive(["type": "cards_caught_up", "subId": "cards", "machine": ["nodeId": node, "name": "Laptop"]])
        }
        XCTAssertGreaterThan(host.client.frames.mainListFills.state(machineID: node).isUsed ? 1 : 0, 0)
        XCTAssertFalse(host.client.mainListFill(machineID: nil).isComplete, "the machine is read again, so its counts came after the reset")
        try await servePages()
        XCTAssertGreaterThan(seen.all.count, 3)
        XCTAssertEqual(seen.all.map { everything.subtracting($0).count }.max(), 0, "no thread is missing at any moment")
        XCTAssertTrue(host.client.mainListFill(machineID: nil).isComplete)
    }

    private final class Seen: @unchecked Sendable {
        private let lock = NSLock()
        private var sets: [Set<String>] = []
        var all: [Set<String>] { lock.withLock { sets } }
        func note(_ ids: Set<String>) { lock.withLock { sets.append(ids) } }
        func clear() { lock.withLock { sets = [] } }
    }

    private func record(_ id: String, running: Bool = false, launcher: String? = nil) -> NativeShellCardRecord {
        var record = NativeShellCardRecord(
            environmentID: Host.env, threadID: id, title: id, projectName: "", previewText: "", status: running ? "running" : "idle", running: running,
            needsYou: false, archived: false, pinned: false, ownedAgent: false, unreadCount: 0, updatedAtMs: 1
        )
        record.readFold(from: Host.card(id, running: running, launcher: launcher))
        return record
    }

    /// The host cut its groups off, and the one of a deleted coordinator is not among them. Its saved threads stay after a launch,
    /// while a thread that its project no longer has leaves.
    func testSavedThreadsOfACoordinatorBeyondTheReportedGroupsStay() async throws {
        let store = Store()
        store.add(project: "p0", count: 1)
        let host = try await Host.connect()
        host.fake.shellCards = [record("p0-0"), record("deleted"), record("orphan", launcher: "boss"), record("child", launcher: "p0-0")]
        await host.sayHello(Host.newHost)
        let lead: [String: Any] = ["groupKey": "thread:p0-0", "kind": "thread", "ownerThreadId": "p0-0", "total": 1]
        await host.emit(MainListFillTests.rollups(store.groups.map(\.row) + [lead], groupCount: 596))
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        XCTAssertEqual(Set(host.fake.shellCards.map(\.threadID)), ["p0-0", "deleted", "orphan"])
        try await store.serve(host)
        XCTAssertEqual(Set(host.fake.shellCards.map(\.threadID)), ["p0-0", "orphan"])
        let listed = try await host.client.searchThreads(query: ThreadSearchQuery(query: "", limit: 100, rootOnly: true))
        XCTAssertEqual(Set(listed.items.map { HostScopedThreadID.rawThreadID(from: $0.id) }), ["p0-0", "orphan"])
        XCTAssertFalse(host.client.mainListFill(machineID: nil).isComplete, "so the number has a plus")
    }

    /// A thread was deleted while the app was closed, and the computer is not read to its end. Its own project is, so it goes.
    /// So does the last one of a project that is empty now. Of one that was saved without its project nothing says so.
    func testADeletedSavedThreadGoesOnceItsOwnProjectWasRead() async throws {
        let store = Store()
        store.add(project: "p0", count: 2)
        store.add(project: "p1", count: 2)
        store.failing = ["project:p1 0"]
        let host = try await Host.connect()
        func saved(_ id: String, project: String?) -> NativeShellCardRecord {
            var record = record(id)
            record.readFold(from: Store.card(id, index: 1, project: project))
            return record
        }
        host.fake.shellCards = [
            saved("p0-0", project: "p0"), saved("deleted", project: "p0"), saved("p1-0", project: "p1"), saved("last", project: "emptied"), record("loose"),
        ]
        await store.hello(host)
        try await store.serve(host)
        XCTAssertTrue(host.client.mainListFill(machineID: nil).hasFailed)
        XCTAssertEqual(Set(host.fake.shellCards.map(\.threadID)).subtracting(["p0-1"]), ["p0-0", "p1-0", "loose"])
        let listed = try await host.client.searchThreads(query: ThreadSearchQuery(query: "", limit: 100, rootOnly: true))
        XCTAssertEqual(Set(listed.items.map { HostScopedThreadID.rawThreadID(from: $0.id) }), ["p0-0", "p0-1", "p1-0", "loose"])
    }

    /// The answer is complete, and the host has not named a group yet. The saved threads stay, in the list and on disk.
    func testSavedThreadsStayBeforeTheComputerNamedItsGroups() async throws {
        let host = try await Host.connect()
        host.fake.shellCards = [record("one"), record("two")]
        await host.sayHello(Host.newHost)
        await host.emit(["type": "cards_changed", "subId": "cards", "cards": [Host.card("busy", running: true)]])
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        XCTAssertEqual(Set(host.fake.shellCards.map(\.threadID)), ["one", "two"])
        let listed = try await host.client.searchThreads(query: ThreadSearchQuery(query: "", limit: 100, rootOnly: true))
        XCTAssertEqual(Set(listed.items.map { HostScopedThreadID.rawThreadID(from: $0.id) }), ["busy", "one", "two"])
    }

    /// After a launch the saved idle threads stay listed until their pages came, and only the ones that are gone leave the saved list.
    func testSavedThreadsStayUntilTheirPagesCame() async throws {
        let store = Store()
        store.add(project: "p0", count: 2)
        let host = try await Host.connect()
        host.fake.shellCards = [record("p0-0"), record("p0-1"), record("deleted"), record("finished", running: true)]
        await host.sayHello(Host.newHost)
        await host.emit(["type": "cards_changed", "subId": "cards", "cards": [Host.card("busy", running: true)]])
        await host.emit(MainListFillTests.rollups(store.groups.map(\.row)))
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        XCTAssertEqual(Set(host.fake.shellCards.map(\.threadID)), ["p0-0", "p0-1", "deleted"], "a run that ended says nothing any more")
        let query = ThreadSearchQuery(query: "", limit: 100, rootOnly: true)
        let during = try await host.client.searchThreads(query: query)
        XCTAssertEqual(Set(during.items.map { HostScopedThreadID.rawThreadID(from: $0.id) }), ["busy", "p0-0", "p0-1", "deleted"])
        try await store.serve(host)
        let after = try await host.client.searchThreads(query: query)
        XCTAssertEqual(Set(after.items.map { HostScopedThreadID.rawThreadID(from: $0.id) }), ["busy", "p0-0", "p0-1"])
        XCTAssertFalse(host.fake.shellCards.contains { $0.threadID == "deleted" })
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
