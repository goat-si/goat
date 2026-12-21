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
        XCTAssertEqual(vm.pager.threads.map(\.id), roots.map(\.id))
        let listed = vm.listedThreads(snapshot: snapshot)
        XCTAssertEqual(listed.filter(\.isTopLevelRoot).map(\.id), roots.map(\.id))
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

    func testRealGoat2ParentRefWithoutRelationshipClassifiesAsSubagent() {
        // P0-1: Real GOAT 2 ParentRef only sends `threadId` + `byItemId` (no `relationship`/`kind` field).
        let rawBlob = LiveGoatCoreClientProjections.parseJSONObject("""
        {"parent":{"threadId":"p1","byItemId":"item-1"}}
        """)
        let lineage = LiveGoatCoreClientProjections.extractShellCardLineage(from: rawBlob, cardKind: "thread")
        XCTAssertEqual(lineage.lineageParentThreadID, "p1")
        XCTAssertEqual(lineage.lineageRelationship, "subagent")
        let card = NativeShellCardRecord(
            environmentID: "env-a", threadID: "sub-real", title: "Subagent", projectName: "goat",
            previewText: "", status: "ready", running: false, needsYou: false, archived: false,
            pinned: false, ownedAgent: true, unreadCount: 0, updatedAtMs: 1_000,
            lineageParentThreadID: lineage.lineageParentThreadID,
            lineageRelationship: lineage.lineageRelationship
        )
        let projected = LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: { $0 })
        XCTAssertEqual(projected.lineageRelationship, "subagent")
        XCTAssertFalse(projected.isTopLevelRoot)

        // Same wire shape via live `card_changed` frame.
        let frames = LiveGoatCoreClientFrames()
        frames.handleInboundFrame(
            environmentID: "env-a",
            rawJSON: """
            {"type":"card_changed","card":{"id":"sub-live","title":"Live Sub","status":"running",
             "parent":{"threadId":"p1","byItemId":"item-1"}}}
            """,
            machineNameLookup: { $0 }
        )
        let live = frames.liveThreads(environmentID: "env-a").first
        XCTAssertEqual(live?.lineageParentThreadID, "p1")
        XCTAssertEqual(live?.lineageRelationship, "subagent")
        XCTAssertEqual(live?.isTopLevelRoot, false)
    }

    func testCodingBotSubagentWithLaunchedByAndRootLauncherEdgeIsolation() {
        // P1-5: Coding-bot subagent never falls through to `launchedBy` folding.
        let codingSubagent = ThreadSummary(
            id: "env-a::bot-code", title: "Bot Code", projectName: "goat", machineName: "Mac A",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-a",
            botWorkKind: "coding", launchedBy: "launch", launchedByVia: "thread_launch",
            lineageParentThreadID: "p1", lineageRelationship: "subagent"
        )
        XCTAssertFalse(codingSubagent.isFoldedChild)
        XCTAssertTrue(codingSubagent.isTopLevelRoot)

        // P1-5: `rootLauncher` only uses `launchedByEnvironmentID` on `launchedBy` edges,
        // NEVER on `sideChatOfThreadID` or local subagent `lineageParentThreadID`.
        let rootA = ThreadSummary(
            id: "env-a::parent-1", title: "Root A", projectName: "goat", machineName: "Mac A",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-a"
        )
        let rootB = ThreadSummary(
            id: "env-b::parent-1", title: "Root B", projectName: "goat", machineName: "Mac B",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-b"
        )
        let sideChatOnB = ThreadSummary(
            id: "env-b::side-1", title: "Side B", projectName: "goat", machineName: "Mac B",
            previewText: "", runState: .running, unreadCount: 0, isPinned: false, machineID: "env-b",
            launchedBy: "launch", launchedByEnvironmentID: "env-a", sideChatOfThreadID: "parent-1"
        )
        let localSubagentOnB = ThreadSummary(
            id: "env-b::sub-1", title: "Sub B", projectName: "goat", machineName: "Mac B",
            previewText: "", runState: .running, unreadCount: 0, isPinned: false, machineID: "env-b",
            launchedBy: "launch", launchedByEnvironmentID: "env-a",
            lineageParentThreadID: "parent-1", lineageRelationship: "subagent"
        )
        let remoteLaunchOnB = ThreadSummary(
            id: "env-b::launch-1", title: "Launch B", projectName: "goat", machineName: "Mac B",
            previewText: "", runState: .running, unreadCount: 0, isPinned: false, machineID: "env-b",
            launchedBy: "launch", launchedByVia: "delegate_task",
            launchedByEnvironmentID: "env-a", lineageParentThreadID: "parent-1"
        )
        let pool = [rootA, rootB, sideChatOnB, localSubagentOnB, remoteLaunchOnB]
        let byID = Dictionary(uniqueKeysWithValues: pool.map { ($0.id, $0) })
        let byScoped = Dictionary(uniqueKeysWithValues: pool.map {
            (HostScopedThreadID.format(environmentID: $0.machineID, threadID: HostScopedThreadID.rawThreadID(from: $0.id)), $0)
        })
        XCTAssertEqual(ThreadSummary.rootLauncher(for: sideChatOnB, byID: byID, byScopedKey: byScoped)?.id, "env-b::parent-1")
        XCTAssertEqual(ThreadSummary.rootLauncher(for: localSubagentOnB, byID: byID, byScopedKey: byScoped)?.id, "env-b::parent-1")
        XCTAssertEqual(ThreadSummary.rootLauncher(for: remoteLaunchOnB, byID: byID, byScopedKey: byScoped)?.id, "env-a::parent-1")
    }

    func testColdStartBrowseDoesNotStarvePageOneAcrossFoldedChildren() async throws {
        // P0-2: 300 folded children ahead of 80 roots in cold-start SQLite never starve Page 1 or truncate hasMore/totalCount.
        let bridge = FakeNativeClientBridge()
        let children = (0..<300).map { idx in
            NativeShellCardRecord(
                environmentID: "env-a", threadID: "child-\(idx)", title: "Child \(idx)", projectName: "goat",
                previewText: "", status: "ready", running: false, needsYou: false, archived: false,
                pinned: false, ownedAgent: true, unreadCount: 0, updatedAtMs: Int64(20_000 - idx),
                launchedBy: "launch", launchedByVia: "thread_launch", lineageParentThreadID: "root-0"
            )
        }
        let roots = (0..<80).map { idx in
            NativeShellCardRecord(
                environmentID: "env-a", threadID: "root-\(idx)", title: "Root \(idx)", projectName: "goat",
                previewText: "", status: "ready", running: false, needsYou: false, archived: false,
                pinned: false, ownedAgent: true, unreadCount: 0, updatedAtMs: Int64(10_000 - idx)
            )
        }
        bridge.shellCards = children + roots
        bridge.shellSummaryResult = NativeShellSummaryRecord(
            totalCards: 380, archivedCards: 0, totalRunning: 0, totalNeedsYou: 0,
            machines: [
                NativeShellMachineCountRecord(
                    machineID: "env-a", totalCards: 380, archivedCards: 0, runningCards: 0, needsYouCards: 0, rootCards: 80
                ),
            ],
            totalRoots: 80
        )
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)

        let page = try await client.searchThreads(query: ThreadSearchQuery(limit: 60, rootOnly: true))
        XCTAssertEqual(page.items.count, 60)
        XCTAssertTrue(page.items.allSatisfy(\.isTopLevelRoot))
        XCTAssertTrue(page.hasMore)
        XCTAssertEqual(page.totalCount, 80)

        // When summary is unavailable, cold-start still reports `hasMore: true` and `totalCount: 0` (unknown more).
        bridge.shellSummaryResult = nil
        let unknownTotalPage = try await client.searchThreads(query: ThreadSearchQuery(limit: 60, rootOnly: true))
        XCTAssertEqual(unknownTotalPage.items.count, 60)
        XCTAssertTrue(unknownTotalPage.hasMore)
        XCTAssertEqual(unknownTotalPage.totalCount, 0)
    }

    func testUnloadedCountAccountsForRescuedActiveRowsAndFetchThreadSummaryPreservesLineage() async throws {
        // P2-4: `ThreadListPager.unloadedCount` subtracts `max(hostCount, threads.count)`.
        let host = ThreadsHostDouble { query in
            if query.runStates == [.running] {
                return ThreadPageResult(items: [F.thread("old-active-1", runState: .running), F.thread("old-active-2", runState: .running)],
                                        nextCursor: nil, hasMore: false, totalCount: 2)
            }
            if query.runStates == [.needsApproval] {
                return ThreadPageResult(items: [], nextCursor: nil, hasMore: false, totalCount: 0)
            }
            return ThreadPageResult(items: (0..<60).map { F.thread("t\($0)") }, nextCursor: "next", hasMore: true, totalCount: 80)
        }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(vm.pager.hostCount, 60)
        XCTAssertEqual(vm.pager.threads.count, 62)
        XCTAssertEqual(vm.pager.unloadedCount, 18, "80 total minus 62 unique loaded rows (60 host + 2 rescued active)")

        // P2-4: `PreviewGoatCoreClient.searchThreads` cursor-page-2 slices `page2Threads` directly.
        let page1Roots = (0..<10).map { F.thread("p1-\($0)") }
        let page2Roots = (0..<5).map { F.thread("p2-\($0)") }
        let preview = PreviewGoatCoreClient(
            snapshot: WorkspaceSnapshot(
                accountInitials: "J", activeMachine: nil, machines: [], bots: [],
                threads: page1Roots, inboxItems: [], librarySections: []
            ),
            page2Threads: page2Roots,
            messagesByThreadID: [:]
        )
        let secondPage = try await preview.searchThreads(query: ThreadSearchQuery(cursor: "cursor-page-2", limit: 3, rootOnly: true))
        XCTAssertEqual(secondPage.items.map(\.id), ["p2-0", "p2-1", "p2-2"])
        XCTAssertTrue(secondPage.hasMore)
        XCTAssertEqual(secondPage.totalCount, 15)

        // P2-4: `LiveGoatCoreClient.fetchThreadSummary` preserves lineage + `launchedByVia`/`launchedByEnvironmentID` on live & cold paths.
        let bridge = FakeNativeClientBridge()
        bridge.shellCards = [
            NativeShellCardRecord(
                environmentID: "env-b", threadID: "thr-cold", title: "Cold Child", projectName: "goat",
                previewText: "", status: "ready", running: false, needsYou: false, archived: false,
                pinned: false, ownedAgent: true, unreadCount: 0, updatedAtMs: 1_000,
                botSession: true, botWorkKind: "general", launchedBy: "launch", launchedByVia: "delegate_task",
                launchedByEnvironmentID: "env-a", lineageParentThreadID: "thr-root",
                lineageRelationship: "launch", sideChatOfThreadID: nil
            ),
        ]
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        let coldSummary = try await client.fetchThreadSummary(
            environmentID: "env-b", rawThreadID: "thr-cold", fallbackPinned: true, fallbackArchived: nil
        )
        XCTAssertTrue(coldSummary.isPinned)
        XCTAssertEqual(coldSummary.launchedBy, "launch")
        XCTAssertEqual(coldSummary.launchedByVia, "delegate_task")
        XCTAssertEqual(coldSummary.launchedByEnvironmentID, "env-a")
        XCTAssertEqual(coldSummary.lineageParentThreadID, "thr-root")
        XCTAssertEqual(coldSummary.lineageRelationship, "launch")

        client.frames.handleInboundFrame(
            environmentID: "env-b",
            rawJSON: """
            {"type":"card_changed","card":{"id":"thr-live","title":"Live Child","status":"running",
             "launchedBy":{"kind":"launch","threadId":"thr-root","via":"delegate_task","environmentId":"env-a"}}}
            """,
            machineNameLookup: { $0 }
        )
        let liveSummary = try await client.fetchThreadSummary(
            environmentID: "env-b", rawThreadID: "thr-live", fallbackPinned: true, fallbackArchived: nil
        )
        XCTAssertTrue(liveSummary.isPinned)
        XCTAssertEqual(liveSummary.launchedBy, "launch")
        XCTAssertEqual(liveSummary.launchedByVia, "delegate_task")
        XCTAssertEqual(liveSummary.launchedByEnvironmentID, "env-a")
        XCTAssertEqual(liveSummary.lineageParentThreadID, "thr-root")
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
