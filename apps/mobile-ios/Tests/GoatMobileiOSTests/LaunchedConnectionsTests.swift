import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Groups while computers go away, come back, answer late or report the same machine twice.
@MainActor
final class LaunchedConnectionsTests: XCTestCase {
    private typealias Host = LaunchedHost
    private typealias Client = ScriptedGroupsClient

    private func shown(_ host: Host) -> Set<String> {
        Set(host.client.frames.liveThreads().map { HostScopedThreadID.rawThreadID(from: $0.id) })
    }
    private func ids(_ model: GroupSheetModel) -> [String] { model.threads.map(\.id) }

    // MARK: A sheet while the computer is away

    func testTheGroupsOfAComputerThatIsAwayStayAndCanNotBeLoaded() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        await host.emit(["type": "card_changed", "card": Host.card("lead")])
        await host.emit(Host.rollups("lead", total: 60))
        await host.goAway()
        func assertItFails(_ note: String) async throws {
            let lead = try XCTUnwrap(host.client.frames.liveThreads().first)
            let model = GroupSheetModel(thread: lead, counts: try XCTUnwrap(lead.childCounts.group), client: host.client)
            await model.loadMore()
            XCTAssertTrue(model.loadFailed && model.hasMore, note)
        }
        func sheetRequests() -> Int { host.frames("subscribe_cards").count { ($0["subId"] as? String)?.hasPrefix(sheetPageSubId(unique: "")) == true } }
        try await assertItFails("away")
        let next = await host.connectAgain()
        try await assertItFails("no hello on this connection")
        XCTAssertEqual(sheetRequests(), 0)

