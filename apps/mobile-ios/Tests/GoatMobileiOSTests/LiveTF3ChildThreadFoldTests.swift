import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Regression & parity suite for iOS TF3-D:
/// 1. Parent-child / launch-group folding (`하위스레드 접힘`) end-to-end from live `ThreadCard` JSON
///    to `ThreadListPartition` -> `ThreadsListDisplayItems` -> `ThreadsViewModel` persistence & UI.
/// 2. Live `card_changed` (`idle` -> `running` -> `idle`) propagation into `WorkspaceViewModel` and
///    `ThreadsViewModel` without re-entering `.onAppear`.
/// 3. Live terminal roster & `Terminals N` chip updates across `openTerminal`, `terminal_list`,
///    `terminal_status`, `terminal_exited`, and `closeTerminalSession`.
final class LiveTF3ChildThreadFoldTests: XCTestCase {

    // MARK: - 1. Live ThreadCard JSON Decoding (`parent`, `launchedBy`, `organizedParentThreadId`, `children`)

    func testLiveThreadCardDecodesParentLaunchedByCrossMachineOrganizedAndChildCounts() throws {
        let frames = LiveGoatCoreClientFrames()
        let lookup: (String) -> String = { env in
            env == "env-mbp" ? "MacBook Pro" : (env == "node-studio" ? "mac-studio" : env)
        }

        // Record local Pen nodeId for `env-mbp` via `phone_hello` so cross-machine `launchedBy.environmentId`
        // naming `"node-mbp"` resolves onto `env-mbp`.
        frames.handleInboundFrame(
            environmentID: "env-mbp",
            rawJSON: #"{"type":"phone_hello","environmentId":"env-mbp","nodeId":"node-mbp","label":"MacBook Pro"}"#,
            machineNameLookup: lookup
        )

        let parentCardJSON = """
        {
          "type": "card_changed",
          "card": {
            "id": "thr_parent",
            "kind": "thread",
            "title": "GOAT2GOAT Coordinator",
            "status": "idle",
            "updatedAt": "2026-12-20T08:00:00Z",
            "latestAnswerExcerpt": "Dispatched 12 lanes",
            "children": { "running": 3, "total": 12, "needsYou": 1, "failed": 1, "done": 7 },
            "engine": { "providerInstanceId": "codex", "cwd": "/repo" }
          }
        }
        """
        let localLaunchedChildJSON = """
        {
          "type": "card_changed",
          "card": {
            "id": "thr_child_launch",
            "kind": "thread",
            "title": "Lane A",
            "status": "running",
            "activeRunId": "run_1",
            "updatedAt": "2026-12-20T08:01:00Z",
            "launchedBy": {
              "kind": "launch",
              "threadId": "thr_parent",
              "environmentId": null,
              "environmentLabel": null,
              "threadTitle": "GOAT2GOAT Coordinator",
              "via": "thread_launch"
            },
            "children": { "running": 0, "total": 0 },
            "engine": { "providerInstanceId": "codex", "cwd": "/repo" }
          }
        }
        """
        let crossMachineChildJSON = """
        {
          "type": "card_changed",
          "card": {
            "id": "thr_remote_child",
            "kind": "thread",
            "title": "Studio Lane",
            "machine": { "nodeId": "node-studio", "name": "mac-studio" },
            "status": "needs_you",
            "needsYou": { "kind": "approval", "summary": "Approve command" },
            "updatedAt": "2026-12-20T08:02:00Z",
            "launchedBy": {
              "kind": "launch",
              "threadId": "thr_parent",
              "environmentId": "node-mbp",
              "environmentLabel": "MacBook Pro",
              "threadTitle": "GOAT2GOAT Coordinator",
              "via": "delegate_task"
            },
            "children": { "running": 0, "total": 0 },
            "engine": { "providerInstanceId": "codex", "cwd": "/repo" }
          }
        }
        """
        let directParentChildJSON = """
        {
          "type": "card_changed",
          "card": {
            "id": "thr_subagent_child",
            "kind": "worker",
            "title": "Worker 1",
            "status": "idle",
            "updatedAt": "2026-12-20T07:59:00Z",
            "parent": { "threadId": "thr_parent", "byItemId": "item_1" },
            "children": { "running": 0, "total": 0 },
            "engine": { "providerInstanceId": "codex", "cwd": "/repo" }
          }
        }
        """
        let detachedChildJSON = """
        {
          "type": "card_changed",
          "card": {
            "id": "thr_detached",
            "kind": "thread",
            "title": "Detached Lane",
            "status": "idle",
            "updatedAt": "2026-12-20T07:58:00Z",
            "launchedBy": {
              "kind": "launch",
              "threadId": "thr_parent",
              "environmentId": null,
              "environmentLabel": null,
              "threadTitle": null,
              "via": "thread_launch"
            },
            "organizedParentThreadId": null,
            "children": { "running": 0, "total": 0 },
            "engine": { "providerInstanceId": "codex", "cwd": "/repo" }
          }
        }
        """

        for raw in [parentCardJSON, localLaunchedChildJSON, crossMachineChildJSON, directParentChildJSON, detachedChildJSON] {
            frames.handleInboundFrame(environmentID: "env-mbp", rawJSON: raw, machineNameLookup: lookup)
        }

        let threads = frames.liveThreads()
        let byRaw = Dictionary(uniqueKeysWithValues: threads.map { (HostScopedThreadID.rawThreadID(from: $0.id), $0) })

        let parent = try XCTUnwrap(byRaw["thr_parent"])
        XCTAssertEqual(parent.childCounts, ThreadChildCounts(running: 3, total: 12, needsYou: 1, failed: 1, done: 7))
        XCTAssertEqual(parent.previewText, "Dispatched 12 lanes")

        let localChild = try XCTUnwrap(byRaw["thr_child_launch"])
        XCTAssertEqual(localChild.launchOrigin, ThreadLaunchOrigin(kind: "launch", threadID: "thr_parent", environmentID: nil, via: "thread_launch", workKind: nil))
        XCTAssertNil(localChild.parentThreadID)
        XCTAssertEqual(localChild.organizedParent, .unspecified)

        let remoteChild = try XCTUnwrap(byRaw["thr_remote_child"])
        XCTAssertEqual(remoteChild.machineID, "node-studio")
        XCTAssertEqual(remoteChild.launchOrigin?.threadID, "thr_parent")
        XCTAssertEqual(remoteChild.launchOrigin?.environmentID, "env-mbp", "Cross-machine Pen nodeId must resolve to the paired host environmentID")
        XCTAssertEqual(remoteChild.launchOrigin?.via, "delegate_task")

        let directChild = try XCTUnwrap(byRaw["thr_subagent_child"])
        XCTAssertEqual(directChild.parentThreadID, "thr_parent")
        XCTAssertNil(directChild.launchOrigin)

        let detached = try XCTUnwrap(byRaw["thr_detached"])
        XCTAssertEqual(detached.organizedParent, .detached)

        // Back-patching projects / markCardLocallyRead must preserve childCounts & launchOrigin.
        frames.markCardLocallyRead(scopedID: parent.id, visitedAtMs: 1_900_000_000_000)
        let afterRead = try XCTUnwrap(frames.liveThreads().first(where: { $0.id == parent.id }))
        XCTAssertEqual(afterRead.childCounts, parent.childCounts)
    }

