import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Red-first verification suite for Build 18 P0 Real-Device Bugfix: Nested Subthreads (depth 2+).
/// Reproduces TestFlight Build 17 screenshot AA3A5473 where expanding a depth-1 child's
/// `v 1 thread · 1 running •` pill rendered ZERO grandchild rows beneath it.
@MainActor
final class Build18NestedSubthreadsTests: XCTestCase {

    // MARK: - 1. Screenshot AA3A5473 Reproduction: Depth 0 -> 1 -> 2 -> 3 (Local `task.create` + Remote Peer)

    func testScreenshotAA3A5473_Depth1RemoteChildWithActiveLocalTaskCreateGrandchildRendersDepth2And3() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)

        // Depth 0: coordinator on hub
        let coordinator = ThreadSummary(
            id: "env-hub::thr_coord",
            title: "Build 18 Coordinator",
            projectName: "goat",
            machineName: "Mac Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-hub",
            status: .ready,
            updatedAt: base
        )

        // Depth 1: remote lane launched on macbookpro2 with 1 running local child (`childCounts.running == 1`)
        let depth1Lane = ThreadSummary(
            id: "macbookpro2::thr_lane_sidechat",
            title: "[iOS-Build18-ThreadActions-SideChat]",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            status: .ready,
            updatedAt: base.addingTimeInterval(10),
            launchedBy: "launch",
            launchedByVia: "thread_launch",
            launchedByEnvironmentID: "env-hub",
            lineageParentThreadID: "thr_coord",
            lineageRelationship: "launch",
            launchOrigin: ThreadLaunchOrigin(
                kind: "launch",
                threadID: "thr_coord",
                environmentID: "env-hub",
                via: "thread_launch"
            ),
            childCounts: ThreadChildCounts(running: 1, total: 1)
        )

        // Depth 2: launched subthread grandchild on macbookpro2 (`thread.launch`)
        let depth2Grandchild = ThreadSummary(
            id: "macbookpro2::thr_cgate_r1",
            title: "Independent Neon C-Gate R1",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            status: .working,
            updatedAt: base.addingTimeInterval(20),
            launchedBy: "launch",
            launchedByVia: "thread_launch",
            lineageParentThreadID: "thr_lane_sidechat",
            lineageRelationship: "launch",
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_lane_sidechat", via: "thread_launch"),
            childCounts: ThreadChildCounts(running: 1, total: 1)
        )

        // Depth 3: launched subthread great-grandchild under depth 2 (`thread.launch`)
        let depth3GreatGrandchild = ThreadSummary(
            id: "macbookpro2::thr_cgate_probe",
            title: "Diff Probe Subtask",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            status: .working,
            updatedAt: base.addingTimeInterval(30),
            launchedBy: "launch",
            launchedByVia: "thread_launch",
            lineageParentThreadID: "thr_cgate_r1",
            lineageRelationship: "launch",
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_cgate_r1", via: "thread_launch")
        )

        let all = [coordinator, depth1Lane, depth2Grandchild, depth3GreatGrandchild]
        let vm = ThreadListFixtures.viewModel()
        await vm.loadPage { _ in
            ThreadPageResult(items: [coordinator], nextCursor: nil, hasMore: false, totalCount: 1)
        }

        // Expand depth 0, depth 1, and depth 2
        vm.toggleLaunchGroup(parentID: coordinator.id, isExpanded: false, onRoute: false)
        vm.toggleLaunchGroup(parentID: depth1Lane.id, isExpanded: false, onRoute: false)
        vm.toggleLaunchGroup(parentID: depth2Grandchild.id, isExpanded: false, onRoute: false)

        let listed = vm.listedThreads(workspaceThreads: all, selectedThreadID: nil)
        let layout = vm.layout(threads: listed, selectedThreadID: nil)

        let rowsByID = Dictionary(uniqueKeysWithValues: layout.rows.map { ($0.id, $0) })
        XCTAssertEqual(rowsByID[coordinator.id]?.depth, 0)
        XCTAssertEqual(rowsByID[depth1Lane.id]?.depth, 1)
        XCTAssertEqual(
            rowsByID[depth2Grandchild.id]?.depth,
            2,
            "Expanding depth-1's `v 1 thread · 1 running` pill MUST render the running local task.create grandchild at depth 2"
        )
        XCTAssertEqual(
            rowsByID[depth3GreatGrandchild.id]?.depth,
            3,
            "Expanding depth-2's pill MUST render the depth-3 great-grandchild at depth 3"
        )

        // Verify depth-1's launch group reports loadedCount == 1 (not 0 empty void!)
        let d1Group = try XCTUnwrap(layout.items.compactMap { item -> ThreadListLaunchGroupModel? in
            if case .launchGroup(let g) = item, g.parentID == depth1Lane.id { return g }
            return nil
        }.first)
        XCTAssertEqual(d1Group.depth, 1)
        XCTAssertTrue(d1Group.expanded)
        XCTAssertEqual(d1Group.loadedCount, 1)
        XCTAssertEqual(d1Group.summary.count, 1)
        XCTAssertEqual(d1Group.summary.running, 1)
    }

    // MARK: - 2. Scoped Key Normalization (Cold-Start `lineageParentThreadID` & Scoped `launchOrigin`)

    func testColdStartScopedLineageParentIDAndOmittedEnvIDResolveDepth2AndDepth3() throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let root = ThreadSummary(
            id: "env-a::thr_r0",
            title: "Root 0",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base
        )
        // Cold-start SQLite card shape: `launchOrigin == nil`, scoped `lineageParentThreadID`
        let child1 = ThreadSummary(
            id: "macbookpro2::thr_r1",
            title: "Child 1",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            updatedAt: base.addingTimeInterval(5),
            launchedBy: "launch",
            launchedByVia: "thread_launch",
            launchedByEnvironmentID: nil,
            lineageParentThreadID: "env-a::thr_r0",
            lineageRelationship: "launch"
        )
        // Depth 2 on third peer with scoped `lineageParentThreadID` and omitted `launchedByEnvironmentID`
        let child2 = ThreadSummary(
            id: "cloud-cc::thr_r2",
            title: "Grandchild 2",
            projectName: "goat",
            machineName: "cloud-cc",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "cloud-cc",
            status: .working,
            updatedAt: base.addingTimeInterval(10),
            launchedBy: "launch",
            launchedByVia: "thread_launch",
            launchedByEnvironmentID: nil,
            lineageParentThreadID: "macbookpro2::thr_r1",
            lineageRelationship: "launch"
        )
        // Depth 3 via `launchOrigin` carrying scoped `threadID` and nil `environmentID`
        let child3 = ThreadSummary(
            id: "macmini::thr_r3",
            title: "Great-Grandchild 3",
            projectName: "goat",
            machineName: "macmini",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macmini",
            updatedAt: base.addingTimeInterval(15),
            launchOrigin: ThreadLaunchOrigin(
                kind: "launch",
                threadID: "cloud-cc::thr_r2",
                environmentID: nil,
                via: "thread_launch"
            )
        )

        var input = ThreadListPartitionInput(threads: [root, child1, child2, child3])
        input.expandedLaunchGroups = [
            root.id: true,
            child1.id: true,
            child2.id: true,
        ]
        let layout = ThreadListPartition.build(input)
        let rowsByID = Dictionary(uniqueKeysWithValues: layout.rows.map { ($0.id, $0) })

        XCTAssertEqual(rowsByID[root.id]?.depth, 0)
        XCTAssertEqual(rowsByID[child1.id]?.depth, 1)
        XCTAssertEqual(rowsByID[child2.id]?.depth, 2)
        XCTAssertEqual(rowsByID[child3.id]?.depth, 3)
    }

    // MARK: - 3. Deep Active Grandchild Under Idle Depth-1 Survives Collapsed 8-Cap & Lifts Depth-0

    func testDeepActiveGrandchildUnderOlderIdleDepth1SurvivesCollapsedCapAndLiftsDepth0() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let root = ThreadSummary(
            id: "env-a::thr_root_cap",
            title: "Coordinator With Many Children",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base
        )
        // 12 newer idle depth-1 siblings that would push `olderDepth1` past the 8-row collapsed cap
        let newerIdleChildren = (0..<12).map { idx in
            ThreadSummary(
                id: "env-a::thr_idle_\(idx)",
                title: "Idle Lane \(idx)",
                projectName: "goat",
                machineName: "Studio",
                previewText: "",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                machineID: "env-a",
                updatedAt: base.addingTimeInterval(Double(100 + idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_root_cap", via: "thread_launch")
            )
        }
        // Older idle depth-1 child that owns a RUNNING depth-2 grandchild
        let olderDepth1 = ThreadSummary(
            id: "macbookpro2::thr_older_d1",
            title: "Older Idle Lane",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            updatedAt: base.addingTimeInterval(1),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_root_cap", environmentID: "env-a", via: "thread_launch")
        )
        let runningDepth2 = ThreadSummary(
            id: "macbookpro2::thr_running_d2",
            title: "Running Grandchild",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            status: .working,
            updatedAt: base.addingTimeInterval(200),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_older_d1", via: "thread_launch")
        )

        let all = [root] + newerIdleChildren + [olderDepth1, runningDepth2]
        let vm = ThreadListFixtures.viewModel()
        await vm.loadPage { _ in
            ThreadPageResult(items: [root], nextCursor: nil, hasMore: false, totalCount: 1)
        }

        // Even while collapsed, `olderDepth1` + `runningDepth2` must be materialized so `root` lifts into Priority!
        let listedCollapsed = vm.listedThreads(workspaceThreads: all, selectedThreadID: nil)
        XCTAssertTrue(listedCollapsed.contains { $0.id == olderDepth1.id }, "Idle depth-1 ancestor of running depth-2 must survive collapsed 8-cap")
        XCTAssertTrue(listedCollapsed.contains { $0.id == runningDepth2.id }, "Running depth-2 grandchild must be materialized")
        let collapsedLayout = vm.layout(threads: listedCollapsed, selectedThreadID: nil)
        XCTAssertEqual(collapsedLayout.priorityThreadIDs, [root.id], "Running depth-2 grandchild must lift root into Priority")
    }

    // MARK: - 4. Hidden Idle Subagent Launching a Grandchild Folds Under Visible Owner (RN `resolveRow`)

    func testHiddenIdleSubagentLaunchingThreadFoldsGrandchildUnderVisibleOwner() {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let root = ThreadSummary(
            id: "env-a::thr_owner",
            title: "Owner Thread",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base
        )
        let hiddenIdleSub = ThreadSummary(
            id: "env-a::thr_hidden_sub",
            title: "Hidden Idle Subagent",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base.addingTimeInterval(5),
            lineageParentThreadID: "thr_owner",
            lineageRelationship: "subagent",
            parentThreadID: "thr_owner"
        )
        let launchedBySub = ThreadSummary(
            id: "env-b::thr_launched_by_sub",
            title: "Launched By Subagent",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-b",
            status: .working,
            updatedAt: base.addingTimeInterval(10),
            launchOrigin: ThreadLaunchOrigin(
                kind: "launch",
                threadID: "thr_hidden_sub",
                environmentID: "env-a",
                via: "thread_launch"
            )
        )

        var input = ThreadListPartitionInput(threads: [root, hiddenIdleSub, launchedBySub])
        input.expandedLaunchGroups = [root.id: true]
        let layout = ThreadListPartition.build(input)
        let rowsByID = Dictionary(uniqueKeysWithValues: layout.rows.map { ($0.id, $0) })

        XCTAssertEqual(rowsByID[root.id]?.depth, 0)
        XCTAssertNil(rowsByID[hiddenIdleSub.id], "Idle local subagent stays hidden")
        XCTAssertEqual(
            rowsByID[launchedBySub.id]?.depth,
            1,
            "Thread launched by a hidden idle subagent must fold under that subagent's visible owner row"
        )
    }

    // MARK: - 5. Safety Guard: Orphaned Active Local Subagent Never Leaks as Top-Level Root

    func testOrphanedActiveLocalSubagentNeverLeaksIntoTopLevelRoots() {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let unrelated = ThreadSummary(
            id: "env-a::thr_unrelated",
            title: "Unrelated Root",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base
        )
        let orphanedSub = ThreadSummary(
            id: "env-a::thr_orphan_sub",
            title: "Orphan Active Subagent",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            status: .working,
            updatedAt: base.addingTimeInterval(5),
            lineageParentThreadID: "thr_missing_parent",
            lineageRelationship: "subagent",
            parentThreadID: "thr_missing_parent"
        )

        let input = ThreadListPartitionInput(threads: [unrelated, orphanedSub])
        let layout = ThreadListPartition.build(input)
        XCTAssertEqual(layout.rows.map(\.id), [unrelated.id])
    }

    // MARK: - 6. Lazy Fetch on Expand (Depth 1 -> 2 -> 3, Loading State, Failure + Retry, Remote Peer)

    func testToggleLaunchGroupLazyFetchesUnloadedGrandchildrenWithLoadingAndRetryStates() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let coord = ThreadSummary(
            id: "env-hub::thr_coord_lazy",
            title: "Coordinator",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-hub",
            updatedAt: base
        )
        let depth1 = ThreadSummary(
            id: "macbookpro2::thr_d1_lazy",
            title: "[iOS-Build18-ThreadActions-SideChat]",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            updatedAt: base.addingTimeInterval(5),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_coord_lazy", environmentID: "env-hub", via: "thread_launch"),
            childCounts: ThreadChildCounts(running: 1, total: 1)
        )
        let depth2Fetched = ThreadSummary(
            id: "macbookpro2::thr_d2_lazy",
            title: "Fetched Grandchild",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            status: .working,
            updatedAt: base.addingTimeInterval(10),
            launchedBy: "launch",
            launchedByVia: "thread_launch",
            lineageParentThreadID: "thr_d1_lazy",
            lineageRelationship: "launch",
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_d1_lazy", via: "thread_launch"),
            childCounts: ThreadChildCounts(running: 1, total: 1)
        )
        let depth3Fetched = ThreadSummary(
            id: "macbookpro2::thr_d3_lazy",
            title: "Fetched Great-Grandchild",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            status: .working,
            updatedAt: base.addingTimeInterval(15),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_d2_lazy", via: "thread_launch")
        )

        let stub = StubLaunchPageClient()
        let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedData
        )
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData))
        let gated = CutoverGatedGoatCoreClient(underlying: stub, cutoverGate: gate)
        let vm = ThreadListFixtures.viewModel()
        await vm.loadPage { _ in
            ThreadPageResult(items: [coord], nextCursor: nil, hasMore: false, totalCount: 1)
        }
        vm.toggleLaunchGroup(parentID: coord.id, isExpanded: false, onRoute: false)

        // Attempt 1: fail first to prove `.failed` status row is emitted (never an empty void)
        await stub.setHandler { _, _, _ in
            throw GoatCoreError.rpcFailure(message: "peer offline")
        }
        vm.toggleLaunchGroup(
            parentID: depth1.id,
            machineID: depth1.machineID,
            isExpanded: false,
            onRoute: false,
            loadedCount: 0,
            summaryCount: 1,
            client: gated
        )
        // Immediately while task is scheduled, loading status must be shown
        let listedWhileLoading = vm.listedThreads(workspaceThreads: [coord, depth1], selectedThreadID: nil)
        let layoutWhileLoading = vm.layout(threads: listedWhileLoading, selectedThreadID: nil)
        XCTAssertTrue(layoutWhileLoading.items.contains {
            if case .launchStatus(let pid, _, let depth, let state) = $0 {
                return pid == depth1.id && depth == 1 && state == .loading
            }
            return false
        }, "Expanded zero-loaded depth-1 group must show loading status row while fetching")

        await vm.waitForLaunchPageFetch(parentID: depth1.id)
        let layoutAfterFail = vm.layout(threads: listedWhileLoading, selectedThreadID: nil)
        XCTAssertTrue(layoutAfterFail.items.contains {
            if case .launchStatus(let pid, _, let depth, let state) = $0 {
                return pid == depth1.id && depth == 1 && state == .failed
            }
            return false
        }, "Failed launch page fetch must emit `.failed` retry status row")

        // Attempt 2: retry succeeds and returns depth2Fetched -> depth-2 row renders immediately!
        await stub.setHandler { parentID, machineID, _ in
            if parentID == depth1.id {
                XCTAssertEqual(machineID, "macbookpro2")
                return ThreadLaunchPageFetchResult(
                    children: [depth2Fetched],
                    nextTarget: ThreadLaunchPageTarget(parentID: parentID, machineID: machineID, unsent: 0)
                )
            }
            if parentID == depth2Fetched.id {
                return ThreadLaunchPageFetchResult(
                    children: [depth3Fetched],
                    nextTarget: ThreadLaunchPageTarget(parentID: parentID, machineID: machineID, unsent: 0)
                )
            }
            return ThreadLaunchPageFetchResult(children: [])
        }
        vm.loadLaunchPage(parentID: depth1.id, machineID: depth1.machineID, client: gated)
        await vm.waitForLaunchPageFetch(parentID: depth1.id)

        let listedAfterD2 = vm.listedThreads(workspaceThreads: [coord, depth1], selectedThreadID: nil)
        let layoutAfterD2 = vm.layout(threads: listedAfterD2, selectedThreadID: nil)
        let d2Rows = Dictionary(uniqueKeysWithValues: layoutAfterD2.rows.map { ($0.id, $0) })
        XCTAssertEqual(d2Rows[coord.id]?.depth, 0)
        XCTAssertEqual(d2Rows[depth1.id]?.depth, 1)
        XCTAssertEqual(d2Rows[depth2Fetched.id]?.depth, 2, "Fetched grandchild must populate depth-2 row immediately")
        XCTAssertFalse(layoutAfterD2.items.contains {
            if case .launchStatus(let pid, _, _, _) = $0 { return pid == depth1.id }
            return false
        })

        // Expand depth-2 -> triggers lazy fetch for depth-3!
        vm.toggleLaunchGroup(
            parentID: depth2Fetched.id,
            machineID: depth2Fetched.machineID,
            isExpanded: false,
            onRoute: false,
            loadedCount: 0,
            summaryCount: 1,
            client: gated
        )
        await vm.waitForLaunchPageFetch(parentID: depth2Fetched.id)
        let listedAfterD3 = vm.listedThreads(workspaceThreads: [coord, depth1], selectedThreadID: nil)
        let layoutAfterD3 = vm.layout(threads: listedAfterD3, selectedThreadID: nil)
        let d3Rows = Dictionary(uniqueKeysWithValues: layoutAfterD3.rows.map { ($0.id, $0) })
        XCTAssertEqual(d3Rows[depth3Fetched.id]?.depth, 3, "Fetched great-grandchild must populate depth-3 row immediately")

        // Verify `ThreadsListDisplayItems` preserves `.launchStatus` without dropping it
        let displayWithStatus = ThreadsListDisplayItems.build(
            items: layoutWhileLoading.items,
            pending: []
        )
        XCTAssertTrue(displayWithStatus.contains {
            if case .launchStatus(let pid, _, _, .loading) = $0 { return pid == depth1.id }
            return false
        })
    }

    // MARK: - 7. LiveGoatCoreClient Remote Peer `subscribe_cards` `projectPage: { kind: "children" }` Wire Check

    func testLiveClientFetchLaunchChildrenDispatchesRemotePeerChildrenSubscriptionAndUnsubscribes() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock {
            client.activeMachineID = "env-hub"
            client.socketIDByEnv["env-hub"] = "sock-hub"
        }
        // Record distinct transport env ID -> peer nodeId mapping (C-Gate R1 P1-3).
        client.frames.catalog.recordLocalNodeID("node-mbp2-real", forTransport: "env-mbp2")

        // Pre-populate one relayed remote child on `env-mbp2` (`thread.launch`; local subagents stay hidden in Threads List per RN)
        client.frames.handleInboundFrame(
            environmentID: "env-hub",
            rawJSON: """
            {"type":"card_changed","card":{"id":"thr_grand_1","title":"Remote Grandchild","status":"running",
             "machine":{"nodeId":"node-mbp2-real","name":"macbookpro2"},
             "launchedBy":{"kind":"launch","threadId":"thr_d1_remote","via":"thread_launch"}}}
            """,
            machineNameLookup: { $0 }
        )

        let fetchTask = Task {
            try await client.fetchLaunchChildren(
                parentThreadID: "env-mbp2::thr_d1_remote",
                machineID: "env-mbp2",
                cursor: "cur-abc"
            )
        }
        // Wait deterministically until the one-shot `subscribe_cards` frame is sent, then inject
        // multiple streamed remote child cards arriving asynchronously before settle (P1-1).
        let deadline = Date().addingTimeInterval(2.0)
        while Date() < deadline {
            let sentSub = bridge.rawFramesSent.contains {
                $0.socketID == "sock-hub" && $0.text.contains("\"subscribe_cards\"") && $0.text.contains("\"children\"")
            }
            if sentSub { break }
            await Task.yield()
        }
        for idx in 2...4 {
            client.frames.handleInboundFrame(
                environmentID: "env-hub",
                rawJSON: """
                {"type":"card_changed","card":{"id":"thr_grand_\(idx)","title":"Remote Grandchild \(idx)","status":"idle",
                 "machine":{"nodeId":"node-mbp2-real","name":"macbookpro2"},
                 "launchedBy":{"kind":"launch","threadId":"thr_d1_remote","via":"thread_launch"}}}
                """,
                machineNameLookup: { $0 }
            )
            NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        }

        let result = try await fetchTask.value
        XCTAssertEqual(
            Set(result.children.map(\.id)),
            ["env-mbp2::thr_grand_1", "env-mbp2::thr_grand_2", "env-mbp2::thr_grand_3", "env-mbp2::thr_grand_4"],
            "Event-driven settle must capture all streamed cards in the batch instead of truncating after card #1"
        )
        XCTAssertNil(result.nextTarget, "Live fetch without card_page metadata must return nil nextTarget so callers preserve cursors/hostCounts")

        let sent = bridge.rawFramesSent.filter { $0.socketID == "sock-hub" }.map(\.text)
        let subFrame = try XCTUnwrap(sent.first { $0.contains("\"subscribe_cards\"") && $0.contains("\"children\"") })
        XCTAssertTrue(subFrame.contains("\"subId\":\"fleet-list-launch-children-"), "subId must use fleet-list- prefix for ccbbe39edc compatibility")
        XCTAssertTrue(subFrame.contains("\"parentThreadId\":\"thr_d1_remote\""))
        XCTAssertTrue(subFrame.contains("\"nodeId\":\"node-mbp2-real\""), "Relayed peer nodeId must use catalog localNodeID, not raw transport env ID")
        XCTAssertTrue(subFrame.contains("\"includeRemote\":true"))
        XCTAssertTrue(subFrame.contains("\"before\":\"cur-abc\""))
        XCTAssertTrue(sent.contains { $0.contains("\"unsubscribe\"") && $0.contains("fleet-list-launch-children-") })
    }

    // MARK: - 8. Zero-Loaded Expanded Group with `hostCounts.running > 0` Emits Syncing Status (No Void)

    func testExpandedGroupWithZeroLoadedAndActiveHostCountsEmitsSyncingStatusInsteadOfEmptyVoid() {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "macbookpro2::thr_sync_only",
            title: "Syncing Parent",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            updatedAt: base,
            childCounts: ThreadChildCounts(running: 1, total: 1)
        )
        var input = ThreadListPartitionInput(threads: [parent])
        input.expandedLaunchGroups = [parent.id: true]
        let layout = ThreadListPartition.build(input)
        XCTAssertTrue(layout.items.contains {
            if case .launchStatus(let pid, let machineID, let depth, let state) = $0 {
                return pid == parent.id && machineID == "macbookpro2" && depth == 0 && state == .syncing
            }
            return false
        })
    }

    // MARK: - 9. C-Gate R1 Regressions (P0-2, P1-2, P1-4, P2-1, P2-2)

    func testCGateR1_P0_2_EmptyFetchPreservesActiveHostCountsGroupAndMultiPageCursor() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let activeHostParent = ThreadSummary(
            id: "macbookpro2::thr_active_host",
            title: "Active Host Counts Parent",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            updatedAt: base,
            childCounts: ThreadChildCounts(running: 1, total: 1)
        )
        let pagedParent = ThreadSummary(
            id: "env-hub::thr_paged_parent",
            title: "Multi-Page Parent",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-hub",
            updatedAt: base
        )
        let page1Children = (0..<25).map { idx in
            ThreadSummary(
                id: "env-hub::thr_p1_c\(idx)",
                title: "Child \(idx)",
                projectName: "goat",
                machineName: "Studio",
                previewText: "",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                machineID: "env-hub",
                updatedAt: base.addingTimeInterval(Double(-idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_paged_parent", via: "thread_launch")
            )
        }

        let stub = StubLaunchPageClient()
        await stub.setHandler { parentID, _, _ in
            if parentID == activeHostParent.id {
                return ThreadLaunchPageFetchResult(children: [], nextTarget: nil)
            }
            return ThreadLaunchPageFetchResult(children: page1Children, nextTarget: nil)
        }
        let vm = ThreadListFixtures.viewModel()
        vm.setLaunchPages([
            pagedParent.id: ThreadLaunchPageTarget(
                pagerGeneration: 1,
                parentID: pagedParent.id,
                machineID: "env-hub",
                beforeCursor: "cur-page-2",
                unsent: 50,
                hostTotal: 60,
                crossMachineLaunchChildren: true
            ),
        ])
        await vm.loadPage { _ in
            ThreadPageResult(items: [activeHostParent, pagedParent], nextCursor: nil, hasMore: false, totalCount: 2)
        }

        // 1. Expanding `activeHostParent` when fetch returns 0 cards + nil nextTarget MUST NOT erase the pill!
        vm.toggleLaunchGroup(
            parentID: activeHostParent.id,
            machineID: activeHostParent.machineID,
            isExpanded: false,
            onRoute: false,
            loadedCount: 0,
            summaryCount: 1,
            client: stub
        )
        await vm.waitForLaunchPageFetch(parentID: activeHostParent.id)
        XCTAssertNil(vm.launchPages[activeHostParent.id], "Must not fabricate a fake launchPage(unsent:0) entry")
        let layout1 = vm.layout(threads: [activeHostParent, pagedParent], selectedThreadID: nil)
        XCTAssertTrue(layout1.items.contains {
            if case .launchGroup(let g) = $0 { return g.parentID == activeHostParent.id && g.summary.running == 1 }
            return false
        }, "Active hostCounts launch group must remain visible after empty hydration")

        // 2. Fetching 25 children for `pagedParent` preserves hostTotal (60), cursor ("cur-page-2"), and decrements unsent to 25!
        vm.toggleLaunchGroup(
            parentID: pagedParent.id,
            machineID: pagedParent.machineID,
            isExpanded: false,
            onRoute: false,
            loadedCount: 0,
            summaryCount: 60,
            client: stub
        )
        await vm.waitForLaunchPageFetch(parentID: pagedParent.id)
        let updatedTarget = try XCTUnwrap(vm.launchPages[pagedParent.id])
        XCTAssertEqual(updatedTarget.unsent, 25)
        XCTAssertEqual(updatedTarget.hostTotal, 60)
        XCTAssertEqual(updatedTarget.beforeCursor, "cur-page-2")

        // 3. Offline LiveGoatCoreClient with 0 cached children throws (making `.failed` retry reachable).
        let offlineClient = LiveGoatCoreClient(
            bridge: FakeNativeClientBridge(),
            identity: .dev,
            machineStore: NativePairedMachineStore(backend: InMemoryKeychainForRealHub()),
            enableNetworkMonitor: false
        )
        do {
            _ = try await offlineClient.fetchLaunchChildren(parentThreadID: "env-off::thr_1", machineID: "env-off", cursor: nil)
            XCTFail("Offline client with zero cached children must throw")
        } catch {
            // Expected
        }
    }

    func testCGateR1_P1_2_FetchedChildrenReconcileAgainstFresherLiveStateAndNeverLeakOrphans() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "macbookpro2::thr_p12",
            title: "Parent",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            updatedAt: base
        )
        let runningSub = ThreadSummary(
            id: "macbookpro2::thr_sub_live",
            title: "Running Subagent",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            status: .working,
            updatedAt: base.addingTimeInterval(5),
            lineageParentThreadID: "thr_p12",
            lineageRelationship: "subagent",
            parentThreadID: "thr_p12"
        )
        let finishedSub = ThreadSummary(
            id: "macbookpro2::thr_sub_live",
            title: "Running Subagent",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            status: .ready,
            updatedAt: base.addingTimeInterval(20),
            lineageParentThreadID: "thr_p12",
            lineageRelationship: "subagent",
            parentThreadID: "thr_p12"
        )
        let launchedChild = ThreadSummary(
            id: "macbookpro2::thr_launched_c",
            title: "Launched Child",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            updatedAt: base.addingTimeInterval(10),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p12", via: "thread_launch")
        )

        let vm = ThreadListFixtures.viewModel()
        vm.mergeFetchedLaunchChildren([runningSub, launchedChild], forParentID: parent.id)
        await vm.loadPage { _ in
            ThreadPageResult(items: [parent], nextCursor: nil, hasMore: false, totalCount: 1)
        }

        // 1. When `runningSub` finishes in `workspaceThreads`, cached `.working` copy MUST NOT resurrect!
        let listedAfterFinish = vm.listedThreads(workspaceThreads: [parent, finishedSub], selectedThreadID: nil)
        XCTAssertFalse(listedAfterFinish.contains { $0.id == runningSub.id }, "Finished subagent must not resurrect from fetched cache")
        XCTAssertTrue(listedAfterFinish.contains { $0.id == launchedChild.id })

        // 2. When `parent` is archived/absent from pager, cached `launchedChild` MUST NOT leak as an orphan root!
        let unrelated = ThreadSummary(
            id: "env-other::thr_other",
            title: "Other Root",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-other",
            updatedAt: base
        )
        await vm.loadPage { _ in
            ThreadPageResult(items: [unrelated], nextCursor: nil, hasMore: false, totalCount: 1)
        }
        let listedAfterParentGone = vm.listedThreads(workspaceThreads: [unrelated, parent.archived(true)], selectedThreadID: nil)
        XCTAssertEqual(listedAfterParentGone.map(\.id), [unrelated.id], "Cached children of archived/absent parent must not leak as orphans")

        // 3. Machine removal prunes `fetchedLaunchChildrenByParentID`.
        vm.invalidateForMachineChange(validMachineIDs: ["env-other"])
        XCTAssertNil(vm.fetchedLaunchChildrenByParentID[parent.id])
    }

    func testCGateR1_P1_4_And_P2_1_LifecycleActiveSubagentAndRemoteDelegateTaskAttentionOnlyAndUnreadDepth2() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        // P1-4: Local subagent whose summary status is `.ready` but `lifecycle.isWorking == true`
        let parent = ThreadSummary(
            id: "env-a::thr_life_p",
            title: "Lifecycle Parent",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base
        )
        let lifeSub = ThreadSummary(
            id: "env-a::thr_life_sub",
            title: "Lifecycle-Only Working Sub",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            status: .ready,
            updatedAt: base.addingTimeInterval(5),
            lineageParentThreadID: "thr_life_p",
            lineageRelationship: "subagent",
            parentThreadID: "thr_life_p"
        )
        let lifeClient = StubLifecycleClient(snapshot: ThreadListLifecycleSnapshot(
            lifecycles: [lifeSub.id: ThreadListLifecycle(isWorking: true)],
            capabilities: [:],
            snoozePresets: [:],
            calls: []
        ))
        let vm = ThreadListFixtures.viewModel()
        await vm.loadPage { _ in
            ThreadPageResult(items: [parent], nextCursor: nil, hasMore: false, totalCount: 1)
        }
        await vm.loadLifecycle(threads: [parent, lifeSub], client: lifeClient)
        vm.toggleLaunchGroup(parentID: parent.id, isExpanded: false, onRoute: false)
        let listedLife = vm.listedThreads(workspaceThreads: [parent, lifeSub], selectedThreadID: nil)
        // Strict RN `threadListV2.ts:390` parity: local subagents stay excluded from Threads List even when active via lifecycle.
        XCTAssertFalse(listedLife.contains { $0.id == lifeSub.id }, "Local subagent must remain excluded from Threads List even when lifecycle is active")

        // P2-1a: Working remote `delegate_task` grandchild under idle depth-1 must survive cap WITHOUT lifting depth-0 into Priority!
        let d0 = ThreadSummary(
            id: "env-a::thr_p21_d0", title: "D0", projectName: "goat", machineName: "Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-a", updatedAt: base
        )
        let d1 = ThreadSummary(
            id: "env-b::thr_p21_d1", title: "D1", projectName: "goat", machineName: "Peer B",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-b",
            updatedAt: base.addingTimeInterval(1),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p21_d0", environmentID: "env-a", via: "thread_launch")
        )
        let remoteWorkingD2 = ThreadSummary(
            id: "env-c::thr_p21_d2", title: "Remote Delegate D2", projectName: "goat", machineName: "Peer C",
            previewText: "", runState: .running, unreadCount: 0, isPinned: false, machineID: "env-c", status: .working,
            updatedAt: base.addingTimeInterval(2),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p21_d1", environmentID: "env-b", via: "delegate_task")
        )
        let vm2 = ThreadListFixtures.viewModel()
        await vm2.loadPage { _ in
            ThreadPageResult(items: [d0], nextCursor: nil, hasMore: false, totalCount: 1)
        }
        let listed2 = vm2.listedThreads(workspaceThreads: [d0, d1, remoteWorkingD2], selectedThreadID: nil)
        let layout2 = vm2.layout(threads: listed2, selectedThreadID: nil)
        XCTAssertTrue(layout2.priorityThreadIDs.isEmpty, "Working remote delegate_task grandchild must NOT lift D0 into Priority")

        // P2-1b: Unread finished depth-2 grandchild under older idle depth-1 survives collapsed 8-cap and lifts D0!
        let u0 = ThreadSummary(
            id: "env-a::thr_u0", title: "U0", projectName: "goat", machineName: "Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-a", updatedAt: base
        )
        let idleSibs = (0..<10).map { idx in
            ThreadSummary(
                id: "env-a::thr_usib_\(idx)", title: "Sib \(idx)", projectName: "goat", machineName: "Studio",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-a",
                updatedAt: base.addingTimeInterval(Double(100 + idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_u0", via: "thread_launch")
            )
        }
        let u1 = ThreadSummary(
            id: "env-b::thr_u1", title: "Older U1", projectName: "goat", machineName: "Peer B",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-b",
            updatedAt: base.addingTimeInterval(1),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_u0", environmentID: "env-a", via: "thread_launch")
        )
        let unreadD2 = ThreadSummary(
            id: "env-b::thr_u2", title: "Unread D2", projectName: "goat", machineName: "Peer B",
            previewText: "", runState: .idle, unreadCount: 1, isPinned: false, machineID: "env-b",
            updatedAt: base.addingTimeInterval(2),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_u1", via: "thread_launch")
        )
        let vm3 = ThreadListFixtures.viewModel()
        await vm3.loadPage { _ in
            ThreadPageResult(items: [u0], nextCursor: nil, hasMore: false, totalCount: 1)
        }
        let listed3 = vm3.listedThreads(workspaceThreads: [u0] + idleSibs + [u1, unreadD2], selectedThreadID: nil)
        XCTAssertTrue(listed3.contains { $0.id == unreadD2.id }, "Unread depth-2 grandchild must survive collapsed 8-cap")
        let layout3 = vm3.layout(threads: listed3, selectedThreadID: nil)
        XCTAssertEqual(layout3.priorityThreadIDs, [u0.id], "Unread depth-2 grandchild must lift U0 into Priority")

        // P2-2: `matchesParent` must reject promoted threads and local delegate_task without parentThreadID.
        let promoted = ThreadSummary(
            id: "env-a::thr_promo", title: "Promoted", projectName: "goat", machineName: "Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-a",
            launchOrigin: ThreadLaunchOrigin(kind: "promotion", threadID: "thr_u0", via: "thread_launch")
        )
        let localDelegateNoParent = ThreadSummary(
            id: "env-a::thr_local_del", title: "Local Del", projectName: "goat", machineName: "Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-a",
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_u0", environmentID: nil, via: "delegate_task")
        )
        XCTAssertFalse(ThreadLaunchPageClientResolver.matchesParent(
            promoted, parentScopedID: u0.id, parentRawID: "thr_u0", parentMachineID: "env-a"
        ))
        XCTAssertFalse(ThreadLaunchPageClientResolver.matchesParent(
            localDelegateNoParent, parentScopedID: u0.id, parentRawID: "thr_u0", parentMachineID: "env-a"
        ))
    }

    // MARK: - 10. C-Gate R2 Regressions (P1-R2-1 Cancellation Wakeup & P1-R2-2 No Refetch Storm on hostRevision)

    func testCGateR2_CancellationWakesSettleImmediatelyAndHostRevisionDoesNotRefetchStorm() async throws {
        // P1-R2-1: Cancelling an in-flight `fetchLaunchChildren` must wake `waitForStreamedChildrenSettle`
        // promptly (far below the 1.2s hard timeout) and still send `unsubscribe`.
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock {
            client.activeMachineID = "env-hub"
            client.socketIDByEnv["env-hub"] = "sock-hub"
        }
        let start = Date()
        let task = Task {
            try await client.fetchLaunchChildren(
                parentThreadID: "env-hub::thr_cancel_test",
                machineID: "env-hub",
                cursor: nil
            )
        }
        let deadline = Date().addingTimeInterval(1.0)
        while Date() < deadline {
            if bridge.rawFramesSent.contains(where: { $0.text.contains("\"subscribe_cards\"") && $0.text.contains("thr_cancel_test") }) {
                break
            }
            await Task.yield()
        }
        task.cancel()
        _ = try? await task.value
        let elapsed = Date().timeIntervalSince(start)
        XCTAssertLessThan(elapsed, 0.5, "Cancelling fetchLaunchChildren must wake SettleSignal immediately instead of hanging 1.2s")
        XCTAssertTrue(
            bridge.rawFramesSent.contains { $0.text.contains("\"unsubscribe\"") && $0.text.contains("fleet-list-launch-children-") },
            "Cancelled fetchLaunchChildren must still clean up its one-shot subscription"
        )

        // P1-R2-2: Unrelated `hostRevision` bumps must NOT re-trigger `triggerPendingLaunchGroupInitialReads`
        // (only explicit `reloadToken` bumps or collapse/re-expand re-arm empty hydration).
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "macbookpro2::thr_no_storm",
            title: "No Storm Parent",
            projectName: "goat",
            machineName: "macbookpro2",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2",
            updatedAt: base,
            childCounts: ThreadChildCounts(running: 1, total: 1)
        )
        let counter = FetchCallCounter()
        let stub = StubLaunchPageClient()
        await stub.setHandler { _, _, _ in
            await counter.increment()
            return ThreadLaunchPageFetchResult(children: [], nextTarget: nil)
        }
        let vm = ThreadListFixtures.viewModel()
        vm.preferences.setLaunchGroupExpanded(parent.id, expanded: true)
        let layout = vm.layout(threads: [parent], selectedThreadID: nil)

        vm.triggerPendingLaunchGroupInitialReads(visible: true, layout: layout, client: stub)
        await vm.waitForLaunchPageFetch(parentID: parent.id)
        let countAfterInitial = await counter.value
        XCTAssertEqual(countAfterInitial, 1)

        // Bumping `hostRevision` (simulating unrelated fleet updates) must NOT change key or re-fetch!
        let keyBefore = vm.launchGroupInitialReadKey(active: true, layout: layout)
        vm.hostRevision &+= 1
        let keyAfterHostBump = vm.launchGroupInitialReadKey(active: true, layout: layout)
        XCTAssertEqual(keyBefore, keyAfterHostBump)
        vm.triggerPendingLaunchGroupInitialReads(visible: true, layout: layout, client: stub)
        await vm.waitForLaunchPageFetch(parentID: parent.id)
        let countAfterHostBump = await counter.value
        XCTAssertEqual(countAfterHostBump, 1, "Unrelated hostRevision bumps must never cause refetch storms")

        // Explicit `reloadToken` bump (pull-to-refresh / retry) DOES re-arm one fresh hydration!
        vm.reloadToken &+= 1
        let keyAfterReload = vm.launchGroupInitialReadKey(active: true, layout: layout)
        XCTAssertNotEqual(keyBefore, keyAfterReload)
        vm.triggerPendingLaunchGroupInitialReads(visible: true, layout: layout, client: stub)
        await vm.waitForLaunchPageFetch(parentID: parent.id)
        let countAfterReload = await counter.value
        XCTAssertEqual(countAfterReload, 2, "Explicit reloadToken bump must re-arm initial hydration")
    }
}

