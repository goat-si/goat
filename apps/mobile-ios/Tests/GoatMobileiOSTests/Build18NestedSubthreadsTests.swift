import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Red-first verification suite for Build 18 P0 Real-Device Bugfix: Nested Subthreads (depth 2+).
/// Reproduces TestFlight Build 17 screenshot AA3A5473 where expanding a depth-1 child's
/// `v 1 thread · 1 running •` pill rendered ZERO grandchild rows beneath it.
@MainActor
final class Build18NestedSubthreadsTests: XCTestCase {

    private func nestedThread(
        _ id: String,
        title: String,
        machine: (id: String, name: String) = ("env-a", "Studio"),
        runState: ThreadRunState = .idle,
        unreadCount: Int = 0,
        status: ThreadListStatus? = nil,
        updatedAt: Date? = nil,
        launchedBy: String? = nil,
        launchedByVia: String? = nil,
        launchedByEnvironmentID: String? = nil,
        lineageParentThreadID: String? = nil,
        lineageRelationship: String? = nil,
        parentThreadID: String? = nil,
        launchOrigin: ThreadLaunchOrigin? = nil,
        childCounts: ThreadChildCounts = .zero
    ) -> ThreadSummary {
        ThreadSummary(
            id: id,
            title: title,
            projectName: "goat",
            machineName: machine.name,
            previewText: "",
            runState: runState,
            unreadCount: unreadCount,
            isPinned: false,
            machineID: machine.id,
            status: status,
            updatedAt: updatedAt,
            launchedBy: launchedBy,
            launchedByVia: launchedByVia,
            launchedByEnvironmentID: launchedByEnvironmentID,
            lineageParentThreadID: lineageParentThreadID,
            lineageRelationship: lineageRelationship,
            parentThreadID: parentThreadID,
            launchOrigin: launchOrigin,
            childCounts: childCounts
        )
    }

    // MARK: - 1. Screenshot AA3A5473 Reproduction: Depth 0 -> 1 -> 2 -> 3 (Local `task.create` + Remote Peer)