    // MARK: - 2. Default Collapsed Grouping, Lift, Cross-Machine, & Host Count Rollup

    func testChildrenCollapseUnderParentByDefaultAndRollUpHostCountsAndUrgency() throws {
        let t0 = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-mbp::thr_parent",
            title: "GOAT2GOAT",
            projectName: "goat",
            machineName: "MacBook Pro",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-mbp",
            status: .ready,
            updatedAt: t0,
            childCounts: ThreadChildCounts(running: 2, total: 10, needsYou: 1)
        )
        let childDone = ThreadSummary(
            id: "env-mbp::thr_c_done",
            title: "Done lane",
            projectName: "goat",
            machineName: "MacBook Pro",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-mbp",
            status: .ready,
            updatedAt: t0.addingTimeInterval(30),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_parent", via: "thread_launch")
        )
        let childRunning = ThreadSummary(
            id: "env-mbp::thr_c_run",
            title: "Running lane",
            projectName: "goat",
            machineName: "MacBook Pro",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-mbp",
            status: .working,
            updatedAt: t0.addingTimeInterval(10),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_parent", via: "thread_launch")
        )
        let childNeedsYou = ThreadSummary(
            id: "node-studio::thr_c_ask",
            title: "Remote approval lane",
            projectName: "goat",
            machineName: "mac-studio",
            previewText: "",
            runState: .needsApproval,
            unreadCount: 1,
            isPinned: false,
            machineID: "node-studio",
            status: .approval,
            updatedAt: t0.addingTimeInterval(5),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_parent", environmentID: "env-mbp", via: "delegate_task")
        )
        let childDirect = ThreadSummary(
            id: "env-mbp::thr_c_direct",
            title: "Direct worker",
            projectName: "goat",
            machineName: "MacBook Pro",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-mbp",
            status: .ready,
            updatedAt: t0.addingTimeInterval(20),
            parentThreadID: "thr_parent"
        )
        let forkThread = ThreadSummary(
            id: "env-mbp::thr_fork",
            title: "Forked branch",
            projectName: "goat",
            machineName: "MacBook Pro",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-mbp",
            status: .ready,
            updatedAt: t0.addingTimeInterval(2),
            lineageParentThreadID: "thr_parent",
            lineageRelationship: "fork"
        )
        let pinnedChild = ThreadSummary(
            id: "env-mbp::thr_pinned_child",
            title: "Pinned child stays top level",
            projectName: "goat",
            machineName: "MacBook Pro",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: true,
            machineID: "env-mbp",
            status: .ready,
            updatedAt: t0.addingTimeInterval(1),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_parent", via: "thread_launch")
        )

        var collapsedInput = ThreadListPartitionInput(threads: [parent, childDone, childRunning, childNeedsYou, childDirect, forkThread, pinnedChild])
        collapsedInput.now = t0.addingTimeInterval(60)
        let collapsed = ThreadListPartition.build(collapsedInput)

        // Collapsed by default: none of the 4 folded children render as rows!
        XCTAssertEqual(collapsed.rows.map(\.id), [parent.id, pinnedChild.id, forkThread.id])
        // Parent is lifted into Priority rank 0 because its folded remote child needs approval!
        XCTAssertEqual(collapsed.priorityThreadIDs, [parent.id])