        await next.sayHello(Host.newHost)
        let client = host.client, source = try XCTUnwrap(client.launchedGroupSources(threadID: Host.scoped("lead"), machineID: Host.env).first)
        let load = Task { try await client.loadLaunchedGroupPage(source, cursor: nil) }
        try await next.answer(try await next.sheetRequest(), cards: [Host.card("c", launcher: "lead")], before: nil, remaining: 0)
        let page = try await load.value
        XCTAssertEqual(page.threads.count, 1)
    }

    func testASocketThatReplacesAnotherStartsWithoutItsHello() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        XCTAssertTrue(host.client.frames.fleetPages.supportsZeroIdle(for: Host.env))
        _ = await host.connectAgain()
        XCTAssertFalse(host.client.frames.fleetPages.supportsZeroIdle(for: Host.env))
    }

    func testAComputerThatDoesNotCountGroupsHasNone() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        await host.emit(["type": "card_changed", "card": Host.card("lead")])
        await host.emit(Host.rollups("lead", total: 60))
        await host.goAway()
        let next = await host.connectAgain()
        await next.sayHello(["launch_pages/1"])
        XCTAssertNil(host.client.frames.liveThreads().first?.childCounts.group)
        XCTAssertEqual(host.client.launchedGroupSources(threadID: Host.scoped("lead"), machineID: Host.env).map(\.kind), [.children(parentRawID: "lead")])
    }

    func testASheetStartsAgainOnlyForAListItDoesNotKnow() async {
        let client = Client(), counts = LaunchedGroupCounts(total: 30)
        client.sources = []
        var children = ThreadChildCounts()
        children.group = counts
        let model = GroupSheetModel(thread: Client.thread("lead").thread.copying(childCounts: children), counts: counts, client: client)
        model.filter = .all
        await model.loadMore()
        XCTAssertTrue(model.loadFailed && model.hasMore, "counts that nobody can be asked for")

        client.sources = [Client.source("g", total: 30)]
        client.queue(LaunchedGroupPage(threads: (0..<25).map { Client.thread("a\($0)") }, nextCursor: "c1", remaining: 5))
        XCTAssertTrue(model.takeSources(of: client))
        XCTAssertEqual(model.filter, .all)
        await model.loadMore()
        XCTAssertEqual(model.threads.count, 25)

        client.sources = [Client.source("g", total: 31)]
        XCTAssertFalse(model.takeSources(of: client), "another count is no other list")
        XCTAssertEqual(model.threads.count, 25)
        client.sources = []
        XCTAssertFalse(model.takeSources(of: client))
        XCTAssertTrue(model.hasMore, "what was not loaded is still missing")
        client.queueFailure()
        await model.loadMore()
        XCTAssertTrue(model.loadFailed)
        XCTAssertEqual(client.requests.map(\.cursor), [nil, "c1"])
    }

    func testAnOpenSheetLoadsWhenItsComputerReportsTheGroup() async throws {
        let host = try await Host.connect(capabilities: ["zero_idle_bootstrap/1"]), viewModel = ThreadListFixtures.viewModel()
        await host.emit(["type": "card_changed", "card": Host.card("lead")])
        viewModel.noteWorkspaceThreads(host.client.frames.liveThreads())
        let model = GroupSheetModel(thread: try XCTUnwrap(host.client.frames.liveThreads().first), counts: LaunchedGroupCounts(), client: host.client)
        await model.loadMore()
        XCTAssertFalse(model.hasMore)
        await host.emit(Host.rollups("lead", total: 60))
        viewModel.noteWorkspaceThreads(host.client.frames.liveThreads())
        await viewModel.syncGroupSheet(model, client: host.client)
        let request = try await host.sheetRequest()
        XCTAssertEqual((request["projectPage"] as? [String: Any])?["groupKey"] as? String, "thread:lead")
        XCTAssertTrue(model.hasMore)
        XCTAssertEqual(model.counts.total, 60)
        XCTAssertEqual(model.counted.map(\.group.latestSeq), [40])
        model.close()
    }

    func testAPageOfTheListsBeforeDoesNotEnterTheSheet() async {
        let client = Client(), model = GroupSheetModel(thread: Client.thread("lead").thread, counts: LaunchedGroupCounts(total: 3), client: client)
        client.queue(LaunchedGroupPage(threads: [Client.thread("old")]))
        client.onLoad = {
            client.onLoad = nil
            client.sources = [Client.source("other")]
            XCTAssertTrue(model.takeSources(of: client))
        }
        await model.loadMore()
        XCTAssertEqual(ids(model), [])
        client.queue(LaunchedGroupPage(threads: [Client.thread("new")]))
        await model.loadMore()
        XCTAssertEqual(ids(model), ["new"])
        XCTAssertFalse(model.hasMore)
    }

    // MARK: Finished threads that are not sent any more

    func testAFinishedThreadStaysInTheSheetWhileItIsStillCounted() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        await host.emit(["type": "card_changed", "card": Host.card("lead")])
        await host.emit(Host.rollups("lead", total: 5))
        let lead = try XCTUnwrap(host.client.frames.liveThreads().first), counts = LaunchedGroupCounts(total: 5)
        let model = GroupSheetModel(thread: lead, counts: counts, client: host.client)
        model.filter = .all
        let live = [Client.thread("quiet"), Client.thread("news", unread: true), Client.thread("runs", .working), Client.thread("moved")]
        model.takeLive(live, coordinator: lead, counts: counts, nested: [:])
        model.takeLive([], coordinator: lead, counts: counts, nested: [:], isInList: { $0 == "moved" })
        XCTAssertEqual(ids(model), ["quiet"])
        XCTAssertEqual(model.threads.map(\.isListed), [false])

        let deleted = GroupSheetModel(thread: lead, counts: counts, client: host.client)
        deleted.filter = .all
        deleted.takeLive([Client.thread("quiet")], coordinator: lead, counts: counts, nested: [:])
        deleted.takeLive([], coordinator: lead, counts: LaunchedGroupCounts(total: 4), nested: [:])
        XCTAssertEqual(ids(deleted), [], "the total dropped")
    }

    // MARK: A slow linked machine

    func testTheThreadsOfASlowMachineGoWhenItsOwnAnswerIsComplete() async throws {
        let host = try await Host.connect()
        await host.emit(["type": "cards_changed", "cards": [
            Host.card("gone", running: true), Host.card("stays", running: true),
            Host.card("slow-gone", running: true, node: "node-slow"), Host.card("slow-stays", running: true, node: "node-slow"),
            Host.card("unlinked", running: true, node: "node-unlinked"),
        ]])
        await host.sayHello(Host.newHost)
        let subID = try XCTUnwrap(host.frames("subscribe_cards").last?["subId"] as? String)
        func caughtUp(_ nodes: [String]) -> [String: Any] {
            ["type": "cards_caught_up", "subId": subID, "cursor": ["epoch": "e", "cardSeq": 1, "remotes": nodes.map { ["nodeId": $0, "epoch": "e", "cardSeq": 1] }] as [String: Any]]
        }
        await host.emit(["type": "cards_changed", "subId": subID, "cards": [Host.card("stays", running: true)]])
        await host.emit(caughtUp([]))
        XCTAssertEqual(shown(host), ["stays", "slow-gone", "slow-stays", "unlinked"])
        await host.emit(["type": "cards_changed", "subId": subID, "cards": [Host.card("slow-stays", running: true, node: "node-slow")]])
        await host.emit(caughtUp(["node-slow"]))
        XCTAssertEqual(shown(host), ["stays", "slow-stays", "unlinked"])
        await host.emit(caughtUp(["node-slow"]))
        XCTAssertEqual(shown(host), ["stays", "slow-stays", "unlinked"])
    }

    func testAResetOfOneMachineDoesNotEmptyTheAnswerOfTheOthers() async throws {
        let host = try await Host.connect()
        await host.sayHello(Host.newHost)
        let subID = try XCTUnwrap(host.frames("subscribe_cards").last?["subId"] as? String)
        await host.emit(["type": "cards_changed", "subId": subID, "cards": [Host.card("here", running: true)]])
        await host.emit(["type": "cards_reset", "subId": subID, "machine": ["nodeId": "node-slow", "name": "Slow"]])
        await host.emit(["type": "cards_caught_up", "subId": subID, "cursor": ["epoch": "e", "cardSeq": 1] as [String: Any]])
        XCTAssertEqual(shown(host), ["here"])
    }

    // MARK: Two reports of one machine, and several connections

    private func report(_ store: LiveGroupsAndJobsStore, _ catalog: LiveHostCatalogStore, from environmentID: String, node: String? = nil, total: Int) {
        let frame = Host.rollups("lead", total: total, node: node)
        _ = store.applyRollups(frame, rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame), environmentID: environmentID, catalog: catalog)
    }

    func testTheCopyOfALinkedMachineIsUsedOnlyWhileTheMachineItselfIsAway() {
        let store = LiveGroupsAndJobsStore(), catalog = LiveHostCatalogStore()
        catalog.recordLocalNodeID("node_b", forTransport: "env_b")
        func used() -> [String] { store.groups(ownedBy: "env_b::lead").map { "\($0.environmentID) \($0.group.counts.total)" } }
        report(store, catalog, from: "env_a", node: "node_b", total: 5)
        report(store, catalog, from: "env_b", total: 6)
        XCTAssertEqual(used(), ["env_b 6"])
        store.disconnect(environmentID: "env_b", catalog: catalog)
        XCTAssertEqual(used(), ["env_a 5"])
        report(store, catalog, from: "env_b", total: 6)
        XCTAssertEqual(used(), ["env_b 6"])
        store.disconnect(environmentID: "env_a", catalog: catalog)
        store.disconnect(environmentID: "env_b", catalog: catalog)
        XCTAssertEqual(used(), ["env_b 6"], "both are away, and its own is the better one")
        store.clearEnvironment("env_b", catalog: catalog)
        XCTAssertEqual(used(), ["env_a 5"])
    }

    func testASheetDoesNotGoBackToAnOlderListThatWasReadySlowly() async {
        let client = SlowFirstLifecycleClient(), viewModel = ThreadListFixtures.viewModel()
        func threads(_ status: ThreadListStatus) -> [ThreadSummary] {
            [ThreadListFixtures.thread("lead"), ThreadSummary(
                id: "c", title: "c", projectName: "goat", machineName: "Studio", previewText: "", runState: status.runState, unreadCount: 0, isPinned: false,
                machineID: "mac-studio", status: status, launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "lead", via: "thread_launch")
            )]
        }
        let model = GroupSheetModel(thread: ThreadListFixtures.thread("lead"), counts: LaunchedGroupCounts(total: 1), client: nil)
        model.filter = .all
        viewModel.noteWorkspaceThreads(threads(.working))
        let older = Task { await viewModel.syncGroupSheet(model, client: client) }
        await client.waitForFirstCall()
        viewModel.noteWorkspaceThreads(threads(.ready))
        await viewModel.syncGroupSheet(model, client: client)
        client.release()
        await older.value
        XCTAssertEqual(model.threads.map(\.thread.status), [.ready])
    }

    /// Every host has its own connection, and so its own thread. The last result has to hold what all of them reported.
    func testResultsOfSeveralConnectionsDoNotReplaceNewerOnes() {
        for round in 0..<400 {
            let store = LiveGroupsAndJobsStore(), catalog = LiveHostCatalogStore()
            let frames = (0..<6).map { ("env_\($0)", Host.rollups("lead", total: $0 + 1)) }.map { ($0.0, $0.1, LiveGoatCoreClientProjections.encodeJSON($0.1)) }
            nonisolated(unsafe) let shared = frames
            DispatchQueue.concurrentPerform(iterations: frames.count) { index in
                _ = store.applyRollups(shared[index].1, rawJSON: shared[index].2, environmentID: shared[index].0, catalog: catalog)
            }
            let known = (0..<6).filter { !store.groups(ownedBy: "env_\($0)::lead").isEmpty }
            guard known.count == 6 else { return XCTFail("round \(round) lost the counts of \(6 - known.count) hosts") }
        }
    }
}