private actor FetchCallCounter {
    private(set) var value = 0
    func increment() { value += 1 }
}

private final class StubLifecycleClient: GoatCoreClientForwarding, ThreadListActionsClient, @unchecked Sendable {
    private let base = PreviewGoatCoreClient()
    let snapshot: ThreadListLifecycleSnapshot
    init(snapshot: ThreadListLifecycleSnapshot) { self.snapshot = snapshot }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot { snapshot }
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

private actor StubLaunchPageClientState {
    var handler: @Sendable (String, String, String?) async throws -> ThreadLaunchPageFetchResult = { _, _, _ in
        ThreadLaunchPageFetchResult(children: [])
    }

    func set(_ next: @escaping @Sendable (String, String, String?) async throws -> ThreadLaunchPageFetchResult) {
        handler = next
    }

    func run(parentID: String, machineID: String, cursor: String?) async throws -> ThreadLaunchPageFetchResult {
        try await handler(parentID, machineID, cursor)
    }
}

private final class StubLaunchPageClient: GoatCoreClientForwarding, ThreadLaunchPageClient, @unchecked Sendable {
    private let base = PreviewGoatCoreClient()
    private let state = StubLaunchPageClientState()

    func setHandler(_ handler: @escaping @Sendable (String, String, String?) async throws -> ThreadLaunchPageFetchResult) async {
        await state.set(handler)
    }

    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }

    func fetchLaunchChildren(
        parentThreadID: String,
        machineID: String,
        cursor: String?
    ) async throws -> ThreadLaunchPageFetchResult {
        try await state.run(parentID: parentThreadID, machineID: machineID, cursor: cursor)
    }
}
