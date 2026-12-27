import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The background fill of the main list, with a scripted host. Which page comes next is the core's part and scripted here.
@MainActor
final class MainListFillTests: XCTestCase {
    private typealias Host = LaunchedHost

    /// Hands out the given reads, one for each call of nextReads, once their group can be read. The core's own planner runs in
    /// MainListFillCoreTests, in the Simulator.
    final class Script: FillPlannerHandleProtocol, @unchecked Sendable {
        private let lock = NSLock()
        private let reads: [FfiFillRead], ends: Set<UInt64>
        private var queue: [FfiFillRead], failures: [UInt64] = [], restarts: [String] = [], groups: [FfiFillGroup] = [], isWhole = false
        private var pages: [UInt64: (ids: [String], cursor: String?, oldestMs: Int64?)] = [:]
        var fill = MainListFill()

        init(_ reads: [FfiFillRead], ends: Set<UInt64>) { (self.reads, self.ends, self.queue) = (reads, ends, reads) }
        var failed: [UInt64] { lock.withLock { failures } }
        var restarted: [String] { lock.withLock { restarts } }
        var given: [FfiFillGroup] { lock.withLock { groups } }
        var hasEveryRow: Bool { lock.withLock { isWhole } }
        func page(_ token: UInt64) -> (ids: [String], cursor: String?, oldestMs: Int64?)? { lock.withLock { pages[token] } }

        func setGroups(groups: [FfiFillGroup], hasEveryRow: Bool) { lock.withLock { (self.groups, isWhole) = (groups, hasEveryRow) } }
        func restartHost(hostId: String) { lock.withLock { restarts.append(hostId); queue = reads } }
        func restartMachine(hostId: String, nodeId: String?) { lock.withLock { restarts.append("\(hostId)/\(nodeId ?? "")"); queue = reads } }
        func nextReads() -> [FfiFillRead] {
            lock.withLock {
                guard let next = queue.first, groups.contains(where: { $0.id == next.id && !$0.isStale }) else { return [] }
                return [queue.removeFirst()]
            }
        }
        func finishRead(token: UInt64, threadIds: [String], nextCursor: String?, oldestMs: Int64?) -> FfiFilledGroup? {
            lock.withLock {
                pages[token] = (threadIds, nextCursor, oldestMs)
                return ends.contains(token) ? reads.first { $0.token == token }.map { FfiFilledGroup(id: $0.id, threadIds: threadIds) } : nil
            }
        }
        func failRead(token: UInt64) { lock.withLock { failures.append(token) } }
        func loadMore(only: [FfiFillGroupId]) { lock.withLock { queue = reads } }
        func retry() { lock.withLock { queue = reads } }
        func status() -> FfiFillStatus {
            FfiFillStatus(isComplete: fill.isComplete, isLoading: fill.isLoading, hasFailed: fill.hasFailed, canLoadMore: fill.canLoadMore)
        }
        func groupStates() -> [FfiFillGroupState] {
            lock.withLock {
                let done = Set(reads.filter { ends.contains($0.token) && pages[$0.token] != nil }.map(\.id))
                return groups.map { FfiFillGroupState(id: $0.id, state: done.contains($0.id) ? .done : .open) }
            }
        }
    }

