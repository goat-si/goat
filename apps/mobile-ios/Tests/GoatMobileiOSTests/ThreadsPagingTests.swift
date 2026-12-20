import XCTest
@testable import GoatMobileiOSCore

/// R7-07: the Threads list pages through the host (RN `usePagedThreadList.ts`, `useRustShellQueries.ts`): the first
/// request asks for max(50, 10 + 50) rows, each Show more adds 20 window rows and 50 host rows, and the footer reads
/// "Show more ({count})", "Loading" or "Load failed · Retry".
@MainActor
final class ThreadsPagingTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func page(_ count: Int, total: Int? = nil, more: Bool = false) -> ThreadPageResult {
        ThreadPageResult(items: (0..<count).map { F.thread("t\($0)") }, nextCursor: more ? "next" : nil,
                         hasMore: more, totalCount: total ?? count)
    }

    func testFirstPageAsksForSixtyRowsAndOffersShowMore() async {
        let host = ThreadsHostDouble { _ in self.page(60, total: 80, more: true) }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        let browse = host.queries.filter { $0.runStates == nil }
        XCTAssertEqual(browse.map(\.limit), [60])
        XCTAssertEqual(browse.first?.query, "")
        XCTAssertEqual(browse.first?.rootOnly, true)
        let paging = vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Show more (70)", "50 rows past the window plus 20 remaining unloaded host rows (80 - 60)")
        XCTAssertFalse(vm.showLessAvailable)
    }

    func testShowMoreGrowsTheWindowAndTheHostRequest() async {
        let host = ThreadsHostDouble { _ in self.page(60, more: true) }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        vm.showMore()
        XCTAssertEqual(vm.pageLimit, 30)
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.filter { $0.cursor == nil && $0.runStates == nil }.map(\.limit), [60, 130],
                       "each load starts with the full budget")
        XCTAssertTrue(vm.showLessAvailable)
        vm.showLess()
        XCTAssertEqual(vm.pageLimit, 10)
    }

    func testAFailedPageOffersRetryWithoutGrowing() async {
        let host = ThreadsHostDouble { _ in throw GoatCoreError.rpcFailure(message: "offline") }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        let paging = vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Load failed · Retry")
        vm.showMore()
        XCTAssertEqual(vm.pageLimit, 10, "a retry asks for the same page")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.map(\.limit), [60, 60])
    }

    func testAPendingPageReadsLoading() async {
        let host = ThreadsHostDouble(gated: true) { _ in self.page(5) }
        let vm = F.viewModel()
        let load = Task { await vm.loadPage(fetch: host.fetch) }
        await host.waitUntilRequested()
        let paging = vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Loading")
        host.release()
        await load.value
        XCTAssertNil(vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil)),
                     "nothing more to show")
    }

    func testTheMachineFilterScopesTheHostRequest() async {
        let host = ThreadsHostDouble { _ in self.page(3) }
        let vm = F.viewModel()
        vm.selectMachine("mbp")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.first?.machineID, "mbp")
    }

    func testUnknownTotalHasMoreShowsPlainShowMoreWithoutFakePlusOne() async {
        let host = ThreadsHostDouble { query in
            guard query.runStates == nil else {
                return ThreadPageResult(items: [], nextCursor: nil, hasMore: false, totalCount: 0)
            }
            return ThreadPageResult(items: (0..<5).map { F.thread("t\($0)") }, nextCursor: "c1",
                                    hasMore: true, totalCount: 0)
        }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(vm.pager.unloadedCount, 0)
        XCTAssertTrue(vm.pager.hasUnknownMore)
        let paging = vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Show more", "unknown totalCount must never fabricate a +1 count")
        XCTAssertEqual(paging?.hasUnknownMore, true)
        XCTAssertEqual(paging?.hidden, 0)
    }

    func testThousandFoldedChildrenDoNotStarveBrowsePageOneRoots() async throws {
        let foldedChildren = (0..<1_000).map { idx in
            ThreadSummary(
                id: "child-\(idx)",
                title: "Launched child \(idx)",
                projectName: "goat",
                machineName: "mac-studio",
                previewText: "",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                isArchived: false,
                machineID: "mac-studio",
                launchedBy: "launch",
                launchedByVia: "thread_launch",
                lineageParentThreadID: "root-0"
            )
        }
        let roots = (0..<15).map { F.thread("root-\($0)") }
        let snapshot = WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: nil,
            machines: [],
            bots: [],
            threads: foldedChildren + roots,
            inboxItems: [],
            librarySections: []
        )
        let client = PreviewGoatCoreClient(snapshot: snapshot, page2Threads: [], messagesByThreadID: [:])
        let vm = F.viewModel()
        await F.loadHostPage(vm, client)

        XCTAssertEqual(vm.pager.hostCount, 15, "folded children must not consume browse page 1 slots")
        XCTAssertEqual(vm.pager.totalCount, 15)
        XCTAssertFalse(vm.pager.hasMore)
        let listed = vm.listedThreads(snapshot: snapshot)
        XCTAssertEqual(listed.map(\.id), roots.map(\.id))
        let layout = vm.layout(threads: listed, selectedThreadID: nil)
        XCTAssertEqual(layout.rows.count, 10)
        XCTAssertEqual(vm.paging(layout: layout)?.label, "Show more (5)")

        // Searching keeps rootOnly == false so folded children stay searchable.
        let searchResult = try await client.searchThreads(
            query: ThreadSearchQuery(query: "Launched child 999", limit: 20, rootOnly: false)
        )
        XCTAssertEqual(searchResult.items.map(\.id), ["child-999"])
    }

    func testRootClassificationAndColdStartShellCardLineage() {
        let regular = F.thread("root")
        XCTAssertTrue(regular.isTopLevelRoot)

        let sideChat = ThreadSummary(
            id: "side", title: "Side", projectName: "goat", machineName: "mac", previewText: "",
            runState: .idle, unreadCount: 0, isPinned: true, machineID: "mac", sideChatOfThreadID: "root"
        )
        XCTAssertFalse(sideChat.isTopLevelRoot)

        let subagent = ThreadSummary(
            id: "sub", title: "Sub", projectName: "goat", machineName: "mac", previewText: "",
            runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac", lineageRelationship: "subagent"
        )
        XCTAssertFalse(subagent.isTopLevelRoot)

        let codingBotSubagent = ThreadSummary(
            id: "bot-code", title: "Bot Code", projectName: "goat", machineName: "mac", previewText: "",
            runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac",
            botWorkKind: "coding", lineageRelationship: "subagent"
        )
        XCTAssertTrue(codingBotSubagent.isTopLevelRoot)

        let pinnedLaunch = ThreadSummary(
            id: "pinned-launch", title: "Pinned", projectName: "goat", machineName: "mac", previewText: "",
            runState: .idle, unreadCount: 0, isPinned: true, machineID: "mac", launchedBy: "launch"
        )
        XCTAssertTrue(pinnedLaunch.isTopLevelRoot)

        let promoted = ThreadSummary(
            id: "promoted", title: "Promoted", projectName: "goat", machineName: "mac", previewText: "",
            runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac", launchedBy: "promotion"
        )
        XCTAssertTrue(promoted.isTopLevelRoot)

        let remoteDelegated = ThreadSummary(
            id: "remote-del", title: "Remote", projectName: "goat", machineName: "mac-2", previewText: "",
            runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-2",
            launchedBy: "launch", launchedByVia: "delegate_task", launchedByEnvironmentID: "mac-1"
        )
        XCTAssertFalse(remoteDelegated.isTopLevelRoot)

        // Cold-start SQLite jsonBlob lineage extraction carries through NativeShellCardRecord -> ThreadSummary.
        let blob = LiveGoatCoreClientProjections.parseJSONObject("""
        {"parent":{"threadId":"thr-root","relationship":"subagent"},
         "launchedBy":{"kind":"launch","threadId":"thr-root","via":"delegate_task","environmentId":"env-1"},
         "sideChatOf":"thr-main"}
        """)
        let lineage = LiveGoatCoreClientProjections.extractShellCardLineage(from: blob, cardKind: "thread")
        let card = NativeShellCardRecord(
            environmentID: "env-2", threadID: "thr-child", title: "Child", projectName: "goat",
            previewText: "", status: "ready", running: false, needsYou: false, archived: false,
            pinned: false, ownedAgent: true, unreadCount: 0, updatedAtMs: 1_000,
            botSession: lineage.botSession, botWorkKind: lineage.botWorkKind,
            launchedBy: lineage.launchedBy, launchedByVia: lineage.launchedByVia,
            launchedByEnvironmentID: lineage.launchedByEnvironmentID,
            lineageParentThreadID: lineage.lineageParentThreadID,
            lineageRelationship: lineage.lineageRelationship,
            sideChatOfThreadID: lineage.sideChatOfThreadID
        )
        let projected = LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: { $0 })
        XCTAssertEqual(projected.lineageParentThreadID, "thr-root")
        XCTAssertEqual(projected.lineageRelationship, "subagent")
        XCTAssertEqual(projected.launchedBy, "launch")
        XCTAssertEqual(projected.launchedByVia, "delegate_task")
        XCTAssertEqual(projected.launchedByEnvironmentID, "env-1")
        XCTAssertEqual(projected.sideChatOfThreadID, "thr-main")
        XCTAssertFalse(projected.isTopLevelRoot)
    }
}

/// Records host thread queries; a gated double holds the first request (or the next one after `gateNext()`)
/// until released (no sleeps).
@MainActor
final class ThreadsHostDouble {
    private(set) var queries: [ThreadSearchQuery] = []
    private let respond: (ThreadSearchQuery) throws -> ThreadPageResult
    private var gated: Bool
    private var armedAt = 0
    private var gate: CheckedContinuation<Void, Never>?
    private var requested: CheckedContinuation<Void, Never>?

    init(gated: Bool = false, respond: @escaping (ThreadSearchQuery) throws -> ThreadPageResult) {
        self.gated = gated
        self.respond = respond
    }

    var fetch: @MainActor (ThreadSearchQuery) async throws -> ThreadPageResult {
        { [self] query in
            queries.append(query)
            if gated {
                gated = false
                requested?.resume()
                requested = nil
                await withCheckedContinuation { gate = $0 }
            }
            return try respond(query)
        }
    }

    func waitUntilRequested() async {
        if queries.count > armedAt { return }
        await withCheckedContinuation { requested = $0 }
    }

    /// Holds the next request until `release()`.
    func gateNext() {
        gated = true
        armedAt = queries.count
    }

    func release() {
        gate?.resume()
        gate = nil
    }
}
