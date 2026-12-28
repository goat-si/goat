import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 25 lane I2. The Settings tests flip the real Settings page model and read the list the tab draws.
@MainActor
final class Build25ThreadListInboxTests: XCTestCase {
    private typealias F = ThreadListFixtures

    // MARK: TH-01 project grouping

    private static let repositoryProjects = [
        NewTaskProjectOption(id: "p-a", environmentId: "mac-studio", title: "goat", workspaceRoot: "/dev/goat",
                             repositoryIdentity: "github.com/goat-si/goat"),
        NewTaskProjectOption(id: "p-b", environmentId: "mbp", title: "goat", workspaceRoot: "/work/goat",
                             repositoryIdentity: "github.com/goat-si/goat"),
    ]

    private func projectThread(_ id: String, machine: String, project: String, root: String) -> ThreadSummary {
        ThreadSummary(id: "\(machine)::\(id)", title: id, projectName: project, machineName: machine, previewText: "",
                      runState: .idle, unreadCount: 0, isPinned: false, machineID: machine, projectID: project,
                      projectTitle: "goat", projectWorkspaceRoot: root)
    }

    func testTH01_ProjectGroupingSettingChangesTheProjectsAndTheFilteredList() throws {
        let vm = F.viewModel()
        vm.setProjectRepositoryCatalog(ThreadProjectRepositoryCatalog(projects: Self.repositoryProjects))
        let threads = [
            projectThread("one", machine: "mac-studio", project: "p-a", root: "/dev/goat"),
            projectThread("two", machine: "mbp", project: "p-b", root: "/work/goat"),
        ]
        let page = SettingsProjectGroupingPageModel(preferences: vm.appPreferences)

        page.select("repository")
        XCTAssertEqual(vm.projectOptions(from: threads).count, 1)
        vm.selectProject(try XCTUnwrap(vm.projectOptions(from: threads).first?.key))
        XCTAssertEqual(Set(vm.layout(threads: threads, selectedThreadID: nil).rows.map(\.id)), Set(threads.map(\.id)))

        page.select("separate")
        let separate = vm.projectOptions(from: threads)
        XCTAssertEqual(separate.count, 2, "Keep separate shows every workspace as its own project")
        vm.selectProject(try XCTUnwrap(separate.first { $0.memberProjectKeys.contains(threads[0].projectKey) }?.key))
        XCTAssertEqual(vm.layout(threads: threads, selectedThreadID: nil).rows.map(\.id), [threads[0].id])

        page.select("repository")
        XCTAssertEqual(vm.projectOptions(from: threads).count, 1, "switching back groups them again")
    }

    // MARK: TH-02 working section

    func testTH02_WorkingSectionToggleMovesWorkingThreadsOutOfTheirSection() async {
        let vm = F.viewModel()
        // The preview host reports this thread as working.
        let threads = [F.thread("thr-page2-push"), F.thread("idle")]
        await vm.loadLifecycle(threads: threads, client: PreviewGoatCoreClient())
        let page = SettingsThreadBehaviorPageModel(preferences: vm.appPreferences)

        XCTAssertEqual(vm.layout(threads: threads, selectedThreadID: nil).workingCount, 1)
        page.workingSection = false
        let off = vm.layout(threads: threads, selectedThreadID: nil)
        XCTAssertEqual(off.workingCount, 0, "the Working header is gone")
        XCTAssertEqual(off.rows.map(\.id), ["thr-page2-push"], "its thread is listed above the shelf")
        XCTAssertEqual(off.settledCount, 1, "the idle one stands in the shelf either way")
        page.workingSection = true
        XCTAssertEqual(vm.layout(threads: threads, selectedThreadID: nil).workingCount, 1)
    }

    // MARK: Live host

    private static let envID = "env-b25"
    private static let nodeID = "node-b25"