        // Launch group row sits right under parent and rolls up host `children.total` (10) & `children.running` (2)
        let group = collapsed.items.compactMap { item -> ThreadListLaunchGroupModel? in
            if case .launchGroup(let g) = item { return g }
            return nil
        }.first
        let unwrappedGroup = try XCTUnwrap(group)
        XCTAssertEqual(unwrappedGroup.parentID, parent.id)
        XCTAssertFalse(unwrappedGroup.expanded)
        XCTAssertEqual(unwrappedGroup.summary.count, 10, "Host children.total (10) > loaded children (4) must show 10 immediately")
        XCTAssertEqual(unwrappedGroup.summary.running, 2, "Host children.running (2) > loaded running (1) must show 2 immediately")
        XCTAssertEqual(unwrappedGroup.summary.attention, 1)
        XCTAssertEqual(unwrappedGroup.summary.text, "10 threads · 2 running · 1 needs you")

        // Expanded: children appear indented beneath parent, ordered attention -> working -> finished (newest first).
        var expandedInput = collapsedInput
        expandedInput.expandedLaunchGroups = [parent.id: true]
        let expanded = ThreadListPartition.build(expandedInput)
        let expandedIDs = expanded.rows.map(\.id)
        XCTAssertEqual(
            expandedIDs,
            [parent.id, childNeedsYou.id, childRunning.id, childDone.id, childDirect.id, pinnedChild.id, forkThread.id]
        )
        let childDepths = expanded.rows.filter { [childNeedsYou.id, childRunning.id, childDone.id, childDirect.id].contains($0.id) }.map(\.depth)
        XCTAssertEqual(childDepths, [1, 1, 1, 1])