    static func read(_ token: UInt64, group: String = "project:p1", before: String? = nil) -> FfiFillRead {
        FfiFillRead(token: token, id: FfiFillGroupId(hostId: LaunchedHost.env, nodeId: nil, groupKey: group),
                    projectPageJson: "{\"kind\":\"group\",\"groupKey\":\"\(group)\",\"limit\":100,\"before\":\(before.map { "\"\($0)\"" } ?? "null")}")
    }

    /// The host's rows. Each one names its kind and its threads.
    static func rollups(_ rows: [[String: Any]], groupCount: Int? = nil) -> [String: Any] {
        let zero: [String: Any] = ["running": 0, "needsYou": 0, "failedUnread": 0, "unread": 0, "latestActivityAt": "2026-12-24T08:00:00Z", "latestSeq": 40]
        return ["type": "group_rollups", "subId": "cards", "epoch": "e1", "seq": 1, "reset": true, "groupCount": groupCount ?? rows.count,
                "totals": ["total": 0, "running": 0, "needsYou": 0, "failedUnread": 0, "unread": 0], "rows": rows.map { zero.merging($0) { $1 } }]
    }

    static func project(_ id: String, total: Int) -> [String: Any] { ["groupKey": "project:\(id)", "kind": "project", "projectId": id, "total": total] }

    private func read(_ token: UInt64, before: String? = nil) -> FfiFillRead { Self.read(token, before: before) }

    private func card(_ id: String, running: Bool = false, title: String? = nil, pinned: Bool = false) -> [String: Any] {
        var card = Host.card(id, running: running).merging(["projectId": "p1"]) { $1 }
        if let title { card["title"] = title }
        if pinned { card["pinnedAt"] = "2026-12-24T08:00:00Z" }
        return card
    }

    private func connect(_ script: Script) async throws -> Host {
        let host = try await Host.connect { client, _ in client.frames.mainListFills.planner = script }
        await host.sayHello(Host.newHost)
        return host
    }

    private func answer(_ host: Host, _ cards: [[String: Any]]) async {
        await host.emit(["type": "cards_changed", "subId": "cards", "cards": cards])
        await host.emit(Self.rollups([Self.project("p1", total: 40)]))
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
        await host.emit(Self.rollups([Self.project("p1", total: 37)]))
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

    func testThePlannerGetsTheHostsRowsAndTheEndOfEachPage() async throws {
        let script = Script([read(1)], ends: [])
        let host = try await connect(script)
        await host.emit(["type": "cards_changed", "subId": "cards", "cards": [card("active", running: true)]])
        await host.emit(Self.rollups([
            Self.project("p1", total: 3), ["groupKey": "other", "kind": "other", "total": 2], ["groupKey": "bot:b", "kind": "bot", "botId": "b", "total": 9],
            ["groupKey": "thread:gone", "kind": "thread", "ownerThreadId": "gone", "ownerMissing": true, "total": 155],
            ["groupKey": "thread:here", "kind": "thread", "ownerThreadId": "here", "total": 1800],
        ]))
        XCTAssertTrue(script.given.allSatisfy(\.isStale), "nothing is read before the first answer is complete")
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        XCTAssertEqual(Set(script.given.map(\.id.groupKey)), ["project:p1", "other", "thread:gone"], "threads under a coordinator stay with its sheet")
        XCTAssertEqual(script.given.filter(\.isOwnerMissing).map(\.total), [155])
        XCTAssertFalse(script.given.contains(where: \.isStale))
        XCTAssertTrue(script.hasEveryRow)

        host.client.showBotThreadsInMainList(true)
        XCTAssertTrue(script.given.contains { $0.id.groupKey == "bot:b" }, "bots only with their setting")

        try await host.answer(XCTUnwrap(requests(host).first), cards: [
            card("a").merging(["updatedAt": "2026-12-24T07:00:00Z"]) { $1 }, card("b").merging(["updatedAt": "2026-12-23T07:00:00Z"]) { $1 },
        ], before: "c1", remaining: 1)
        let page = try XCTUnwrap(script.page(1))
        XCTAssertEqual(page.ids, ["a", "b"])
        XCTAssertEqual(page.cursor, "c1")
        XCTAssertEqual(page.oldestMs, LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-23T07:00:00Z"))
    }

    /// The number keeps its plus sign while a computer with known threads is away.
    func testAHostThatWentAwayKeepsItsLastCounts() async throws {
        let script = Script([read(1)], ends: [1])
        let host = try await connect(script)
        await answer(host, [])
        await host.goAway()
        XCTAssertEqual(script.given.map(\.isStale), [true])
        XCTAssertFalse(script.hasEveryRow)
    }

    func testAKeptThreadStandsAboveTheShelfAndNotInPriority() async throws {
        let host = try await connect(Script([], ends: []))
        await answer(host, [card("run", running: true), card("kept").merging(["settledOverride": "active"]) { $1 }])
        let name = "MainListFillTests-\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        let viewModel = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: name)!), tabFilter: ThreadsTabFilterStore())
        for _ in 0..<2 {
            viewModel.syncMainListFill(client: host.client)
            await viewModel.loadPage { try await host.client.searchThreads(query: $0) }
            let threads = viewModel.listedThreads(workspaceThreads: host.client.frames.liveThreads())
            await viewModel.loadLifecycle(threads: threads, client: host.client)
            let life = viewModel.lifecycle.lifecycle(for: Host.scoped("kept"))
            XCTAssertEqual(viewModel.layout(threads: threads, selectedThreadID: nil).priorityThreadIDs, [Host.scoped("run")],
                           "woke \(life.isWoke) marked \(life.isMarkedUnread) kept \(life.isKeptActive) holds \(viewModel.priorityHolds)")
        }
    }

    func testAHostThatCutItsRowsOffIsNotWhole() async throws {
        let script = Script([], ends: [])
        let host = try await connect(script)
        await host.emit(Self.rollups([Self.project("p1", total: 3)], groupCount: 596))
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        XCTAssertFalse(script.hasEveryRow)
    }

    /// A coordinator is archived while the phone is connected. Its threads get rows, but not its delegated task.
    func testThreadsOfAnArchivedCoordinatorGetRowsOfTheirOwn() async throws {
        let ownerGone = Self.read(1, group: "thread:boss")
        let host = try await connect(Script([ownerGone], ends: [1]))
        func group(missing: Bool) -> [String: Any] {
            Self.rollups([["groupKey": "thread:boss", "kind": "thread", "ownerThreadId": "boss", "ownerMissing": missing, "total": 156]])
        }
        await host.emit(["type": "cards_changed", "subId": "cards", "cards": [card("boss"), Host.card("first", launcher: "boss")]])
        await host.emit(group(missing: false))
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        func roots() -> Set<String> {
            Set(host.client.frames.liveThreads().filter { $0.isTopLevelRoot && !$0.isArchived }.map { HostScopedThreadID.rawThreadID(from: $0.id) })
        }
        XCTAssertEqual(roots(), ["boss"])
        XCTAssertTrue(requests(host).isEmpty)

        await host.emit(["type": "card_changed", "subId": "cards", "card": card("boss").merging(["archivedAt": "2026-12-24T09:00:00Z", "appliedSeq": 6]) { $1 }])
        await host.emit(group(missing: true))
        XCTAssertEqual(roots(), ["first"])
        var task = Host.card("task", launcher: "boss")
        task["launchedBy"] = ["kind": "launch", "threadId": "boss", "via": "delegate_task"]
        try await host.answer(XCTUnwrap(requests(host).first), cards: (0..<154).map { Host.card("child-\($0)", launcher: "boss") } + [Host.card("first", launcher: "boss"), task], before: nil, remaining: 0)
        XCTAssertEqual(roots().count, 155 + (roots().contains("task") ? 1 : 0))
        XCTAssertFalse(roots().contains("task"), "a delegated task has no row")
    }

    /// Page two comes later than page one, and a thread of page two changed in between. It moved up and is on no page now.
    func testAThreadThatChangesBetweenTwoPagesIsStillThere() {
        let reads = LiveMainListReads(), group = Self.read(1).id
        reads.begin(subID: "main-list-1", group: group, held: { ["a", "b", "c"] }, finish: { _ in })
        _ = reads.note([["id": "a"]], subID: "main-list-1", environmentID: Host.env, scopedIDs: ["a"])
        XCTAssertTrue(reads.take("card_page", root: ["subId": "main-list-1", "pages": [["before": "c1"]]]))
        _ = reads.note([["id": "c"]], subID: "cards", environmentID: Host.env, scopedIDs: ["c"])
        reads.begin(subID: "main-list-2", group: group, held: { XCTFail("the first page took them"); return [] }, finish: { _ in })
        XCTAssertTrue(reads.take("card_page", root: ["subId": "main-list-2", "pages": [["before": NSNull()]]]))
        XCTAssertEqual(reads.missing(from: group), ["b"])
    }

    /// A computer is paired and also linked to a hub. Its thread is held twice, and both copies go.
    func testARowGoesFromEveryComputerThatSentIt() async throws {
        let host = try await connect(Script([], ends: []))
        let frames = host.client.frames
        await answer(host, [card("twice"), card("open")])
        frames.handleInboundFrame(environmentID: "hub", socketID: "s", rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "cards_changed", "subId": "cards", "cards": [card("twice").merging(["machine": ["nodeId": Host.env, "name": "Studio"]]) { $1 }],
        ]), machineNameLookup: { $0 })
        XCTAssertEqual(frames.lock.withLock { frames.cardsByEnv["hub"]?.count }, 1)
        let gone = frames.dropMainRows([Host.scoped("twice")])
        XCTAssertEqual(Set(gone.keys), [Host.env, "hub"])
        XCTAssertEqual(shown(host), ["open"])
    }

    func testAResetOfOneMachineLeavesTheOthersAlone() async throws {
        let script = Script([read(1)], ends: [1])
        let host = try await connect(script)
        await answer(host, [])
        await host.emit(["type": "cards_reset", "subId": "cards", "machine": ["nodeId": "other-node"]])
        XCTAssertEqual(script.restarted, [Host.env, "\(Host.env)/other-node"])
        XCTAssertEqual(script.failed, [], "the open page of this machine goes on")
    }

    func testAnAnswerThatEndsTwiceFillsOnce() async throws {
        let script = Script([read(1)], ends: [1])
        let host = try await connect(script)
        await answer(host, [])
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        XCTAssertEqual(script.restarted, [Host.env])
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
        let host = try await Host.connect { client, _ in client.frames.mainListFills.planner = script }
        await host.sayHello(["launch_pages/1"])
        await answer(host, [card("one")])
        XCTAssertEqual(script.restarted, [])
        XCTAssertFalse(host.client.mainListFill(machineID: nil).isUsed)
        XCTAssertTrue(requests(host).isEmpty)
    }

    // MARK: - Resets, cut-off rows and the saved first screen

    private static func reset(machine: String? = nil, reason: String) -> [String: Any] {
        var frame: [String: Any] = ["type": "cards_reset", "subId": "cards", "reason": reason, "epoch": "e2"]
        if let machine { frame["machine"] = ["nodeId": machine, "name": machine] }
        return frame
    }

    /// The page was read before the reset. What it says may be out of date, and its group is read again.
    func testAPageFromBeforeAResetIsNotApplied() async throws {
        let script = Script([read(1)], ends: [1])
        let host = try await connect(script)
        await answer(host, [card("kept")])
        let early = try XCTUnwrap(requests(host).first)
        await host.emit(Self.reset(reason: "too_far_behind"))
        try await host.answer(early, cards: [card("deleted")], before: nil, remaining: 0)
        XCTAssertEqual(shown(host), ["kept"])
        XCTAssertNil(script.page(1), "the planner does not hear of it")
        await answer(host, [])
        XCTAssertEqual(requests(host).count, 2, "the group is read again")
        try await host.answer(XCTUnwrap(requests(host).last), cards: [card("kept"), card("new")], before: nil, remaining: 0)
        XCTAssertEqual(shown(host), ["kept", "new"])
    }

    /// A page of a linked machine that is still open when that machine is reset ends with it, and another one goes on.
    func testAResetOfAMachineEndsOnlyItsOwnPages() {
        let reads = LiveMainListReads()
        let own = Self.read(1).id, linked = FfiFillGroupId(hostId: Host.env, nodeId: "node-b", groupKey: "project:p1")
        var ended: [String] = []
        let note = { @Sendable (name: String) in { @Sendable (_: Result<MainListPage, any Error>) in MainActor.assumeIsolated { ended.append(name) } } }
        reads.begin(subID: "main-list-own", group: own, held: { ["a"] }, finish: note("own"))
        reads.begin(subID: "main-list-linked", group: linked, held: { ["b"] }, finish: note("linked"))
        reads.end(.init(hostID: Host.env, node: ("node-b", "node-b")))
        XCTAssertEqual(ended, ["linked"])
        XCTAssertTrue(reads.take("cards_changed", root: ["subId": "main-list-linked"]), "its late cards are not for the list")
        XCTAssertFalse(reads.take("cards_changed", root: ["subId": "main-list-own"]))
        XCTAssertEqual(reads.missing(from: linked), [])
        XCTAssertEqual(reads.missing(from: own), ["a"])
    }

    func testAResetKeepsTheIdleRowsUntilTheyAreReadAgain() async throws {
        let host = try await connect(Script([], ends: []))
        func linked(_ id: String, running: Bool = false) -> [String: Any] { Host.card(id, running: running, node: "node-b").merging(["projectId": "p1"]) { $1 } }
        await answer(host, [card("own"), linked("idle"), linked("busy", running: true)])
        await host.emit(Self.reset(machine: "node-b", reason: "epoch_changed"))
        XCTAssertEqual(shown(host), ["own", "idle"], "a run may have ended, and the next answer has it if not")
        XCTAssertNotNil(host.client.frames.threadList.lifecycleRecord(forScopedID: HostScopedThreadID.format(environmentID: "node-b", threadID: "idle")))
        await host.emit(Self.reset(reason: "too_far_behind"))
        XCTAssertEqual(shown(host), ["own", "idle"])
        await answer(host, [])
        XCTAssertEqual(shown(host), ["own", "idle"])
        await host.emit(Self.reset(machine: "node-b", reason: "thread_missing"))
        XCTAssertEqual(shown(host), ["own"], "a machine that left takes its rows along")
    }

    /// A host reports at most 500 groups. The one of a deleted coordinator can be missing the next time.
    func testThreadsOfACoordinatorBeyondTheReportedGroupsStay() async throws {
        let script = Script([Self.read(1, group: "thread:boss")], ends: [1])
        let host = try await connect(script)
        let boss: [String: Any] = ["groupKey": "thread:boss", "kind": "thread", "ownerThreadId": "boss", "ownerMissing": true, "total": 2]
        await host.emit(Self.rollups([Self.project("p1", total: 1), boss]))
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        try await host.answer(XCTUnwrap(requests(host).first), cards: ["one", "two"].map { Host.card($0, launcher: "boss") }, before: nil, remaining: 0)
        func rows() -> Set<String> {
            Set(host.client.frames.liveThreads().filter { $0.isTopLevelRoot && !$0.isArchived }.map { HostScopedThreadID.rawThreadID(from: $0.id) })
        }
        XCTAssertEqual(rows(), ["one", "two"])

        await host.goAway()
        let next = await host.connectAgain()
        await next.sayHello(Host.newHost)
        await next.emit(Self.rollups([Self.project("p1", total: 1)], groupCount: 596))
        await next.emit(["type": "cards_caught_up", "subId": "cards"])
        XCTAssertEqual(rows(), ["one", "two"], "the host said nothing about them")
        XCTAssertFalse(script.hasEveryRow, "so the number has a plus")
        await next.emit(Self.rollups([Self.project("p1", total: 1)]))
        XCTAssertEqual(rows(), [], "a whole report without the group says that they went")
    }

    /// The first screen after a launch is saved from the list. While a computer is still being read, it must not shrink to the few
    /// threads that came first.
    func testAHalfReadListDoesNotReplaceTheSavedFirstScreen() async throws {
        let host = try await connect(Script([read(1)], ends: [1]))
        let client = host.client
        await answer(host, ["old", "gone"].map { card($0) })
        func saved() -> Set<String> {
            client.lock.withLock { client.hotShellLastPersistAt = .distantPast }
            _ = client.buildWorkspaceSnapshot()
            return Set(client.lock.withLock { client.cachedHotShellSnapshot?.cards ?? [] }.map(\.threadID))
        }
        XCTAssertEqual(saved(), ["old", "gone"])
        // As after a launch: only the saved screen is there, and the host sends its active threads first.
        client.frames.lock.withLock { client.frames.cardsByEnv = [:] }
        client.frames.groupCountsChanged()
        await host.emit(["type": "card_changed", "subId": "cards", "card": card("busy", running: true)])
        XCTAssertEqual(saved(), ["old", "gone", "busy"])
        let failed = try XCTUnwrap(requests(host).first?["subId"] as? String)
        await host.emit(["type": "error", "subId": failed, "code": "bad_frame", "message": "no"])
        XCTAssertEqual(saved(), ["old", "gone", "busy"], "also when a page failed")
        client.retryMainListFill()
        try await host.answer(XCTUnwrap(requests(host).last), cards: [card("old"), card("busy", running: true)], before: nil, remaining: 0)
        XCTAssertEqual(saved(), ["old", "busy"], "now it was read")
    }

    /// The saved screen has a thread that never came in this launch. It is deleted, and must not be saved again. The same after low memory.
    func testAThreadDeletedBeforeItCameLeavesTheSavedScreen() async throws {
        let host = try await connect(Script([read(1)], ends: [1]))
        let client = host.client
        await answer(host, [card("old"), card("deleted")])
        client.lock.withLock { client.hotShellLastPersistAt = .distantPast }
        _ = client.buildWorkspaceSnapshot()
        client.frames.lock.withLock { client.frames.cardsByEnv = [:] }
        client.frames.groupCountsChanged()
        await host.emit(["type": "card_removed", "subId": "cards", "threadId": "deleted", "cardSeq": 9])
        await host.emit(["type": "card_changed", "subId": "cards", "card": card("busy", running: true)])
        func saved() -> Set<String> {
            client.lock.withLock { client.hotShellLastPersistAt = .distantPast }
            _ = client.buildWorkspaceSnapshot()
            return Set(client.lock.withLock { client.cachedHotShellSnapshot?.cards ?? [] }.map(\.threadID))
        }
        XCTAssertEqual(saved(), ["old", "busy"])
        client.hotShellStore.writeSync(try XCTUnwrap(client.lock.withLock { client.cachedHotShellSnapshot }))
        _ = client.trimVolatileCachesWithReport()
        XCTAssertNil(client.lock.withLock { client.cachedHotShellSnapshot })
        await host.emit(["type": "card_changed", "subId": "cards", "card": card("next", running: true)])
        XCTAssertEqual(saved(), ["old", "busy", "next"])
    }

    func testTheChosenOrderIsThereAfterARestart() throws {
        let name = "MainListFillTests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        func launch() -> ThreadsViewModel { ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults), tabFilter: ThreadsTabFilterStore()) }
        XCTAssertEqual(launch().sort, .lastActivity)
        launch().sort = .created
        XCTAssertEqual(launch().sort, .created)
    }

    /// The end of a page waits in the same line as its cards. In the other one it would come first, and the page would look empty.
    func testTheEndOfAPageStaysBehindItsCards() {
        typealias Lanes = UniFFINativeClientBridge.InboundFrameLaneClassifier
        func lane(_ type: String, _ subID: String) -> UniFFINativeClientBridge.InboundFrameLane {
            Lanes.classify(rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": type, "subId": subID, "pages": [["before": NSNull()]]]))
        }
        let subID = LiveMainListReads.subIDPrefix + "x"
        for type in ["card_page", "cards_changed", "card_removed", "cards_reset", "cards_caught_up", "group_rollups"] { XCTAssertEqual(lane(type, subID), .bulk, type) }
        XCTAssertEqual(lane("card_page", "other"), .urgent)
    }

    /// The page was made before the thread was deleted, and before another one changed.
    func testAThreadRemovedWhileItsPageIsOnTheWayStaysAway() async throws {
        let host = try await connect(Script([read(1), read(2)], ends: [1, 2]))
        await answer(host, [card("deleted"), card("changed")])
        await host.emit(["type": "card_removed", "subId": "cards", "threadId": "deleted", "cardSeq": 9])
        await host.emit(["type": "card_changed", "subId": "cards", "card": card("changed", title: "New name")])
        try await host.answer(XCTUnwrap(requests(host).first), cards: [card("deleted"), card("changed", title: "Old name"), card("other")], before: nil, remaining: 0)
        XCTAssertEqual(shown(host), ["changed", "other"])
        XCTAssertEqual(host.client.frames.liveThreads().first { $0.id == Host.scoped("changed") }?.title, "New name")
        await host.emit(["type": "card_changed", "subId": "cards", "card": card("deleted")])
        XCTAssertEqual(shown(host), ["changed", "other", "deleted"], "the host sent it again")
    }

    /// Which pages a removal counts for.
    func testARemovalCountsForThePagesOfItsComputer() {
        let reads = LiveMainListReads(), group = Self.read(1).id
        reads.begin(subID: "main-list-1", group: group, held: { [] }, finish: { _ in })
        func listed(_ id: String, from environmentID: String, page: String = "main-list-1") -> Bool {
            !reads.note([["id": id]], subID: page, environmentID: environmentID, scopedIDs: [id]).isEmpty
        }
        let own = Host.scoped("a"), other = Host.scoped("b")
        reads.noteRemoved(own, environmentID: "hub")
        XCTAssertTrue(listed(own, from: Host.env), "a computer that links to it speaks for its own pages only")
        reads.noteRemoved(other, environmentID: Host.env)
        XCTAssertFalse(listed(other, from: Host.env))
        XCTAssertFalse(listed(other, from: "hub"), "the thread's own computer speaks for every page")
        _ = reads.missing(from: group)
        reads.begin(subID: "main-list-2", group: group, held: { [] }, finish: { _ in })
        XCTAssertTrue(listed(other, from: Host.env, page: "main-list-2"), "a new read starts over")
    }

    /// Two computers are paired, and one still has a group that is not read to its end. The other one starts over: what it said before
    /// is older than the pages it sends now.
    func testAComputerThatStartsOverTakesItsOldWordBack() {
        let reads = LiveMainListReads(), own = Self.read(1).id, other = FfiFillGroupId(hostId: "hub", nodeId: nil, groupKey: "project:p2")
        let linked = FfiFillGroupId(hostId: "hub", nodeId: "node-b", groupKey: "project:p3")
        let thread = Host.scoped("a"), behind = HostScopedThreadID.format(environmentID: "laptop", threadID: "b")
        func listed(_ id: String, group: FfiFillGroupId, page: String) -> Bool {
            reads.begin(subID: page, group: group, held: { [] }, finish: { _ in })
            return !reads.note([["id": id]], subID: page, environmentID: group.hostId, scopedIDs: [id]).isEmpty
        }
        reads.begin(subID: "main-list-1", group: own, held: { [] }, finish: { _ in })
        reads.begin(subID: "main-list-2", group: other, held: { [] }, finish: { _ in })
        _ = reads.note([["id": "a"]], subID: "cards", environmentID: Host.env, scopedIDs: [thread])
        _ = reads.note([["id": "b"]], subID: "cards", environmentID: "hub", scopedIDs: [behind])
        XCTAssertFalse(listed(thread, group: own, page: "main-list-3"), "the live card is newer")
        reads.forget(.init(hostID: Host.env))
        XCTAssertTrue(listed(thread, group: own, page: "main-list-4"))
        XCTAssertFalse(listed(behind, group: linked, page: "main-list-5"))
        reads.end(.init(hostID: "hub", node: ("node-b", "laptop")))
        XCTAssertTrue(listed(behind, group: linked, page: "main-list-6"))
    }

    /// Threads whose coordinator a computer does not report stay when another computer connects, and leave when they are deleted.
    func testUnreportedThreadsBelongToTheirComputer() async throws {
        let host = try await connect(Script([], ends: []))
        let fills = host.client.frames.mainListFills
        await answer(host, [card("one"), card("two")])
        fills.setUnreported(host.client.frames.liveThreads(), machineID: Host.env, hostID: Host.env)
        XCTAssertTrue(fills.open(environmentID: "other", socketID: "s"))
        XCTAssertEqual(fills.unreported(machineID: nil).count, 2)
        await host.emit(["type": "card_removed", "subId": "cards", "threadId": "one", "cardSeq": 9])
        XCTAssertEqual(fills.unreported(machineID: Host.env).map(\.id), [Host.scoped("two")])
        XCTAssertTrue(fills.open(environmentID: Host.env, socketID: "new"))
        XCTAssertTrue(fills.unreported(machineID: nil).isEmpty)
    }

    /// The same for a machine behind the computer: it goes offline before it was read, and the computer stays.
    func testALinkedMachineThatWentOfflineHalfReadStillFills() async throws {
        let host = try await connect(Script([read(1)], ends: [1]))
        await answer(host, [card("a"), card("far").merging(["machine": ["nodeId": "node-b", "name": "b"]]) { $1 }])
        try await host.answer(XCTUnwrap(requests(host).last), cards: [card("a")], before: nil, remaining: 0)
        XCTAssertEqual(host.client.machinesNotAnswered(), ["node-b"])
    }

    private func savedRecord(_ id: String, on machineID: String, running: Bool = false) -> NativeShellCardRecord {
        var record = NativeShellCardRecord(
            environmentID: machineID, threadID: id, title: id, projectName: "", previewText: "", status: running ? "running" : "idle", running: running,
            needsYou: false, archived: false, pinned: false, ownedAgent: false, unreadCount: 0, updatedAtMs: 1
        )
        record.readFold(from: card(id))
        return record
    }

    private func listed(_ host: Host) async throws -> Set<String> {
        let page = try await host.client.searchThreads(query: ThreadSearchQuery(query: "", limit: 5_000, rootOnly: true))
        return Set(page.items.map { HostScopedThreadID.rawThreadID(from: $0.id) })
    }

    /// After a launch the first card of a linked machine comes before the host said which machines there are, and long before the
    /// pages. The machine's other saved threads stay all the while.
    func testSavedThreadsOfALinkedMachineStayFromTheLaunchToTheirPages() async throws {
        let node = ["nodeId": "node-b", "name": "b"], all = Set((0..<6).map { "far\($0)" })
        let linked = FfiFillRead(token: 1, id: FfiFillGroupId(hostId: Host.env, nodeId: "node-b", groupKey: "project:p1"),
                                 projectPageJson: #"{"kind":"group","nodeId":"node-b","groupKey":"project:p1","limit":100,"before":null}"#)
        let host = try await Host.connect { client, fake in
            client.frames.mainListFills.planner = Script([linked], ends: [1])
            client.cachedHotShellSnapshot = nil
            fake.shellCards = all.sorted().map { self.savedRecord($0, on: "node-b") }
            fake.shellSummaryResult = Self.summary(["node-b"])
        }
        var seen = try await listed(host)
        XCTAssertEqual(seen, all, "before anything came")
        await host.sayHello(Host.newHost)
        await host.emit(["type": "cards_changed", "subId": "cards", "cards": [card("far0", running: true).merging(["machine": node]) { $1 }]])
        seen = try await listed(host)
        XCTAssertEqual(seen, all, "after its first card")
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        seen = try await listed(host)
        XCTAssertEqual(seen, all, "after the answer")
        await host.emit(Self.rollups([Self.project("p1", total: 5)]).merging(["nodeId": "node-b"]) { $1 })
        seen = try await listed(host)
        XCTAssertEqual(seen, all, "after its counts")
        try await host.answer(XCTUnwrap(requests(host).last), cards: (0..<5).map { card("far\($0)").merging(["machine": node]) { $1 } }, before: nil, remaining: 0)
        seen = try await listed(host)
        XCTAssertEqual(seen, all.subtracting(["far5"]), "its pages say which ones there are")
    }

    /// Two computers are paired and one is away. The other one fills more threads than the saved first screen holds.
    func testAPairedComputerThatIsAwayKeepsItsThreads() async throws {
        let away = Set((0..<30).map { "away\($0)" })
        let host = try await Host.connect { client, fake in
            client.frames.mainListFills.planner = Script([Self.read(1)], ends: [1])
            client.lock.withLock {
                client.pairedMachines["env-away"] = PersistedPairedMachineRecord(
                    environmentID: "env-away", nodeID: "node-away", displayName: "Away", remoteNoisePubB64: "", relays: [], direct: [], hostAddress: "",
                    routeKindRaw: ConnectionRouteKind.penRelay.rawValue
                )
            }
            fake.shellCards = away.sorted().map { self.savedRecord($0, on: "env-away", running: $0 == "away3") }
        }
        await host.sayHello(Host.newHost)
        await answer(host, [card("busy", running: true)])
        try await host.answer(XCTUnwrap(requests(host).last), cards: (0..<300).map { card("t\($0)") }, before: nil, remaining: 0)
        for round in 0..<3 {
            _ = host.client.buildWorkspaceSnapshot()
            host.client.lock.withLock { host.client.hotShellLastPersistAt = .distantPast; host.client.hotShellLastPreBuildKey = "" }
            let seen = try await listed(host)
            XCTAssertEqual(away.subtracting(seen), [], "round \(round)")
            XCTAssertEqual(seen.count, 331)
        }
        XCTAssertEqual(Set(host.fake.shellCards.filter { $0.environmentID == "env-away" }.map(\.threadID)), away, "the saved ones stay")
    }

    /// The connection stands, and the computer never answers. Nothing is taken away, however often the phone tries again.
    func testAComputerThatNeverAnswersTakesNothingAway() async throws {
        let saved = Set((0..<8).map { "s\($0)" })
        var host = try await Host.connect { client, fake in
            client.frames.mainListFills.planner = Script([Self.read(1)], ends: [1])
            fake.shellCards = saved.sorted().map { self.savedRecord($0, on: Host.env) }
        }
        for round in 0..<3 {
            var seen = try await listed(host)
            XCTAssertEqual(seen, saved, "connected, round \(round)")
            if round > 0 { await host.sayHello(Host.newHost) }
            if round > 1 { await host.emit(["type": "cards_changed", "subId": "cards", "cards": [card("s0", running: true)]]) }
            seen = try await listed(host)
            XCTAssertEqual(seen, saved, "no answer, round \(round)")
            _ = host.client.buildWorkspaceSnapshot()
            await host.goAway()
            seen = try await listed(host)
            XCTAssertEqual(seen, saved, "gone, round \(round)")
            XCTAssertEqual(Set(host.fake.shellCards.map(\.threadID)), saved)
            host = await host.connectAgain()
        }
    }

    private static func summary(_ machines: [String]) -> NativeShellSummaryRecord {
        NativeShellSummaryRecord(machines: machines.map { NativeShellMachineCountRecord(machineID: $0, totalCards: 6, archivedCards: 0, runningCards: 0, needsYouCards: 0) })
    }

    /// A computer is paired but away, and a hub answers for it. Its threads that ended leave the saved list, as nobody else says so.
    func testAPairedComputerThatIsAwayIsCleanedUpThroughAHub() async throws {
        let host = try await connect(Script([], ends: []))
        func saved(_ id: String) -> NativeShellCardRecord {
            NativeShellCardRecord(environmentID: Host.env, threadID: id, title: id, projectName: "", previewText: "", status: "running", running: true,
                                  needsYou: false, archived: false, pinned: false, ownedAgent: false, unreadCount: 0, updatedAtMs: 1)
        }
        host.fake.shellCards = [saved("ended"), saved("runs")]
        host.client.dropUnansweredSavedCards(environmentID: "hub", answered: [], machines: [Host.env], keeping: .none)
        XCTAssertEqual(host.fake.shellCards.count, 2, "it is connected and speaks for itself")
        await host.goAway()
        host.client.dropUnansweredSavedCards(environmentID: "hub", answered: [Host.scoped("runs")], machines: [Host.env], keeping: .mainList)
        XCTAssertEqual(host.fake.shellCards.map(\.threadID), ["runs"])
    }

    /// Threads without a reported coordinator go with their machine.
    func testUnreportedThreadsGoWithTheirMachine() async throws {
        let host = try await connect(Script([], ends: []))
        let fills = host.client.frames.mainListFills
        await answer(host, [card("one")])
        let rows = host.client.frames.liveThreads()
        fills.setUnreported(rows, machineID: "node-b", hostID: Host.env)
        await host.emit(["type": "cards_reset", "subId": "cards", "reason": "epoch_changed", "machine": ["nodeId": "node-b", "name": "b"]])
        XCTAssertEqual(fills.unreported(machineID: "node-b").count, 1, "it only starts over")
        await host.emit(["type": "cards_reset", "subId": "cards", "reason": "thread_missing", "machine": ["nodeId": "node-b", "name": "b"]])
        XCTAssertTrue(fills.unreported(machineID: nil).isEmpty)
    }

    /// With a dead connection every page fails while it is sent. That must not nest, as a list can have hundreds of groups.
    func testPagesThatCanNotBeSentDoNotNest() {
        let fills = LiveMainListFills()
        var depth = 0, deepest = 0, rounds = 0
        func round() {
            (depth, rounds) = (depth + 1, rounds + 1)
            deepest = max(deepest, depth)
            if rounds < 500 { fills.inRounds(round) }
            depth -= 1
        }
        fills.inRounds(round)
        XCTAssertEqual([rounds, deepest], [500, 1])
        fills.inRounds(round)
        XCTAssertEqual(rounds, 501, "the next one starts again")
    }

    /// A computer goes away before its threads were read. Its saved ones stay on the saved first screen.
    func testAComputerThatDroppedOutHalfReadStillFills() async throws {
        let host = try await connect(Script([read(1)], ends: [1]))
        await answer(host, [card("busy", running: true)])
        await host.goAway()
        XCTAssertEqual(host.client.machinesNotAnswered(), [Host.env])
        let next = await host.connectAgain()
        await next.sayHello(Host.newHost)
        await answer(next, [card("busy", running: true)])
        try await next.answer(XCTUnwrap(requests(next).last), cards: [card("a")], before: nil, remaining: 0)
        XCTAssertEqual(next.client.machinesNotAnswered(), [])
        await next.goAway()
        XCTAssertEqual(next.client.machinesNotAnswered(), [], "it was read to its end")
    }
}