/// The first call for the lifecycle of threads answers when the test says so, and later ones at once.
private final class SlowFirstLifecycleClient: GoatCoreClientForwarding, ThreadListActionsClient, @unchecked Sendable {
    private let base = PreviewGoatCoreClient(), called = AsyncStream<Void>.makeStream(), released = AsyncStream<Void>.makeStream()
    private let lock = NSLock()
    private var isFirst = true

    func waitForFirstCall() async { for await _ in called.stream { return } }
    func release() { released.continuation.yield() }

    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot {
        if lock.withLock({ defer { isFirst = false }; return isFirst }) {
            called.continuation.yield()
            for await _ in released.stream { break }
        }
        return .empty
    }
    func settleThread(threadID: String) async throws {}
    func unsettleThread(threadID: String) async throws {}
    func snoozeThread(threadID: String, until: Date) async throws {}
    func unsnoozeThread(threadID: String) async throws {}
    func renameThread(threadID: String, title: String) async throws {}
    func deleteThread(threadID: String) async throws {}
    func markThreadUnread(threadID: String) async throws {}
    func markThreadRead(threadID: String, visitedAt: Date?) async throws {}
    func moveThread(threadID: String, direction: ThreadListMoveDirection) async throws {}
    func setThreadAutoSettle(threadID: String, enabled: Bool) async throws {}
    func turnThreadIntoProject(threadID: String) async throws {}
    func regenerateThreadTitle(threadID: String) async throws {}
}