        // Searching lists all matches flat (never hidden inside collapsed launch groups).
        var searchInput = collapsedInput
        searchInput.searchQuery = "lane"
        let search = ThreadListPartition.build(searchInput)
        XCTAssertTrue(search.rows.map(\.id).contains(childRunning.id))
        XCTAssertTrue(search.rows.map(\.id).contains(childNeedsYou.id))
    }

    // MARK: - 3. Toggle & Persistence Across Live Updates + Relaunch

    @MainActor
    func testLaunchGroupTogglePersistsAcrossLiveUpdatesAndStoreRelaunch() {
        let suiteName = "LiveTF3ChildThreadFoldTests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let parent = ThreadSummary(
            id: "env-1::thr_p", title: "Parent", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1"
        )
        let child = ThreadSummary(
            id: "env-1::thr_c", title: "Child", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .running, unreadCount: 0, isPinned: false, machineID: "env-1",
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p", via: "thread_launch")
        )

        let store1 = ThreadListPreferencesStore(defaults: defaults)
        let vm1 = ThreadsViewModel(preferences: store1)

        // Default collapsed
        let before = vm1.layout(threads: [parent, child], selectedThreadID: nil)
        XCTAssertEqual(before.rows.map(\.id), [parent.id])

        // Expand parent group
        vm1.toggleLaunchGroup(parentID: parent.id, isExpanded: false, onRoute: false)
        let afterExpand = vm1.layout(threads: [parent, child], selectedThreadID: nil)
        XCTAssertEqual(afterExpand.rows.map(\.id), [parent.id, child.id])

        // Live snapshot update arrives (child status changes running -> idle) — expansion MUST survive!
        let updatedChild = ThreadSummary(
            id: "env-1::thr_c", title: "Child", projectName: "goat", machineName: "Mac",
            previewText: "Finished", runState: .idle, unreadCount: 1, isPinned: false, machineID: "env-1",
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p", via: "thread_launch")
        )
        let mac = MachineSummary(id: "env-1", name: "Mac", transportLabel: "Pen", status: .online, activeThreadCount: 2)
        vm1.noteWorkspace(WorkspaceSnapshot(
            accountInitials: "G", activeMachine: mac, machines: [mac], bots: [],
            threads: [parent, updatedChild], inboxItems: [], librarySections: []
        ))
        let afterLiveUpdate = vm1.layout(threads: [parent, updatedChild], selectedThreadID: nil)
        XCTAssertEqual(afterLiveUpdate.rows.map(\.id), [parent.id, updatedChild.id])

        // Fresh store/VM reading same UserDefaults (simulated app relaunch) MUST keep expansion!
        let store2 = ThreadListPreferencesStore(defaults: defaults)
        XCTAssertEqual(store2.preferences.threadListLaunchGroupsExpanded?[parent.id], true)
        let vm2 = ThreadsViewModel(preferences: store2)
        let afterRelaunch = vm2.layout(threads: [parent, updatedChild], selectedThreadID: nil)
        XCTAssertEqual(afterRelaunch.rows.map(\.id), [parent.id, updatedChild.id])

        // Collapse again
        vm2.toggleLaunchGroup(parentID: parent.id, isExpanded: true, onRoute: false)
        let afterCollapse = vm2.layout(threads: [parent, updatedChild], selectedThreadID: nil)
        XCTAssertEqual(afterCollapse.rows.map(\.id), [parent.id])
    }

    // MARK: - 4. 1,000-Child O(N) Grouping & Smooth Pagination (`+25 more`)

    @MainActor
    func testThousandChildrenGroupInLinearTimeAndPaginateSmoothly() throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-1::thr_mega",
            title: "Mega Coordinator",
            projectName: "goat",
            machineName: "Mac",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-1",
            updatedAt: base,
            childCounts: ThreadChildCounts(running: 2, total: 1_000, needsYou: 1)
        )
        var all: [ThreadSummary] = [parent]
        all.reserveCapacity(1_001)
        for i in 0..<1_000 {
            let status: ThreadListStatus = (i == 777) ? .approval : ((i == 500 || i == 900) ? .working : .ready)
            all.append(ThreadSummary(
                id: "env-1::thr_child_\(i)",
                title: "Child \(i)",
                projectName: "goat",
                machineName: "Mac",
                previewText: "",
                runState: status.runState,
                unreadCount: status == .approval ? 1 : 0,
                isPinned: false,
                machineID: "env-1",
                status: status,
                updatedAt: base.addingTimeInterval(Double(i)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_mega", via: "thread_launch")
            ))
        }

        let suiteName = "LiveTF3Mega.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let vm = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults))

        let start = Date()
        let collapsed = vm.layout(threads: all, selectedThreadID: nil)
        vm.toggleLaunchGroup(parentID: parent.id, isExpanded: false, onRoute: false)
        let expandedPage1 = vm.layout(threads: all, selectedThreadID: nil)
        vm.showMoreLaunchChildren(parentID: parent.id)
        let expandedPage2 = vm.layout(threads: all, selectedThreadID: nil)
        let elapsed = Date().timeIntervalSince(start)

        XCTAssertLessThan(elapsed, 0.5, "1,000-child O(N) grouping + two layout passes must stay fast without stalling 120Hz scrolling (took \(elapsed)s)")
        XCTAssertEqual(collapsed.rows.count, 1)

        // Page 1: parent + 25 children (first 3 MUST be attention #777, then working #900, #500!)
        XCTAssertEqual(expandedPage1.rows.count, 26)
        XCTAssertEqual(expandedPage1.rows[1].id, "env-1::thr_child_777")
        XCTAssertEqual(expandedPage1.rows[2].id, "env-1::thr_child_900")
        XCTAssertEqual(expandedPage1.rows[3].id, "env-1::thr_child_500")
        let more1 = expandedPage1.items.compactMap { item -> (String, Int)? in
            if case .launchMore(let pid, _, let hidden) = item { return (pid, hidden) }
            return nil
        }.first
        XCTAssertEqual(more1?.0, parent.id)
        XCTAssertEqual(more1?.1, 975)

        // Page 2: parent + 50 children, 950 hidden
        XCTAssertEqual(expandedPage2.rows.count, 51)
        let more2 = expandedPage2.items.compactMap { item -> (String, Int)? in
            if case .launchMore(let pid, _, let hidden) = item { return (pid, hidden) }
            return nil
        }.first
        XCTAssertEqual(more2?.1, 950)

        // Display items build cleanly without losing launchGroup / launchMore markers!
        let display = ThreadsListDisplayItems.build(items: expandedPage1.items, pending: [])
        XCTAssertTrue(display.contains(where: { if case .launchGroup = $0 { return true }; return false }))
        XCTAssertTrue(display.contains(where: { if case .launchMore = $0 { return true }; return false }))
    }

    // MARK: - 5. Addendum Bug #1: Live `card_changed` Updates WorkspaceViewModel & ThreadsViewModel Immediately

    @MainActor
    func testLiveCardChangedIdleToRunningToIdleUpdatesWorkspaceAndThreadsWithoutReOnAppear() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-live", nodeID: "node-live", displayName: "Mac Studio",
            remoteNoisePubB64: Data(repeating: 0x41, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        // Post each change at once: the 250 ms burst window has its own tests, and this one checks what a change updates.
        client.workspaceBurstCoalesceNanoseconds = 0
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let suiteName = "LiveTF3LiveStatus.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let threadsVM = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults))

        await workspace.refresh()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(environmentID: "env-live", socketID: socket, rawJSON: #"{"type":"phone_hello","environmentId":"env-live","label":"Mac Studio"}"#)
        bridge.emitInboundFrame(environmentID: "env-live", socketID: socket, rawJSON: #"{"type":"cards_caught_up"}"#)

        // Forensic handoff #1: `subscribe_cards` MUST request `includeRemote: true` so remote machine cards stream live.
        let cardsSub = try XCTUnwrap(bridge.subscribedTopics.first(where: { $0.topic == "subscribe_cards" }))
        let subParams = LiveGoatCoreClientProjections.parseJSONObject(cardsSub.paramsJSON)
        XCTAssertEqual(subParams?["includeRemote"] as? Bool, true, "subscribe_cards must include includeRemote: true")

        // 1. Seed idle thread card via live frame
        bridge.emitInboundFrame(
            environmentID: "env-live",
            socketID: socket,
            rawJSON: """
            {"type":"card_changed","card":{"id":"thr_live","kind":"thread","title":"Live Status Thread","status":"idle","updatedAt":"2026-12-20T08:00:00Z","latestAnswerExcerpt":"Ready","children":{"running":0,"total":0},"engine":{"providerInstanceId":"codex","cwd":"/repo"}}}
            """
        )
        await workspace.waitForLiveRefreshIdle()
        await threadsVM.loadPage(fetch: { try await client.searchThreads(query: $0) })

        let initialRow = try XCTUnwrap(threadsVM.listedThreads(snapshot: workspace.snapshot).first(where: { $0.id == "env-live::thr_live" }))
        XCTAssertEqual(initialRow.status, .ready)

        // 2. Host sends live `card_changed` transitioning `idle` -> `running` (WITHOUT re-calling loadPage or .onAppear!)
        bridge.emitInboundFrame(
            environmentID: "env-live",
            socketID: socket,
            rawJSON: """
            {"type":"card_changed","card":{"id":"thr_live","kind":"thread","title":"Live Status Thread","status":"running","activeRunId":"run_99","updatedAt":"2026-12-20T08:00:05Z","latestAnswerExcerpt":"Working on fix","children":{"running":0,"total":0},"engine":{"providerInstanceId":"codex","cwd":"/repo"}}}
            """
        )
        await workspace.waitForLiveRefreshIdle()

        // Workspace snapshot AND ThreadsViewModel listedThreads/layout MUST reflect `.working` immediately!
        let workingRow = try XCTUnwrap(threadsVM.listedThreads(snapshot: workspace.snapshot).first(where: { $0.id == "env-live::thr_live" }))
        XCTAssertEqual(workingRow.status, .working, "Live card_changed running must update ThreadsTabView immediately without re-appearing")
        let workingLayout = threadsVM.layout(threads: threadsVM.listedThreads(snapshot: workspace.snapshot), selectedThreadID: nil)
        XCTAssertEqual(workingLayout.priorityThreadIDs, ["env-live::thr_live"])

        // 3. Host sends live `card_changed` transitioning `running` -> `idle` with unread answer
        bridge.emitInboundFrame(
            environmentID: "env-live",
            socketID: socket,
            rawJSON: """
            {"type":"card_changed","card":{"id":"thr_live","kind":"thread","title":"Live Status Thread","status":"idle","unread":true,"updatedAt":"2026-12-20T08:00:20Z","latestAnswerExcerpt":"All done","children":{"running":0,"total":0},"engine":{"providerInstanceId":"codex","cwd":"/repo"}}}
            """
        )
        await workspace.waitForLiveRefreshIdle()

        let finishedRow = try XCTUnwrap(threadsVM.listedThreads(snapshot: workspace.snapshot).first(where: { $0.id == "env-live::thr_live" }))
        XCTAssertEqual(finishedRow.status, .ready)
        XCTAssertEqual(finishedRow.unreadCount, 1)
        XCTAssertEqual(finishedRow.previewText, "All done")
    }

    // MARK: - 6. Addendum Bug #2: Opened Terminal State & `Terminals N` Chip Updates Live

    @MainActor
    func testOpenedAndExitedTerminalsUpdateLiveRosterAndTerminalsChipCount() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-term", nodeID: "node-term", displayName: "MacBook Pro",
            remoteNoisePubB64: Data(repeating: 0x52, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)

        // Track host-side terminals per thread in a Swift 6 Sendable lock box
        final class HostTerminalBox: @unchecked Sendable {
            private let lock = NSLock()
            private var byThread: [String: [[String: Any]]] = [
                "thr_alpha": [],
                "thr_beta": [],
            ]
            private var notifCount = 0

            func list(_ tid: String) -> [[String: Any]] {
                lock.withLock { byThread[tid] ?? [] }
            }
            func set(_ tid: String, _ list: [[String: Any]]) {
                lock.withLock { byThread[tid] = list }
            }
            func close(_ termID: String) {
                lock.withLock {
                    for (k, arr) in byThread {
                        byThread[k] = arr.filter { ($0["terminalId"] as? String) != termID }
                    }
                }
            }
            func recordNotification() {
                lock.withLock { notifCount += 1 }
            }
            var notifications: Int {
                lock.withLock { notifCount }
            }
        }
        let box = HostTerminalBox()
        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            let tid = (params["threadId"] as? String) ?? ""
            switch method {
            case "terminal_list":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["terminals": box.list(tid)]), nil)
            case "terminal_open":
                let term: [String: Any] = [
                    "terminalId": "t-claude-1",
                    "threadId": tid,
                    "cwd": "/Users/jun/Developer/goat",
                    "argv": ["zsh"],
                    "title": "Claude Code",
                    "cols": 80,
                    "rows": 24,
                    "live": true,
                ]
                box.set(tid, [term])
                return (true, LiveGoatCoreClientProjections.encodeJSON(["terminal": term]), nil)
            case "terminal_close":
                let termID = (params["terminalId"] as? String) ?? ""
                box.close(termID)
                return (true, #"{"accepted":true}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(environmentID: "env-term", socketID: socket, rawJSON: #"{"type":"phone_hello","environmentId":"env-term","label":"MacBook Pro"}"#)
        // Seed TWO threads — terminal will open on the SECOND thread (`thr_beta`), NOT the first (`thr_alpha`)!
        bridge.emitInboundFrame(
            environmentID: "env-term", socketID: socket,
            rawJSON: #"{"type":"card_changed","card":{"id":"thr_alpha","kind":"thread","title":"Alpha","status":"idle","updatedAt":"2026-12-20T08:05:00Z","children":{"running":0,"total":0},"engine":{"providerInstanceId":"codex","cwd":"/repo"}}}"#
        )
        bridge.emitInboundFrame(
            environmentID: "env-term", socketID: socket,
            rawJSON: #"{"type":"card_changed","card":{"id":"thr_beta","kind":"thread","title":"Beta Goat","status":"idle","updatedAt":"2026-12-20T08:01:00Z","children":{"running":0,"total":0},"engine":{"providerInstanceId":"codex","cwd":"/Users/jun/Developer/goat"}}}"#
        )

        let suiteName = "LiveTF3Term.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let vm = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults))

        // Initial load: 0 terminals
        await vm.loadTerminals(client: client)
        XCTAssertEqual(ThreadsTerminalsModel.chipCount(vm.scopedTerminalSessions(connectedMachineIDs: ["env-term"])), 0)

        let token = NotificationCenter.default.addObserver(forName: .goatLiveTerminalsDidChange, object: nil, queue: nil) { _ in
            box.recordNotification()
        }
        defer { NotificationCenter.default.removeObserver(token) }

        // User opens a terminal on `thr_beta` (second thread!)
        _ = try await client.openTerminal(
            environmentID: "env-term",
            threadID: "env-term::thr_beta",
            terminalID: "t-claude-1",
            cwd: "/Users/jun/Developer/goat",
            initialInput: nil
        )
        XCTAssertGreaterThanOrEqual(box.notifications, 1, "Opening a terminal must post .goatLiveTerminalsDidChange")

        // Reloading global terminal roster (`threadID: nil`) MUST find `t-claude-1` on `thr_beta`!
        await vm.loadTerminals(client: client)
        let scopedAfterOpen = vm.scopedTerminalSessions(connectedMachineIDs: ["env-term"])
        XCTAssertEqual(scopedAfterOpen.count, 1)
        XCTAssertEqual(scopedAfterOpen.first?.sessionID, "t-claude-1")
        XCTAssertEqual(scopedAfterOpen.first?.status, .running)
        XCTAssertEqual(ThreadsTerminalsModel.chipCount(scopedAfterOpen), 1, "Terminals chip must show 1 running terminal")

        // Host sends `terminal_exited` over WS -> status transitions to `.exited`, chip count drops to 0, and notifies!
        let beforeExitNotifs = box.notifications
        box.set("thr_beta", [[
            "terminalId": "t-claude-1",
            "threadId": "thr_beta",
            "cwd": "/Users/jun/Developer/goat",
            "argv": ["zsh"],
            "title": "Claude Code",
            "cols": 80,
            "rows": 24,
            "live": false,
        ]])
        bridge.emitInboundFrame(
            environmentID: "env-term",
            socketID: socket,
            rawJSON: #"{"type":"terminal_exited","terminalId":"t-claude-1","reason":"exited","exitCode":0}"#
        )
        XCTAssertGreaterThan(box.notifications, beforeExitNotifs, "terminal_exited WS frame must post .goatLiveTerminalsDidChange")

        await vm.loadTerminals(client: client)
        let scopedAfterExit = vm.scopedTerminalSessions(connectedMachineIDs: ["env-term"])
        XCTAssertEqual(scopedAfterExit.first?.status, .exited, "TerminalSummary with live: false must project as .exited")
        XCTAssertEqual(ThreadsTerminalsModel.chipCount(scopedAfterExit), 0)

        // Closing removes it cleanly and notifies
        let beforeCloseNotifs = box.notifications
        _ = try await client.closeTerminalSession(sessionID: "t-claude-1")
        XCTAssertGreaterThan(box.notifications, beforeCloseNotifs, "closeTerminalSession must post .goatLiveTerminalsDidChange")
        await vm.loadTerminals(client: client)
        XCTAssertTrue(vm.scopedTerminalSessions(connectedMachineIDs: ["env-term"]).isEmpty)

        // createTerminalSession must unwrap `{"terminal": ...}` wrapper cleanly and notify
        let beforeCreateNotifs = box.notifications
        let created = try await client.createTerminalSession(threadID: "env-term::thr_beta", cwd: "/Users/jun/Developer/goat", title: "Claude Code")
        XCTAssertEqual(created.sessionID, "t-claude-1")
        XCTAssertEqual(created.status, .running)
        XCTAssertGreaterThan(box.notifications, beforeCreateNotifs)

        // `terminal_status` WS frame with `live: false` transitions cached status to `.exited` immediately
        let beforeStatusNotifs = box.notifications
        bridge.emitInboundFrame(
            environmentID: "env-term",
            socketID: socket,
            rawJSON: #"{"type":"terminal_status","terminalId":"t-claude-1","status":"exited","live":false,"exitCode":0}"#
        )
        XCTAssertGreaterThan(box.notifications, beforeStatusNotifs)
    }

    @MainActor
    func testWorkspaceViewModelDoesNotDoubleWrapCutoverGatedClient() {
        let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainForRealHub(),
            protectedDataGate: protectedData
        )
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData))
        let alreadyGated = CutoverGatedGoatCoreClient(underlying: PreviewGoatCoreClient(), cutoverGate: gate)
        let workspace = WorkspaceViewModel(client: alreadyGated, identity: .preview, cutoverGate: gate)
        XCTAssertTrue(workspace.client as AnyObject === alreadyGated as AnyObject, "WorkspaceViewModel must not double-wrap an already-gated client")
    }

    // MARK: - 7. C-Gate Round 1 Regression Tests (P1-1 .. P1-5 & P2s)

    func testP1_1ArchivedOnlyChildCountsNeverFabricatePhantomGroupOrDeadShowMoreOrExtraDots() {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        // Archived-only childCounts (total: 5, running: 0, needsYou: 0) with 0 live loaded children
        let archivedOnlyParent = ThreadSummary(
            id: "env-1::thr_arch", title: "Archived kids only", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1",
            updatedAt: base, childCounts: ThreadChildCounts(running: 0, total: 5, needsYou: 0)
        )
        let archivedLayout = ThreadListPartition.build(ThreadListPartitionInput(threads: [archivedOnlyParent]))
        XCTAssertFalse(
            archivedLayout.items.contains(where: { if case .launchGroup = $0 { return true }; return false }),
            "Archived-only childCounts.total must not fabricate an empty phantom launchGroup row"
        )

        // Parent with 2 loaded children and host total 10: expanding shows the 2 loaded children with NO dead `+8 more`
        let partialParent = ThreadSummary(
            id: "env-1::thr_partial", title: "Partial host count", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1",
            updatedAt: base, childCounts: ThreadChildCounts(running: 1, total: 10, needsYou: 0)
        )
        let c1 = ThreadSummary(
            id: "env-1::thr_c1", title: "C1", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .running, unreadCount: 0, isPinned: false, machineID: "env-1",
            updatedAt: base, launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_partial", via: "thread_launch")
        )
        let c2 = ThreadSummary(
            id: "env-1::thr_c2", title: "C2", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1",
            updatedAt: base, launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_partial", via: "thread_launch")
        )
        var expandedInput = ThreadListPartitionInput(threads: [partialParent, c1, c2])
        expandedInput.expandedLaunchGroups = [partialParent.id: true]
        let expanded = ThreadListPartition.build(expandedInput)
        XCTAssertFalse(
            expanded.items.contains(where: { if case .launchMore = $0 { return true }; return false }),
            "Must not emit a dead +N more row when all loaded children are already shown"
        )

        // Overlapping host running=1 + needsYou=1 on total=1 must cap synthesized dots to 1 (never 2 dots for 1 thread)
        let overlapSummary = summarizeLaunchGroup([], hostCounts: ThreadChildCounts(running: 1, total: 1, needsYou: 1))
        XCTAssertEqual(overlapSummary.count, 1)
        XCTAssertEqual(overlapSummary.dots.count, 1)
        XCTAssertEqual(overlapSummary.dots, [.attention])
    }

    @MainActor
    func testP1_2ListedThreadsDropsOrphansKeepsCrossMachineChildrenAndSearchFiltersRelayedPeer() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-mbp::thr_p", title: "Coordinator", projectName: "goat", machineName: "MBP",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-mbp", updatedAt: base
        )
        let remoteChild = ThreadSummary(
            id: "node-studio::thr_rc", title: "Remote Child", projectName: "goat", machineName: "Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "node-studio", updatedAt: base,
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p", environmentID: "env-mbp", via: "delegate_task")
        )
        let orphanChild = ThreadSummary(
            id: "env-mbp::thr_orphan", title: "Orphan Child", projectName: "goat", machineName: "MBP",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-mbp", updatedAt: base,
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_missing_parent", via: "thread_launch")
        )
        let detachedChild = ThreadSummary(
            id: "env-mbp::thr_detached", title: "Detached", projectName: "goat", machineName: "MBP",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-mbp", updatedAt: base,
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p", via: "thread_launch"),
            organizedParent: .detached
        )

        let suiteName = "LiveTF3P1_2.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let vm = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults))
        vm.selectMachine("env-mbp")
        await vm.loadPage(fetch: { _ in
            ThreadPageResult(items: [parent], nextCursor: nil, hasMore: false, totalCount: 1)
        })
        let mac = MachineSummary(id: "env-mbp", name: "MBP", transportLabel: "Pen", status: .online, activeThreadCount: 3)
        let studio = MachineSummary(id: "node-studio", name: "Studio", transportLabel: "Pen", status: .online, activeThreadCount: 1)
        let snap = WorkspaceSnapshot(
            accountInitials: "G", activeMachine: mac, machines: [mac, studio], bots: [],
            threads: [parent, remoteChild, orphanChild, detachedChild], inboxItems: [], librarySections: []
        )
        let listedIDs = Set(vm.listedThreads(snapshot: snap).map(\.id))
        XCTAssertTrue(listedIDs.contains(parent.id))
        XCTAssertTrue(listedIDs.contains(remoteChild.id), "Cross-machine child of a listed parent must be retained under machine filter")
        XCTAssertFalse(listedIDs.contains(orphanChild.id), "Orphan child whose parent is not on the page must not bypass paging")
        XCTAssertFalse(listedIDs.contains(detachedChild.id), "Detached thread not on the page must not bypass paging")

        // Relayed remote peer machine filter in LiveGoatCoreClient.searchThreads
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-mbp", nodeID: "node-mbp", displayName: "MBP",
            remoteNoisePubB64: Data(repeating: 0x61, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(environmentID: "env-mbp", socketID: socket, rawJSON: #"{"type":"phone_hello","environmentId":"env-mbp","label":"MBP"}"#)
        bridge.emitInboundFrame(
            environmentID: "env-mbp", socketID: socket,
            rawJSON: #"{"type":"card_changed","card":{"id":"thr_studio_1","kind":"thread","title":"Studio Work","machine":{"nodeId":"node-studio","name":"mac-studio"},"status":"idle","updatedAt":"2026-12-20T08:00:00Z","children":{"running":0,"total":0},"engine":{"providerInstanceId":"codex","cwd":"/repo"}}}"#
        )
        let page = try await client.searchThreads(query: ThreadSearchQuery(machineID: "node-studio"))
        XCTAssertEqual(page.items.map(\.id), ["node-studio::thr_studio_1"], "searchThreads(machineID:) must return relayed fleet peer cards")
    }

    func testP1_3SettlingParentKeepsFinishedLocalWorkersFoldedAndSnoozedChildDoesNotLiftUnseen() {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-1::thr_p", title: "Settled Parent", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1", updatedAt: base
        )
        let worker = ThreadSummary(
            id: "env-1::thr_w", title: "Finished Local Worker", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1", updatedAt: base,
            parentThreadID: "thr_p"
        )
        let snoozedUnreadChild = ThreadSummary(
            id: "env-1::thr_snoozed_c", title: "Snoozed Child", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 2, isPinned: false, machineID: "env-1", updatedAt: base,
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p", via: "thread_launch")
        )
        var input = ThreadListPartitionInput(threads: [parent, worker, snoozedUnreadChild])
        input.now = base
        input.lifecycle = ThreadListLifecycleSnapshot(
            lifecycles: [
                parent.id: ThreadListLifecycle(settled: true),
                worker.id: ThreadListLifecycle(settled: false),
                snoozedUnreadChild.id: ThreadListLifecycle(settled: true, snoozedUntil: base.addingTimeInterval(3600)),
            ],
            capabilities: ["env-1": [.settlement, .snooze, .pinning]]
        )
        let layout = ThreadListPartition.build(input)
        // Parent stays settled (collapsed shelf -> 0 visible rows); worker must NOT explode into top-level Active!
        XCTAssertTrue(layout.rows.isEmpty, "Settling parent must keep finished local parent.threadId worker folded, got: \(layout.rows.map(\.id))")
        XCTAssertTrue(layout.priorityThreadIDs.isEmpty, "Snoozed unread child must not lift settled parent into Priority")
    }

    @MainActor
    func testP1_4CardsCaughtUpDoesNotBlastTerminalDiscoveryNotification() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-cold", nodeID: "node-cold", displayName: "Cold Mac",
            remoteNoisePubB64: Data(repeating: 0x71, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        // The connect drain holds terminal notices back until it ends, so let it finish before counting.
        await client.waitForDrainIdle()

        final class Counter: @unchecked Sendable {
            private let lock = NSLock()
            private var n = 0
            func inc() { lock.withLock { n += 1 } }
            var value: Int { lock.withLock { n } }
        }
        let counter = Counter()
        let obs = NotificationCenter.default.addObserver(forName: .goatLiveTerminalsDidChange, object: nil, queue: nil) { _ in
            counter.inc()
        }
        defer { NotificationCenter.default.removeObserver(obs) }

        bridge.emitInboundFrame(environmentID: "env-cold", socketID: socket, rawJSON: #"{"type":"cards_caught_up"}"#)
        XCTAssertEqual(counter.value, 0, "cards_caught_up must not trigger global terminal_list fan-out across 19+ machines (c533cc7356)")

        bridge.emitInboundFrame(environmentID: "env-cold", socketID: socket, rawJSON: #"{"type":"terminal_status","terminalId":"term-cold-1","status":"running"}"#)
        XCTAssertEqual(counter.value, 1, "Explicit terminal_status updates must still notify terminal observers")
    }

    @MainActor
    func testP1_5LiftedRowStatusAndPriorityClearAndMarkAllIncludeFoldedUnseen() {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parentApproval = ThreadSummary(
            id: "env-1::thr_pa", title: "Parent A", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1", updatedAt: base
        )
        let childApproval = ThreadSummary(
            id: "env-1::thr_ca", title: "Child Approval", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .needsApproval, unreadCount: 1, isPinned: false, machineID: "env-1",
            status: .approval, updatedAt: base,
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_pa", via: "thread_launch")
        )
        let parentUnseen = ThreadSummary(
            id: "env-1::thr_pu", title: "Parent U", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1", updatedAt: base
        )
        let childUnseen = ThreadSummary(
            id: "env-1::thr_cu", title: "Child Unseen", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 1, isPinned: false, machineID: "env-1", updatedAt: base,
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_pu", via: "thread_launch")
        )
        let all = [parentApproval, childApproval, parentUnseen, childUnseen]

        let suiteName = "LiveTF3P1_5.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let vm = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults))
        // Seed lifecycle with markRead capability
        let layout = ThreadListPartition.build({
            var input = ThreadListPartitionInput(threads: all)
            input.now = base
            input.lifecycle = ThreadListLifecycleSnapshot(
                lifecycles: [:],
                capabilities: ["env-1": [.settlement, .snooze, .pinning]],
                calls: [.markRead]
            )
            return input
        }())
        let rowA = layout.rows.first(where: { $0.id == parentApproval.id })!
        let rowU = layout.rows.first(where: { $0.id == parentUnseen.id })!
        XCTAssertEqual(ThreadRowVoiceOver.status(rowA), .approval, "Idle parent lifted by child approval must show Approval status")
        XCTAssertTrue(ThreadRowVoiceOver.isUnread(rowU), "Idle parent lifted by folded unseen child must show unread emphasis")
        XCTAssertEqual(layout.foldedUnseenByParentID[parentUnseen.id], [childUnseen.id])

        // Hold both parents in Priority and verify `priorityClearPlan` NEVER clears parentApproval (rank 0 lift)
        vm.notePriorityRows([parentApproval.id, parentUnseen.id])
        let clearWithoutMarkRead = vm.priorityClearPlan(threads: all)
        XCTAssertFalse(clearWithoutMarkRead.releaseIDs.contains(parentApproval.id), "Parent lifted by child approval must NEVER be released as clearable read")
        XCTAssertFalse(clearWithoutMarkRead.releaseIDs.contains(parentUnseen.id), "Parent lifted by folded unseen child must not be dropped when markRead is unavailable")
    }
}