    private final class HostCalls: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [(method: String, params: [String: Any])] = []
        private var answers: [String: [String: Any]] = [:]
        func answer(_ method: String, _ payload: [String: Any]) { lock.withLock { answers[method] = payload } }
        func respond(_ method: String, _ paramsJSON: String) -> String {
            lock.withLock {
                stored.append((method, LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]))
                return LiveGoatCoreClientProjections.encodeJSON(answers[method] ?? [:])
            }
        }
        func params(_ method: String) -> [[String: Any]] { lock.withLock { stored.filter { $0.method == method }.map(\.params) } }
        func inputs(op: String) -> [[String: Any]] {
            params("orchestration_change").compactMap { $0["request"] as? [String: Any] }
                .filter { $0["op"] as? String == op }.compactMap { $0["input"] as? [String: Any] }
        }
    }

    /// The live client on a fake socket, with unread marks of its own.
    @MainActor
    private struct Host {
        let client: LiveGoatCoreClient
        let bridge: FakeNativeClientBridge
        let socketID: String
        let calls: HostCalls
        let workspace: WorkspaceViewModel

        func emit(_ frame: [String: Any]) async {
            bridge.emitInboundFrame(environmentID: envID, socketID: socketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame))
            await client.waitForDrainIdle()
        }

        func thread(_ scopedID: String) async throws -> ThreadSummary {
            await workspace.refresh()
            return try XCTUnwrap(workspace.threads.first { $0.id == scopedID })
        }
    }

    private func defaults() -> UserDefaults {
        let suite = "b25-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        return defaults
    }

    private func makeHost(marks: UserDefaults? = nil) async throws -> Host {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: Self.envID, nodeID: Self.nodeID, displayName: "Studio",
            remoteNoisePubB64: Data(repeating: 0x55, count: 32).base64EncodedString(), relays: ["wss://relay.goat.si"], direct: [],
            hostAddress: "wss://relay.goat.si", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        client.frames.threadList.facts.manualUnread = ThreadManualUnreadMarks(defaults: marks ?? defaults())
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = bridge.openedSockets.first { $0.nodeID == Self.nodeID }?.socketID ?? "sock-\(Self.envID)"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.envID, socketID: socketID, state: "connected", detail: nil)], hasMore: false
        ))
        await client.waitForDrainIdle()
        let calls = HostCalls()
        bridge.rpcResponder = { method, params in (true, calls.respond(method, params), nil) }
        let host = Host(client: client, bridge: bridge, socketID: socketID, calls: calls, workspace: WorkspaceViewModel(
            client: client, identity: .preview, fleetUI: FleetUIStore(defaults: defaults())
        ))
        await host.emit(["type": "phone_hello", "host": ["id": Self.nodeID, "name": "Studio"],
                         "scopes": ["orchestration:read", "orchestration:operate"]])
        return host
    }

    private func card(_ id: String, _ extra: [String: Any] = [:]) -> [String: Any] {
        ["id": id, "kind": "user", "title": "Thread \(id)", "status": "idle", "updatedAt": "2026-12-22T10:00:00Z", "appliedSeq": 9]
            .merging(extra) { $1 }
    }

    private func row(_ thread: ThreadSummary, _ vm: ThreadsViewModel) -> ThreadListRowModel {
        ThreadListRowModel(thread: thread, lifecycle: vm.lifecycle.lifecycle(for: thread.id), variant: .card, snoozed: false,
                           pinned: false, canMoveUp: false, canMoveDown: false)
    }

    private func menu(_ thread: ThreadSummary, _ vm: ThreadsViewModel, _ host: Host) -> [ThreadRowAction] {
        ThreadRowActionResolver.menu(vm.rowActionContext(for: row(thread, vm), destinations: ThreadsTabDestinations(openMachines: {}), client: host.client))
            .compactMap(\.action)
    }

    private func perform(_ action: ThreadRowAction, on thread: ThreadSummary, _ vm: ThreadsViewModel, _ host: Host) async {
        await vm.perform(action, on: row(thread, vm), client: host.client, destinations: ThreadsTabDestinations(openMachines: {})) {
            await vm.loadLifecycle(threads: [thread], client: host.client)
        }
    }

    func testTH01_GroupByRepositoryPathKeepsMonorepoFoldersApart() async throws {
        let host = try await makeHost()
        func project(_ id: String, _ root: String, repository: String) -> [String: Any] {
            ["id": id, "title": id, "workspaceRoot": root,
             "repositoryIdentity": ["canonicalKey": "github.com/goat-si/goat", "rootPath": repository]]
        }
        await host.emit(["type": "projects", "projects": [
            project("root", "/dev/goat", repository: "/dev/goat"), project("copy", "/dev/goat-2", repository: "/dev/goat-2"),
            project("web", "/dev/goat/apps/web", repository: "/dev/goat"), project("web2", "/dev/goat-2/apps/web", repository: "/dev/goat-2"),
        ]])
        let vm = F.viewModel()
        await vm.loadProjectRepositoryCatalog(client: host.client)
        let threads = [("root", "/dev/goat"), ("copy", "/dev/goat-2"), ("web", "/dev/goat/apps/web"), ("web2", "/dev/goat-2/apps/web")]
            .map { projectThread("t-\($0)", machine: Self.envID, project: $0, root: $1) }
        let page = SettingsProjectGroupingPageModel(preferences: vm.appPreferences)
        XCTAssertEqual(vm.projectOptions(from: threads).count, 1)
        page.select("repository_path")
        let options = vm.projectOptions(from: threads)
        XCTAssertEqual(options.map(\.memberProjectKeys), [
            ["\(Self.envID):root", "\(Self.envID):copy"], ["\(Self.envID):web", "\(Self.envID):web2"],
        ], "both checkouts of a folder are one project, and the folder is not the repository")
        vm.selectProject(try XCTUnwrap(options.last?.key))
        XCTAssertEqual(Set(vm.layout(threads: threads, selectedThreadID: nil).rows.map(\.id)), [threads[2].id, threads[3].id])
    }

    // MARK: TH-04 another machine's threads

    func testTH04_ARelayedThreadCanBeArchivedAndDeletedWhenItsHostForwardsIt() async throws {
        let host = try await makeHost()
        let vm = F.viewModel()
        await host.emit(["type": "cards_changed", "cards": [card("far", ["machine": ["nodeId": "node-peer", "name": "Peer"]])]])
        let thread = try await host.thread("node-peer::far")
        await vm.loadLifecycle(threads: [thread], client: host.client)
        XCTAssertFalse(menu(thread, vm, host).contains(.archive), "an older host does not forward it")

        await host.emit(["type": "host_status", "subId": "s", "remoteDeleteArchive": true, "softDeleteReceipts": true])
        await vm.loadLifecycle(threads: [thread], client: host.client)
        let actions = menu(thread, vm, host)
        XCTAssertTrue(actions.contains(.archive))
        XCTAssertTrue(actions.contains(.delete))

        await perform(.archive, on: thread, vm, host)
        XCTAssertEqual((host.calls.params("archive_thread").first?["machine"] as? [String: Any])?["nodeId"] as? String, "node-peer")
        await perform(.delete, on: thread, vm, host)
        XCTAssertTrue(vm.deletionMessage(for: thread).contains("Peer"))
        await vm.confirmDelete(client: host.client, refresh: {})
        XCTAssertEqual((host.calls.params("delete_thread").first?["machine"] as? [String: Any])?["nodeId"] as? String, "node-peer")
        XCTAssertNil(vm.undoNotice, "only its own machine can restore it")
    }

    // MARK: TH-05 search match

    func testTH05_ASearchResultOpensAtTheMessageItWasFoundBy() async throws {
        let host = try await makeHost()
        await host.emit(["type": "cards_changed", "cards": [card("found"), card("titled")]])
        host.calls.answer("search_threads", ["searchThreads": [
            "matches": [
                ["threadId": "found", "title": "Thread found", "status": "idle", "source": "assistant", "snippet": "the needle",
                 "messageId": "msg-7", "updatedAt": "2026-12-22T10:00:00Z", "archived": false],
                ["threadId": "titled", "title": "needle", "status": "idle", "source": "title", "snippet": "",
                 "updatedAt": "2026-12-22T09:00:00Z", "archived": false],
            ],
            "total": 2, "hasMore": false, "truncated": false, "indexComplete": true,
        ]])
        let vm = F.viewModel()
        vm.openSearch(entryOffset: nil)
        vm.searchQuery = " needle "
        await F.loadHostPage(vm, host.client)
        let results = vm.listedThreads(workspaceThreads: nil)
        let jump = ThreadHistoryJump()

        vm.openThread(try XCTUnwrap(results.first { $0.id.hasSuffix("titled") }), in: host.workspace, jump: jump)
        XCTAssertNil(jump.pending, "a title match has no message to go to")
        let found = try XCTUnwrap(results.first { $0.id.hasSuffix("found") })
        vm.openThread(found, in: host.workspace, jump: jump)
        let request = try XCTUnwrap(jump.take(threadID: found.id))
        XCTAssertEqual(request.messageID, "msg-7")
        XCTAssertEqual(request.query, "needle")

        ThreadsTabView(workspace: host.workspace, viewModel: vm).open(found)
        XCTAssertEqual(ThreadHistoryJump.shared.take(threadID: found.id)?.messageID, "msg-7", "the tab's rows open the same way")

        vm.cancelSearch()
        vm.openThread(found, in: host.workspace, jump: jump)
        XCTAssertNil(jump.pending, "browsing opens the thread where it was")
    }

    // MARK: TH-06 inbox search

    func testTH06_InboxSearchReadsThreadRequestAndMachine() {
        let item = InboxDecisionItem(
            id: "a", threadID: "t", kind: .approval, title: "Run a command", summary: "rm -rf build", requiresBiometricApproval: false,
            machineID: "mac", threadTitle: "Release checklist"
        )
        func matches(_ query: String) -> Bool {
            inboxMatchesSearch(item, query: query, threadLabel: "배포 점검", machineLabel: "Studio")
        }
        for query in ["", "  ", "RELEASE", "rm -rf", "run a", "studio", "배포"] { XCTAssertTrue(matches(query), query) }
        XCTAssertFalse(matches("unrelated"))
        let vm = InboxViewModel()
        let other = InboxDecisionItem(id: "b", threadID: "u", kind: .approval, title: "Deploy", summary: "", requiresBiometricApproval: false,
                                      machineID: "mac")
        let tab = InboxTabView(workspace: WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview,
                                                             fleetUI: FleetUIStore(defaults: defaults())), viewModel: vm)
        XCTAssertEqual(tab.shownItems([item, other], machines: [], machineFilter: nil).map(\.id), ["a", "b"])
        vm.searchQuery = "checklist"
        XCTAssertEqual(tab.shownItems([item, other], machines: [], machineFilter: nil).map(\.id), ["a"])
        vm.searchQuery = "  "
        XCTAssertFalse(vm.isSearching)
        vm.searchQuery = "x"
        XCTAssertTrue(vm.isSearching)
    }

    // MARK: TH-07 undo a delete

    func testTH07_UndoAfterDeletingRestoresTheNewestReceipt() async throws {
        let host = try await makeHost()
        let vm = F.viewModel()
        await host.emit(["type": "host_status", "subId": "s", "softDeleteReceipts": true])
        await host.emit(["type": "cards_changed", "cards": [card("gone")]])
        let thread = try await host.thread("\(Self.envID)::gone")
        await vm.loadLifecycle(threads: [thread], client: host.client)
        func receipt(_ id: String, _ threadID: String, _ deletedAt: String) -> [String: Any] {
            ["receiptId": id, "threadId": threadID, "deletedAt": deletedAt, "expiresAt": "2026-12-30T00:00:00Z"]
        }
        host.calls.answer("list_delete_receipts", ["deleteReceipts": [
            receipt("old", "gone", "2026-12-20T00:00:00Z"), receipt("new", "gone", "2026-12-22T00:00:00Z"),
            receipt("other", "else", "2026-12-23T00:00:00Z"),
        ]])
        await perform(.delete, on: thread, vm, host)
        await vm.confirmDelete(client: host.client, refresh: {})
        XCTAssertEqual(vm.undoNotice?.message, "Deleted thread")
        await vm.undo(client: host.client, refresh: {})
        XCTAssertEqual(host.calls.params("restore_deleted_thread").map { $0["receiptId"] as? String }, ["new"])
        XCTAssertNil(vm.alert)
    }

    func testTH07_AHostThatDeletesForGoodOffersNoUndo() async throws {
        let host = try await makeHost()
        let vm = F.viewModel()
        await host.emit(["type": "host_status", "subId": "s", "softDeleteReceipts": false])
        await host.emit(["type": "cards_changed", "cards": [card("gone")]])
        let thread = try await host.thread("\(Self.envID)::gone")
        await vm.loadLifecycle(threads: [thread], client: host.client)
        await perform(.delete, on: thread, vm, host)
        await vm.confirmDelete(client: host.client, refresh: {})
        XCTAssertEqual(host.calls.params("delete_thread").count, 1)
        XCTAssertNil(vm.undoNotice)
    }

    // MARK: TH-08 and TH-09 thread groups

    private func group(_ id: String, _ position: Int, members: [[String: Any]] = []) -> [String: Any] {
        ["groupId": id, "title": id, "ownerMachine": Self.nodeID, "members": members, "createdBy": "person", "rollbackOnEmpty": false,
         "position": position, "revision": 1, "createdAt": "2026-12-22T00:00:00Z", "updatedAt": "2026-12-22T00:00:00Z"]
    }

    private func loadGroups(_ groups: [[String: Any]], _ store: ThreadGroupsStore, _ host: Host) async throws {
        store.syncSubscriptions(client: host.client, environmentIDs: [Self.envID])
        let subID = try XCTUnwrap(host.bridge.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .last { $0["type"] as? String == "subscribe_thread_groups" }?["subId"] as? String)
        await host.emit(["type": "thread_groups", "subId": subID, "groups": groups])
        for _ in 0..<2_000 where store.allGroups.count != groups.count { await Task.yield() }
        XCTAssertEqual(store.allGroups.count, groups.count)
    }

    func testTH08_AGroupMovesPastItsShownNeighbour() async throws {
        let host = try await makeHost()
        let store = F.viewModel().threadGroups
        defer { store.stopAll() }
        try await loadGroups([group("a", 0), group("hidden", 1), group("b", 2)], store, host)
        let shown = store.allGroups.filter { $0.groupID != "hidden" }
        XCTAssertNil(ThreadGroupsStore.neighbour(of: shown[0], .up, in: shown))
        XCTAssertNil(ThreadGroupsStore.neighbour(of: shown[1], .down, in: shown))

        host.calls.answer("orchestration_change", ["threadGroup": group("a", 2)])
        let moved = await store.moveGroup(shown[0], .down, in: shown, client: host.client)
        XCTAssertTrue(moved)
        XCTAssertEqual(host.calls.inputs(op: "update_group").first?["position"] as? Int, 2, "b's place in the host's own order")
        XCTAssertEqual(store.allGroups.map(\.groupID), ["hidden", "b", "a"])

        host.calls.answer("orchestration_change", ["threadGroup": group("a", 1)])
        let after = store.allGroups.filter { $0.groupID != "hidden" }
        _ = await store.moveGroup(after[1], .up, in: after, client: host.client)
        XCTAssertEqual(store.allGroups.map(\.groupID), ["hidden", "a", "b"])
    }

    func testTH09_TheBoardShowsStateTokensAndCostAndStopsAMember() async throws {
        let host = try await makeHost()
        let store = F.viewModel().threadGroups
        defer { store.stopAll() }
        func usage(_ tokens: Int, _ amount: Double) -> [String: Any] { ["usedTokens": tokens, "cost": ["amount": amount, "currency": "USD"]] }
        await host.emit(["type": "host_status", "subId": "s", "remoteThreadCommands": true])
        await host.emit(["type": "cards_changed", "cards": [
            card("run", ["status": "running", "activeRunId": "r1", "contextUsage": usage(1200, 0.5)]),
            card("far", ["status": "running", "activeRunId": "r2", "contextUsage": usage(300, 0.25), "machine": ["nodeId": "node-peer", "name": "Peer"]]),
            card("done"),
            card("asks", ["status": "needs_you", "activeRunId": "r3", "needsYou": ["kind": "question", "summary": "Which branch?"]]),
        ]])
        await host.workspace.refresh()
        try await loadGroups([group("g", 0, members: [
            ["machineId": Self.nodeID, "threadId": "run", "role": "parent"], ["machineId": "node-peer", "threadId": "far", "role": "child"],
            ["machineId": Self.nodeID, "threadId": "done", "role": "member"], ["machineId": "node-away", "threadId": "lost", "role": "member"],
            ["machineId": Self.nodeID, "threadId": "asks", "role": "child"],
        ])], store, host)
        let board = ThreadGroupBoard(
            group: try XCTUnwrap(store.allGroups.first), threads: host.workspace.threads,
            usage: { host.client.contextUsage(threadID: $0.id) }, isRelayed: { host.client.groupRoute(threadID: $0.id)?.nodeID != nil },
            hasActiveRun: { host.client.hasActiveRun(threadID: $0.id) }
        )
        XCTAssertEqual(board.machines.map { $0.members.map(\.record.threadID) }, [["run", "done", "asks"], ["far"], ["lost"]])
        XCTAssertEqual(board.members.map(\.status), [.running, .idle, .needsYou, .running, .unknown])
        XCTAssertEqual(board.usedTokens, 1500)
        XCTAssertEqual(board.costs, ["USD": 0.75])
        XCTAssertEqual(board.members.map(\.canStop), [true, false, true, true, false])

        await store.stopBoardMember(board.members[0], client: host.client, refresh: {})
        XCTAssertEqual(host.calls.inputs(op: "force_stop").map { $0["threadId"] as? String }, ["run"])
        await store.stopBoardMember(board.members[3], client: host.client, refresh: {})
        XCTAssertEqual(host.calls.inputs(op: "force_stop").count, 1, "another machine takes the ordinary stop")
        XCTAssertEqual((host.calls.params("stop_thread").first?["machine"] as? [String: Any])?["nodeId"] as? String, "node-peer")
    }

    // MARK: IS-04 mark unread

    func testIS04_MarkUnreadHoldsUntilTheThreadIsOpenedOrRead() async throws {
        let marks = defaults()
        let host = try await makeHost(marks: marks)
        let vm = F.viewModel()
        await host.emit(["type": "cards_changed", "cards": [
            card("read", ["latestRunCompletedAt": "2026-12-22T09:59:00Z"]), card("new"),
            card("busy", ["status": "running", "activeRunId": "r", "latestRunCompletedAt": "2026-12-22T09:00:00Z"]),
            card("unread", ["unread": true, "latestRunCompletedAt": "2026-12-22T09:59:00Z"]),
        ]])
        let thread = try await host.thread("\(Self.envID)::read")
        await vm.loadLifecycle(threads: host.workspace.threads, client: host.client)
        XCTAssertTrue(menu(thread, vm, host).contains(.markUnread))
        for id in ["new", "busy", "unread"] {
            let other = try await host.thread("\(Self.envID)::\(id)")
            XCTAssertFalse(menu(other, vm, host).contains(.markUnread), id)
        }

        await perform(.markUnread, on: thread, vm, host)
        XCTAssertNil(vm.alert)
        XCTAssertTrue(ThreadRowTrailing.isUnread(row(thread, vm)))
        XCTAssertFalse(menu(thread, vm, host).contains(.markUnread))
        XCTAssertEqual(ThreadManualUnreadMarks(defaults: marks).threadIDs, [thread.id], "the mark survives a relaunch")

        vm.openThread(thread, in: host.workspace, jump: ThreadHistoryJump())
        await vm.loadLifecycle(threads: [thread], client: host.client)
        XCTAssertFalse(ThreadRowTrailing.isUnread(row(thread, vm)))

        await perform(.markUnread, on: thread, vm, host)
        try await host.client.markThreadRead(threadID: thread.id, visitedAt: nil)
        await vm.loadLifecycle(threads: [thread], client: host.client)
        XCTAssertFalse(ThreadRowTrailing.isUnread(row(thread, vm)))
        XCTAssertTrue(ThreadManualUnreadMarks(defaults: marks).threadIDs.isEmpty)
    }

    func testIS04_AMarkOnlyOnThisPhoneIsReadWithoutTheHost() async throws {
        let host = try await makeHost()
        let vm = F.viewModel()
        await host.emit(["type": "cards_changed", "cards": [
            card("far", ["latestRunCompletedAt": "2026-12-22T09:59:00Z", "machine": ["nodeId": "node-peer", "name": "Peer"]]),
        ]])
        let thread = try await host.thread("node-peer::far")
        // This host does not forward mark_read.
        await host.emit(["type": "host_status", "subId": "s", "remoteThreadCommands": true])
        await vm.loadLifecycle(threads: [thread], client: host.client)
        await perform(.markUnread, on: thread, vm, host)
        XCTAssertTrue(ThreadRowTrailing.isUnread(row(thread, vm)))
        await perform(.markRead, on: thread, vm, host)
        XCTAssertNil(vm.alert)
        XCTAssertFalse(ThreadRowTrailing.isUnread(row(thread, vm)))
        XCTAssertTrue(host.calls.params("mark_read").isEmpty)
    }

    // MARK: PL-06 terminals

    func testPL06_TerminalsShowNeedsYouAndRunningFromTheProgramsOwnReport() async throws {
        let host = try await makeHost()
        await host.emit(["type": "cards_changed", "cards": [card("thr")]])
        host.calls.answer("terminal_list", ["terminals": [
            ["terminalId": "t1", "threadId": "thr", "cwd": "/dev/goat", "title": "zsh", "cols": 80, "rows": 24, "live": true],
        ]])
        let vm = F.viewModel()
        func report(_ state: [String: Any]?, live: Bool = true) async throws -> TerminalSessionItem {
            var frame: [String: Any] = ["type": "terminal_status", "subId": "sub", "terminalId": "t1", "live": live,
                                        "status": live ? "running" : "exited"]
            frame["programState"] = state
            await host.emit(frame)
            await vm.loadTerminals(client: host.client)
            return try XCTUnwrap(vm.terminalSessions.first)
        }
        await vm.loadTerminals(client: host.client)
        XCTAssertEqual(ThreadsTerminalsModel.badge(for: try XCTUnwrap(vm.terminalSessions.first)).label, "Ready")

        let blocked = try await report(["state": "blocked", "blockedKind": "permission", "title": "claude", "message": "Allow edit?"])
        XCTAssertEqual(ThreadsTerminalsModel.badge(for: blocked).label, "Needs you")
        XCTAssertEqual(ThreadsTerminalsModel.counts(vm.terminalSessions).needsYou, 1)
        XCTAssertEqual(ThreadsTerminalsModel.headline(for: blocked, threadTitles: ["thr": "Thread thr"]), "claude")
        XCTAssertEqual(ThreadsTerminalsModel.detail(for: blocked), "goat · Allow edit?")

        let working = try await report(["state": "working"])
        XCTAssertEqual(ThreadsTerminalsModel.badge(for: working).label, "Running")
        let cleared = try await report(nil)
        XCTAssertEqual(ThreadsTerminalsModel.badge(for: cleared).label, "Ready", "a status without a report clears the last one")
        let ended = try await report(["state": "blocked"], live: false)
        XCTAssertEqual(ThreadsTerminalsModel.badge(for: ended).label, "Exited")
    }

    // MARK: Renders

    #if canImport(UIKit)
    func testWriteSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let host = try await makeHost()
        func usage(_ tokens: Int, _ amount: Double) -> [String: Any] { ["usedTokens": tokens, "cost": ["amount": amount, "currency": "USD"]] }
        await host.emit(["type": "cards_changed", "cards": [
            card("run", ["title": "Relay reconnect fix", "status": "running", "activeRunId": "r1", "contextUsage": usage(48_200, 1.25)]),
            card("far", ["title": "Android parity pass", "status": "running", "activeRunId": "r2", "contextUsage": usage(9_300, 0.4),
                         "machine": ["nodeId": "node-peer", "name": "Mac mini"]]),
            card("done", ["title": "Release checklist", "latestRunCompletedAt": "2026-12-22T09:59:00Z"]),
        ]])
        await host.workspace.refresh()
        let vm = F.viewModel()
        let store = vm.threadGroups
        defer { store.stopAll() }
        try await loadGroups([group("Build 25", 0, members: [
            ["machineId": Self.nodeID, "threadId": "run", "role": "parent"], ["machineId": "node-peer", "threadId": "far", "role": "child"],
            ["machineId": Self.nodeID, "threadId": "done", "role": "member"],
        ])], store, host)
        let board = try XCTUnwrap(store.allGroups.first)
        let preview = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, fleetUI: FleetUIStore(defaults: defaults()))
        await preview.refresh()
        for (language, scheme) in [("en", ColorScheme.light), ("ko", ColorScheme.dark)] {
            GoatL10n.setActiveLocale(Locale(identifier: language))
            func write(_ name: String, _ view: some View) async throws {
                let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
                window.rootViewController = UIHostingController(rootView: view
                    .environment(\.goatPalette, .resolved(for: scheme)).environment(\.colorScheme, scheme)
                    .environment(\.locale, Locale(identifier: language)))
                window.makeKeyAndVisible()
                // discipline-allow: test-fixed-sleep layout settles before an opt-in render; no child process or deadline
                try? await Task.sleep(for: .milliseconds(900))
                let png = UIGraphicsImageRenderer(size: window.bounds.size).pngData { window.layer.render(in: $0.cgContext) }
                func hasFocus(_ view: UIView) -> Bool { view.isFirstResponder || view.subviews.contains(where: hasFocus) }
                XCTAssertFalse(hasFocus(window), "\(name) must not open the keyboard by itself")
                window.isHidden = true
                try png.write(to: directory.appendingPathComponent("\(name)-\(language).png"))
            }
            try await write("board", ThreadGroupBoardSheet(viewModel: vm, workspace: host.workspace, group: board, threads: [],
                                                           refresh: {}, onClose: {}))
            for (name, query) in [("inbox", ""), ("inbox-no-match", "zzz")] {
                let inbox = InboxViewModel()
                inbox.searchQuery = query
                try await write(name, InboxTabView(workspace: preview, viewModel: inbox))
            }
        }
        GoatL10n.setActiveLocale(Locale(identifier: "en"))
    }
    #endif
}
