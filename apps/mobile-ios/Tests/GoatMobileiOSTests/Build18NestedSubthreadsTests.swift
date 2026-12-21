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

        // Depth 2: local `task.create` grandchild on macbookpro2 (wire `parent: { threadId }` -> `lineageRelationship: "subagent"`)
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
            lineageParentThreadID: "thr_lane_sidechat",
            lineageRelationship: "subagent",
            parentThreadID: "thr_lane_sidechat",
            childCounts: ThreadChildCounts(running: 1, total: 1)
        )

        // Depth 3: local `task.create` great-grandchild under depth 2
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
            lineageParentThreadID: "thr_cgate_r1",
            lineageRelationship: "subagent",
            parentThreadID: "thr_cgate_r1"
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
            lineageParentThreadID: "thr_d1_lazy",
            lineageRelationship: "subagent",
            parentThreadID: "thr_d1_lazy",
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

        // Pre-populate one relayed remote child on `macbookpro2` so wait resolves promptly after wire dispatch.
        client.frames.handleInboundFrame(
            environmentID: "env-hub",
            rawJSON: """
            {"type":"card_changed","card":{"id":"thr_grand_1","title":"Remote Grandchild","status":"running",
             "machine":{"nodeId":"macbookpro2","name":"macbookpro2"},
             "parent":{"threadId":"thr_d1_remote","byItemId":"it-1"}}}
            """,
            machineNameLookup: { $0 }
        )

        let fetchTask = Task {
            try await client.fetchLaunchChildren(
                parentThreadID: "macbookpro2::thr_d1_remote",
                machineID: "macbookpro2",
                cursor: "cur-abc"
            )
        }
        // Wait deterministically until the one-shot `subscribe_cards` frame is sent, then inject
        // the second remote child card arriving asynchronously on the relayed peer.
        let deadline = Date().addingTimeInterval(2.0)
        while Date() < deadline {
            let sentSub = bridge.rawFramesSent.contains {
                $0.socketID == "sock-hub" && $0.text.contains("\"subscribe_cards\"") && $0.text.contains("\"children\"")
            }
            if sentSub { break }
            await Task.yield()
        }
        client.frames.handleInboundFrame(
            environmentID: "env-hub",
            rawJSON: """
            {"type":"card_changed","card":{"id":"thr_grand_2","title":"Remote Grandchild 2","status":"idle",
             "machine":{"nodeId":"macbookpro2","name":"macbookpro2"},
             "launchedBy":{"kind":"launch","threadId":"thr_d1_remote","via":"thread_launch"}}}
            """,
            machineNameLookup: { $0 }
        )

        let result = try await fetchTask.value
        XCTAssertEqual(Set(result.children.map(\.id)), ["macbookpro2::thr_grand_1", "macbookpro2::thr_grand_2"])

        let sent = bridge.rawFramesSent.filter { $0.socketID == "sock-hub" }.map(\.text)
        let subFrame = try XCTUnwrap(sent.first { $0.contains("\"subscribe_cards\"") && $0.contains("\"children\"") })
        XCTAssertTrue(subFrame.contains("\"parentThreadId\":\"thr_d1_remote\""))
        XCTAssertTrue(subFrame.contains("\"nodeId\":\"macbookpro2\""))
        XCTAssertTrue(subFrame.contains("\"includeRemote\":true"))
        XCTAssertTrue(subFrame.contains("\"before\":\"cur-abc\""))
        XCTAssertTrue(sent.contains { $0.contains("\"unsubscribe\"") && $0.contains("launch-children-") })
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