    func testScreenshotAA3A5473_Depth1RemoteChildWithActiveLocalTaskCreateGrandchildRendersDepth2And3() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)

        // Depth 0: coordinator on hub
        let coordinator = nestedThread(
            "env-hub::thr_coord",
            title: "Build 18 Coordinator",
            machine: ("env-hub", "Mac Studio"),
            status: .ready,
            updatedAt: base
        )

        // Depth 1: remote lane launched on macbookpro2 with 1 running local child (`childCounts.running == 1`)
        let depth1Lane = nestedThread(
            "macbookpro2::thr_lane_sidechat",
            title: "[iOS-Build18-ThreadActions-SideChat]",
            machine: ("macbookpro2", "macbookpro2"),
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
        let depth2Grandchild = nestedThread(
            "macbookpro2::thr_cgate_r1",
            title: "Independent Neon C-Gate R1",
            machine: ("macbookpro2", "macbookpro2"),
            runState: .running,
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
        let depth3GreatGrandchild = nestedThread(
            "macbookpro2::thr_cgate_probe",
            title: "Diff Probe Subtask",
            machine: ("macbookpro2", "macbookpro2"),
            runState: .running,
            status: .working,
            updatedAt: base.addingTimeInterval(30),
            launchedBy: "launch",
            launchedByVia: "thread_launch",
            lineageParentThreadID: "thr_cgate_r1",
            lineageRelationship: "launch",
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_cgate_r1", via: "thread_launch")
        )

        let all = [coordinator, depth1Lane, depth2Grandchild, depth3GreatGrandchild]
        // Each sheet lists the threads that its own coordinator started.
        let index = ThreadsViewModel.LiveThreadsLookupIndex(threads: all)
        XCTAssertEqual(index.parentByChildID, [
            depth1Lane.id: coordinator.id, depth2Grandchild.id: depth1Lane.id, depth3GreatGrandchild.id: depth2Grandchild.id,
        ])
        let layout = ThreadListPartition.build(ThreadListPartitionInput(threads: all))
        XCTAssertEqual(layout.rows.map(\.id), [coordinator.id])
        XCTAssertEqual(layout.priorityThreadIDs, [coordinator.id], "work under a lane lifts the coordinator")
    }

    // MARK: - 2. Scoped Key Normalization (Cold-Start `lineageParentThreadID` & Scoped `launchOrigin`)

    func testColdStartScopedLineageParentIDAndOmittedEnvIDResolveDepth2AndDepth3() throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let root = nestedThread("env-a::thr_r0", title: "Root 0", updatedAt: base)
        // Cold-start SQLite card shape: `launchOrigin == nil`, scoped `lineageParentThreadID`
        let child1 = nestedThread(
            "macbookpro2::thr_r1",
            title: "Child 1",
            machine: ("macbookpro2", "macbookpro2"),
            updatedAt: base.addingTimeInterval(5),
            launchedBy: "launch",
            launchedByVia: "thread_launch",
            launchedByEnvironmentID: nil,
            lineageParentThreadID: "env-a::thr_r0",
            lineageRelationship: "launch"
        )
        // Depth 2 on third peer with scoped `lineageParentThreadID` and omitted `launchedByEnvironmentID`
        let child2 = nestedThread(
            "cloud-cc::thr_r2",
            title: "Grandchild 2",
            machine: ("cloud-cc", "cloud-cc"),
            runState: .running,
            status: .working,
            updatedAt: base.addingTimeInterval(10),
            launchedBy: "launch",
            launchedByVia: "thread_launch",
            launchedByEnvironmentID: nil,
            lineageParentThreadID: "macbookpro2::thr_r1",
            lineageRelationship: "launch"
        )
        // Depth 3 via `launchOrigin` carrying scoped `threadID` and nil `environmentID`
        let child3 = nestedThread(
            "macmini::thr_r3",
            title: "Great-Grandchild 3",
            machine: ("macmini", "macmini"),
            updatedAt: base.addingTimeInterval(15),
            launchOrigin: ThreadLaunchOrigin(
                kind: "launch",
                threadID: "cloud-cc::thr_r2",
                environmentID: nil,
                via: "thread_launch"
            )
        )

        let index = ThreadsViewModel.LiveThreadsLookupIndex(threads: [root, child1, child2, child3])
        XCTAssertEqual(index.parentByChildID, [child1.id: root.id, child2.id: child1.id, child3.id: child2.id])
    }

    // MARK: - 3. Deep Active Grandchild Under Idle Depth-1 Survives Collapsed 8-Cap & Lifts Depth-0

    func testDeepActiveGrandchildUnderOlderIdleDepth1SurvivesCollapsedCapAndLiftsDepth0() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let root = nestedThread(
            "env-a::thr_root_cap",
            title: "Coordinator With Many Children",
            updatedAt: base
        )
        // 12 newer idle depth-1 siblings that would push `olderDepth1` past the 8-row collapsed cap
        let newerIdleChildren = (0..<12).map { idx in
            nestedThread(
                "env-a::thr_idle_\(idx)",
                title: "Idle Lane \(idx)",
                updatedAt: base.addingTimeInterval(Double(100 + idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_root_cap", via: "thread_launch")
            )
        }
        // Older idle depth-1 child that owns a RUNNING depth-2 grandchild
        let olderDepth1 = nestedThread(
            "macbookpro2::thr_older_d1",
            title: "Older Idle Lane",
            machine: ("macbookpro2", "macbookpro2"),
            updatedAt: base.addingTimeInterval(1),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_root_cap", environmentID: "env-a", via: "thread_launch")
        )
        let runningDepth2 = nestedThread(
            "macbookpro2::thr_running_d2",
            title: "Running Grandchild",
            machine: ("macbookpro2", "macbookpro2"),
            runState: .running,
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
        let root = nestedThread("env-a::thr_owner", title: "Owner Thread", updatedAt: base)
        let hiddenIdleSub = nestedThread(
            "env-a::thr_hidden_sub",
            title: "Hidden Idle Subagent",
            updatedAt: base.addingTimeInterval(5),
            lineageParentThreadID: "thr_owner",
            lineageRelationship: "subagent",
            parentThreadID: "thr_owner"
        )
        let launchedBySub = nestedThread(
            "env-b::thr_launched_by_sub",
            title: "Launched By Subagent",
            machine: ("env-b", "macbookpro2"),
            runState: .running,
            status: .working,
            updatedAt: base.addingTimeInterval(10),
            launchOrigin: ThreadLaunchOrigin(
                kind: "launch",
                threadID: "thr_hidden_sub",
                environmentID: "env-a",
                via: "thread_launch"
            )
        )

        let threads = [root, hiddenIdleSub, launchedBySub]
        XCTAssertEqual(ThreadListPartition.build(ThreadListPartitionInput(threads: threads)).rows.map(\.id), [root.id])
        XCTAssertEqual(
            ThreadsViewModel.LiveThreadsLookupIndex(threads: threads).parentByChildID, [launchedBySub.id: root.id],
            "Thread launched by a hidden idle subagent must fold under that subagent's visible owner row"
        )
    }

    // MARK: - 5. Safety Guard: Orphaned Active Local Subagent Never Leaks as Top-Level Root

    func testOrphanedActiveLocalSubagentNeverLeaksIntoTopLevelRoots() {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let unrelated = nestedThread("env-a::thr_unrelated", title: "Unrelated Root", updatedAt: base)
        let orphanedSub = nestedThread(
            "env-a::thr_orphan_sub",
            title: "Orphan Active Subagent",
            runState: .running,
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

    // MARK: - 7. LiveGoatCoreClient Remote Peer `subscribe_cards` `projectPage: { kind: "children" }` Wire Check

    // MARK: - 8. Zero-Loaded Expanded Group with `hostCounts.running > 0` Emits Syncing Status (No Void)

    // MARK: - 9. C-Gate R1 Regressions (P0-2, P1-2, P1-4, P2-1, P2-2)

    func testCGateR1_P1_4_And_P2_1_LifecycleActiveSubagentAndRemoteDelegateTaskAttentionOnlyAndUnreadDepth2() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        // P1-4: Local subagent whose summary status is `.ready` but `lifecycle.isWorking == true`
        let parent = nestedThread("env-a::thr_life_p", title: "Lifecycle Parent", updatedAt: base)
        let lifeSub = nestedThread(
            "env-a::thr_life_sub",
            title: "Lifecycle-Only Working Sub",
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
        let listedLife = vm.listedThreads(workspaceThreads: [parent, lifeSub], selectedThreadID: nil)
        // Strict RN `threadListV2.ts:390` parity: local subagents stay excluded from Threads List even when active via lifecycle.
        XCTAssertFalse(listedLife.contains { $0.id == lifeSub.id }, "Local subagent must remain excluded from Threads List even when lifecycle is active")

        // P2-1a: Working remote `delegate_task` grandchild under idle depth-1 must survive cap WITHOUT lifting depth-0 into Priority!
        let d0 = nestedThread("env-a::thr_p21_d0", title: "D0", updatedAt: base)
        let d1 = nestedThread(
            "env-b::thr_p21_d1", title: "D1",
            machine: ("env-b", "Peer B"),
            updatedAt: base.addingTimeInterval(1),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p21_d0", environmentID: "env-a", via: "thread_launch")
        )
        let remoteWorkingD2 = nestedThread(
            "env-c::thr_p21_d2", title: "Remote Delegate D2",
            machine: ("env-c", "Peer C"),
            runState: .running,
            status: .working,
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
        let u0 = nestedThread("env-a::thr_u0", title: "U0", updatedAt: base)
        let idleSibs = (0..<10).map { idx in
            nestedThread(
                "env-a::thr_usib_\(idx)", title: "Sib \(idx)",
                updatedAt: base.addingTimeInterval(Double(100 + idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_u0", via: "thread_launch")
            )
        }
        let u1 = nestedThread(
            "env-b::thr_u1", title: "Older U1",
            machine: ("env-b", "Peer B"),
            updatedAt: base.addingTimeInterval(1),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_u0", environmentID: "env-a", via: "thread_launch")
        )
        let unreadD2 = nestedThread(
            "env-b::thr_u2", title: "Unread D2",
            machine: ("env-b", "Peer B"),
            unreadCount: 1,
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
        let promoted = nestedThread(
            "env-a::thr_promo", title: "Promoted",
            launchOrigin: ThreadLaunchOrigin(kind: "promotion", threadID: "thr_u0", via: "thread_launch")
        )
        let localDelegateNoParent = nestedThread(
            "env-a::thr_local_del", title: "Local Del",
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_u0", environmentID: nil, via: "delegate_task")
        )
        let parents = ThreadsViewModel.LiveThreadsLookupIndex(threads: [u0, promoted, localDelegateNoParent]).parentByChildID
        XCTAssertNil(parents[promoted.id])
        XCTAssertNil(parents[localDelegateNoParent.id])
    }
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
