import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

/// Build 22 lane B: thread groups and live attention mounting, the first group, moving a thread under a parent,
/// Arrange threads and New thread on branch.
@MainActor
final class Build22ThreadListGroupsTests: XCTestCase {
    nonisolated static let envID = "env-b22-hub"
    nonisolated static let nodeID = "node-b22-hub"
    /// A second paired computer, connected only where a test asks for it.
    nonisolated static let secondEnvID = "env-a22-second"
    nonisolated static let secondNodeID = "node-a22-second"
    private typealias F = ThreadListFixtures

    // MARK: Support

    final class OrchestrationBox: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [(method: String, params: [String: Any])] = []
        var calls: [(method: String, params: [String: Any])] { lock.withLock { stored } }
        func append(_ method: String, _ params: [String: Any]) { lock.withLock { stored.append((method, params)) } }
        func inputs(op: String) -> [[String: Any]] {
            calls.compactMap { call in
                guard call.method == "orchestration_change", let request = call.params["request"] as? [String: Any],
                      request["op"] as? String == op else { return nil }
                return request["input"] as? [String: Any]
            }
        }
    }

    func makeConnectedClient(
        second: Bool = false
    ) async throws -> (client: LiveGoatCoreClient, fake: FakeNativeClientBridge, socketID: String, box: OrchestrationBox) {
        let fake = FakeNativeClientBridge()
        let machines = [(Self.envID, Self.nodeID, "Studio Hub")] + (second ? [(Self.secondEnvID, Self.secondNodeID, "Second Mac")] : [])
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines(machines.enumerated().map { index, machine in
            PersistedPairedMachineRecord(
                environmentID: machine.0, nodeID: machine.1, displayName: machine.2,
                remoteNoisePubB64: Data(repeating: UInt8(0x55 + index), count: 32).base64EncodedString(),
                relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            )
        })
        let client = LiveGoatCoreClient(bridge: fake, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        for (environmentID, nodeID, name) in machines {
            let socketID = Self.socketID(fake, nodeID: nodeID, environmentID: environmentID)
            fake.triggerWake(with: NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: environmentID, socketID: socketID, state: "connected", detail: nil)],
                hasMore: false
            ))
            await client.waitForDrainIdle()
            fake.emitInboundFrame(environmentID: environmentID, socketID: socketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "host": ["id": nodeID, "name": name],
                "scopes": ["orchestration:read", "orchestration:operate", "diagnostics:read", "settings:write"],
            ]))
            await client.waitForDrainIdle()
        }
        let socketID = Self.socketID(fake, nodeID: Self.nodeID, environmentID: Self.envID)
        let box = OrchestrationBox()
        fake.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            box.append(method, params)
            guard method == "orchestration_change", let request = params["request"] as? [String: Any],
                  let input = request["input"] as? [String: Any] else { return (true, "{}", nil) }
            return (true, LiveGoatCoreClientProjections.encodeJSON(["threadGroup": [
                "groupId": input["groupId"] as? String ?? "tg_new", "title": input["title"] as? String ?? "Release",
                "ownerMachine": Self.nodeID, "members": [], "createdBy": "person", "rollbackOnEmpty": false,
                "position": 0, "revision": 1, "createdAt": "2026-12-22T00:00:00Z", "updatedAt": "2026-12-22T00:00:00Z",
            ]]), nil)
        }
        return (client, fake, socketID, box)
    }

    static func socketID(_ fake: FakeNativeClientBridge, nodeID: String, environmentID: String) -> String {
        fake.openedSockets.first(where: { $0.nodeID == nodeID })?.socketID ?? "sock-\(environmentID)"
    }

    static func sentFrames(_ fake: FakeNativeClientBridge, type: String) -> [[String: Any]] {
        fake.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .filter { $0["type"] as? String == type }
    }

    func isolatedWorkspace(_ client: any GoatCoreClientProtocol) -> WorkspaceViewModel {
        let suite = "b22-fleet-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        return WorkspaceViewModel(client: client, identity: .preview, fleetUI: FleetUIStore(defaults: defaults))
    }

    /// Hosts a view in a real window so SwiftUI runs its tasks, and polls until `condition` holds (bounded).
    func host(_ view: some View, until condition: @MainActor () -> Bool) async -> Bool {
        #if canImport(AppKit)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 390, height: 844), styleMask: [.borderless],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: view)
        window.orderFrontRegardless()
        defer { window.contentView = nil; window.close() }
        #else
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = UIHostingController(rootView: view)
        window.isHidden = false
        defer { window.isHidden = true; window.rootViewController = nil }
        #endif
        for _ in 0..<150 {
            if condition() { return true }
            #if canImport(AppKit)
            window.contentView?.layoutSubtreeIfNeeded()
            #endif
            // discipline-allow: test-fixed-sleep bounded poll that lets SwiftUI run; the condition is checked every round
            try? await Task.sleep(for: .milliseconds(20))
        }
        return condition()
    }

    // MARK: I-1 mounting

    /// No group exists yet: the tab must still subscribe, or the first group (made here or on a computer) never shows.
    func testThreadsTabSubscribesToGroupsAndAttentionWithNoThreadsAndNoGroups() async throws {
        let (client, fake, _, _) = try await makeConnectedClient()
        let workspace = isolatedWorkspace(client)
        await workspace.refresh()
        XCTAssertEqual(workspace.loadPhase, .loaded)
        XCTAssertTrue(workspace.machines.contains { $0.id == Self.envID && $0.status.countsAsOnline })
        let viewModel = F.viewModel()
        let subscribed = await host(ThreadsTabView(workspace: workspace, viewModel: viewModel)) {
            !Self.sentFrames(fake, type: "subscribe_thread_groups").isEmpty
                && !Self.sentFrames(fake, type: "subscribe_attention").isEmpty
        }
        XCTAssertTrue(subscribed, "The Threads tab never subscribed to thread groups and attention")
        viewModel.groupsAndAttention.stopAll()
    }

    /// The host keeps `machineId` as sent, and the phone's environment ID is not a machine ID other clients know.
    func testDirectThreadJoinsAGroupWithoutThePhonesEnvironmentID() async throws {
        let (client, _, _, box) = try await makeConnectedClient()
        let store = F.viewModel().groupsAndAttention
        let direct = F.thread(HostScopedThreadID.format(environmentID: Self.envID, threadID: "thr-1"), machine: Self.envID)
        _ = await store.createManualGroup(title: "Release", threads: [direct], environmentID: Self.envID, client: client)
        let members = try XCTUnwrap(box.inputs(op: "create_group").first?["members"] as? [[String: Any]])
        XCTAssertEqual(members.count, 1)
        XCTAssertEqual(members[0]["threadId"] as? String, "thr-1")
        XCTAssertNil(members[0]["machineId"], "The host fills in its own machine ID")
    }

    // MARK: I-27 destinations

    func testWorkspaceDefaultsSupplyNewThreadOnBranchOnceADraftCanOpen() {
        let workspace = isolatedWorkspace(PreviewGoatCoreClient())
        XCTAssertNil(ThreadsTabDestinations.workspaceDefaults(workspace).newThreadOnBranch, "no screen draws a draft yet")
        workspace.navigator.registry.register(.thread) { _ in Text("Draft") }
        XCTAssertNotNil(ThreadsTabDestinations.workspaceDefaults(workspace).newThreadOnBranch)
    }

    // MARK: I-1 first group and subscriptions

    private func waitFor(_ condition: @MainActor () -> Bool) async -> Bool {
        for _ in 0..<2_000 {
            if condition() { return true }
            await Task.yield()
        }
        return condition()
    }

    private func emit(_ fake: FakeNativeClientBridge, _ socketID: String, _ frame: [String: Any]) {
        fake.emitInboundFrame(environmentID: Self.envID, socketID: socketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame))
    }

    /// Answers the group subscription the way the host does, with an empty first snapshot by default.
    private func answerGroups(_ store: ThreadsGroupsAndAttentionStore, _ fake: FakeNativeClientBridge, _ socketID: String,
                              groups: [[String: Any]] = []) async throws {
        let subID = try XCTUnwrap(Self.sentFrames(fake, type: "subscribe_thread_groups").last?["subId"] as? String)
        emit(fake, socketID, ["type": "thread_groups", "subId": subID, "groups": groups])
        let answered = await waitFor { store.groupsSupportedByEnvironment[Self.envID] == true }
        XCTAssertTrue(answered)
    }

    func testTheFirstGroupCanBeMadeBeforeAnyGroupExists() async throws {
        let (client, fake, socketID, box) = try await makeConnectedClient()
        let viewModel = F.viewModel()
        let store = viewModel.groupsAndAttention
        viewModel.syncThreadGroupsAndAttention(client: client, connectedMachineIDs: [Self.envID])
        XCTAssertNil(store.creationEnvironmentID(selected: nil), "the machine has not answered yet")
        XCTAssertTrue(viewModel.resolvedThreadGroupSections(threads: [summary("a")]).isEmpty)
        XCTAssertEqual(viewModel.perfProjectOptionsComputeCount, 0, "a redraw without groups works out no projects")
        try await answerGroups(store, fake, socketID)
        emit(fake, socketID, ["type": "error", "reqId": "other-read", "code": "not_available", "message": "no diff"])
        for _ in 0..<50 { await Task.yield() }
        try await answerGroups(store, fake, socketID)
        XCTAssertTrue(store.hasLiveGroups, "another read's error carries no subId and ends nothing")
        XCTAssertTrue(store.allGroups.isEmpty)
        let environmentID = try XCTUnwrap(store.creationEnvironmentID(selected: nil))
        store.promptForNewGroup(environmentID: environmentID, thread: nil)
        XCTAssertEqual(store.groupPrompt, .create(environmentID: Self.envID, thread: nil))
        await store.createGroup(title: "  Release ", with: nil, environmentID: environmentID, client: client)
        XCTAssertEqual(box.inputs(op: "create_group").first?["title"] as? String, "Release")
        XCTAssertEqual(viewModel.resolvedThreadGroupSections(threads: []).map(\.group.title), ["Release"], "an empty group is listed")
        XCTAssertNil(store.creationEnvironmentID(selected: "offline-mac"), "a selected machine that is offline keeps none")
        store.stopAll()
    }

    func testAHostWithoutGroupsHidesCreateAndIsNotAskedAgainOnTheSameSocket() async throws {
        let (client, fake, socketID, _) = try await makeConnectedClient()
        let viewModel = F.viewModel()
        let store = viewModel.groupsAndAttention
        viewModel.syncThreadGroupsAndAttention(client: client, connectedMachineIDs: [Self.envID])
        for type in ["subscribe_thread_groups", "subscribe_attention"] {
            let subID = try XCTUnwrap(Self.sentFrames(fake, type: type).first?["subId"] as? String)
            emit(fake, socketID, ["type": "error", "subId": subID, "code": "not_available", "message": "no"])
        }
        let refused = await waitFor { store.groupsSupportedByEnvironment[Self.envID] == false && store.attentionServedByEnvironment[Self.envID] == false }
        XCTAssertTrue(refused && store.creationEnvironmentID(selected: nil) == nil)
        viewModel.syncThreadGroupsAndAttention(client: client, connectedMachineIDs: [Self.envID])
        XCTAssertEqual(Self.sentFrames(fake, type: "subscribe_thread_groups").count, 1)
        XCTAssertEqual(Self.sentFrames(fake, type: "subscribe_attention").count, 1)
        store.stopAll()
    }

    /// promoteConnectedSocket swaps the socket while the machine still reads as online.
    func testANewSocketSubscribesAgainFromTheAttentionCursor() async throws {
        let (client, fake, socketID, _) = try await makeConnectedClient()
        let viewModel = F.viewModel()
        let store = viewModel.groupsAndAttention
        viewModel.syncThreadGroupsAndAttention(client: client, connectedMachineIDs: [Self.envID])
        let subID = try XCTUnwrap(Self.sentFrames(fake, type: "subscribe_attention").first?["subId"] as? String)
        emit(fake, socketID, ["type": "attention", "subId": subID, "events": [[
            "botId": "b", "botName": "GOAT", "threadId": "thr-1", "eventId": "ev-7", "sequence": 7, "kind": "approval",
            "generation": 1, "occurredAt": "2026-12-22T01:00:00Z",
        ]]])
        let received = await waitFor { store.lastAttentionSequence(for: Self.envID) == 7 }
        XCTAssertTrue(received)

        fake.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.envID, socketID: "sock-second", state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        XCTAssertEqual(client.liveSocketID(environmentID: Self.envID), "sock-second")
        viewModel.syncThreadGroupsAndAttention(client: client, connectedMachineIDs: [Self.envID])
        XCTAssertEqual(Self.sentFrames(fake, type: "subscribe_thread_groups").count, 2)
        let attention = Self.sentFrames(fake, type: "subscribe_attention")
        XCTAssertEqual(attention.count, 2)
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(attention.last?["afterSequence"]), 7)
        store.stopAll()
    }

    // MARK: I-1 attention strip

    private func event(_ id: String, thread: String, seq: UInt64, _ kind: ThreadAttentionKind) -> ThreadAttentionEventRecord {
        ThreadAttentionEventRecord(environmentID: "mac-studio", botID: "b", botName: "GOAT", threadID: thread, eventID: id, sequence: seq, kind: kind)
    }

    func testReplayedHistoryStaysOutOfTheStripUnlessItsThreadStillWaits() {
        let threads = [summary("ask", status: .approval), summary("done", status: .ready), summary("seen", status: .ready),
                       summary("unseen", status: .ready, unread: 1)]
        let events = [
            event("seen", thread: "seen", seq: 11, .finished), event("unseen", thread: "unseen", seq: 10, .finished),
            event("live-new", thread: "live", seq: 9, .finished), event("live-old", thread: "live", seq: 8, .failed),
            event("ask", thread: "ask", seq: 5, .approval), event("answered", thread: "done", seq: 4, .question),
            event("history", thread: "gone", seq: 3, .finished), event("history-ask", thread: "unknown", seq: 2, .question),
        ]
        let shown = ThreadAttentionProjection.visible(
            events: events, replayedIDs: Set(["ask", "answered", "history", "history-ask"].map { "mac-studio::\($0)" }),
            threads: threads
        )
        XCTAssertEqual(shown.map(\.eventID), ["unseen", "live-new", "ask"])
    }

    /// A machine filter or a later page leaves threads out of the drawn list. Their state still decides the strip.
    func testTheStripReadsThreadsTheListLeavesOut() async throws {
        let (client, fake, socketID, _) = try await makeConnectedClient()
        let store = ThreadsGroupsAndAttentionStore()
        XCTAssertTrue(store.namedThreads(workspace: [summary("any", machine: Self.envID)], listed: []).isEmpty, "nothing names a thread yet")
        store.syncSubscriptions(client: client, environmentIDs: [Self.envID])
        let subID = try XCTUnwrap(Self.sentFrames(fake, type: "subscribe_attention").first?["subId"] as? String)
        let kinds = [("s", "sign-in", "sign_in"), ("d", "signed-in", "sign_in"), ("a", "answered", "question"), ("w", "waiting", "approval")]
        emit(fake, socketID, ["type": "attention", "subId": subID, "events": kinds.enumerated().map { index, item in
            ["botId": "b", "botName": "GOAT", "threadId": item.1, "eventId": item.0, "sequence": index + 1, "kind": item.2, "generation": 1,
             "occurredAt": "2026-12-22T00:00:0\(index)Z"]
        }])
        let received = await waitFor { store.attentionEvents.count == 4 }
        XCTAssertTrue(received)
        func thread(_ id: String, _ status: ThreadListStatus) -> ThreadSummary { summary(id, machine: Self.envID, status: status) }
        let workspace = [thread("waiting", .approval), thread("answered", .ready), thread("signed-in", .ready), thread("sign-in", .request), thread("other", .ready)]
        let named = store.namedThreads(workspace: workspace, listed: [thread("page", .ready), thread("answered", .approval)])
        XCTAssertEqual(named.map(\.status), [.approval, .ready, .ready, .request], "the live thread wins, and unnamed ones stay out")
        let shown = ThreadAttentionProjection.visible(events: store.attentionEvents, replayedIDs: store.replayedAttentionEventIDs, threads: named)
        XCTAssertEqual(shown.map(\.eventID), ["w", "s"])
        let opened = store.takeThread(of: shown[0], from: store.namedThreads(workspace: workspace, listed: []))
        XCTAssertEqual(opened?.id, workspace[0].id, "only its event names the thread, and opening it takes the event away")
        XCTAssertEqual(store.attentionEvents.map(\.eventID), ["a", "d", "s"])
        store.stopAll()
    }

    func testDismissingAnEventClearsTheOlderOnesOfItsThread() async throws {
        let (client, fake, socketID, _) = try await makeConnectedClient()
        let store = ThreadsGroupsAndAttentionStore(startedAt: Date(timeIntervalSince1970: 0))
        store.syncSubscriptions(client: client, environmentIDs: [Self.envID])
        let subID = try XCTUnwrap(Self.sentFrames(fake, type: "subscribe_attention").first?["subId"] as? String)
        let events: [[String: Any]] = [("a1", "a", 1), ("b1", "b", 2), ("a2", "a", 3)].map { id, thread, seq in
            ["botId": "b", "botName": "GOAT", "threadId": thread, "eventId": id, "sequence": seq, "kind": "finished",
             "generation": 1, "occurredAt": "2026-12-22T01:00:0\(seq)Z"]
        }
        emit(fake, socketID, ["type": "attention", "subId": subID, "events": events])
        let received = await waitFor { store.attentionEvents.count == 3 }
        XCTAssertTrue(received)
        XCTAssertTrue(store.replayedAttentionEventIDs.isEmpty, "events after the store started are news")
        store.dismissAttention(through: try XCTUnwrap(store.attentionEvents.first { $0.eventID == "a2" }))
        XCTAssertEqual(store.attentionEvents.map(\.eventID), ["b1"])
        store.stopAll()
    }

    /// An open approval from before a short disconnect must come back with the machine: the host has nothing new to send.
    func testEventsReturnWithTheirMachineAndOldHistoryIsMarkedReplayed() async throws {
        let (client, fake, socketID, _) = try await makeConnectedClient()
        let store = ThreadsGroupsAndAttentionStore(startedAt: try XCTUnwrap(ISO8601DateFormatter().date(from: "2026-12-22T01:00:00Z")))
        store.syncSubscriptions(client: client, environmentIDs: [Self.envID])
        let subID = try XCTUnwrap(Self.sentFrames(fake, type: "subscribe_attention").first?["subId"] as? String)
        let events: [[String: Any]] = [("old", 1, "2026-12-22T00:59:59Z"), ("new", 2, "2026-12-22T01:00:01Z")].map { id, seq, at in
            ["botId": "b", "botName": "GOAT", "threadId": "thr-\(id)", "eventId": id, "sequence": seq, "kind": "approval", "generation": 1, "occurredAt": at]
        }
        emit(fake, socketID, ["type": "error", "reqId": "other-read", "code": "not_available", "message": "no diff"])
        emit(fake, socketID, ["type": "attention", "subId": subID, "events": events])
        let received = await waitFor { store.attentionEvents.count == 2 }
        XCTAssertTrue(received)
        XCTAssertEqual(store.replayedAttentionEventIDs, ["\(Self.envID)::old"])
        store.syncSubscriptions(client: client, environmentIDs: [])
        XCTAssertTrue(store.attentionEvents.isEmpty)
        store.syncSubscriptions(client: client, environmentIDs: [Self.envID])
        XCTAssertEqual(store.attentionEvents.map(\.eventID), ["new", "old"])
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(Self.sentFrames(fake, type: "subscribe_attention").last?["afterSequence"]), 2)
        store.stopAll()
    }

    // MARK: Row menu

    private func row(_ thread: ThreadSummary, _ life: ThreadListLifecycle = ThreadListLifecycle(), pinned: Bool = false) -> ThreadListRowModel {
        ThreadListRowModel(thread: thread, lifecycle: life, variant: .card, snoozed: false, pinned: pinned, canMoveUp: true, canMoveDown: true)
    }

    private func context(_ thread: ThreadSummary, locale: Locale = Locale(identifier: "en")) -> ThreadRowActionContext {
        var context = ThreadRowActionContext(row: row(thread), capabilities: F.fullCapabilities, calls: Set(ThreadListCall.allCases))
        context.canSetParent = true
        context.hasDisplayParent = ThreadParentRules.hasDisplayParent(thread)
        context.locale = locale
        return context
    }

    private func summary(_ id: String, machine: String = "mac-studio", organized: ThreadOrganizedParentOverride = .unspecified,
                         parent: String? = nil, sideChatOf: String? = nil, launchedBy: String? = nil, archived: Bool = false,
                         projectID: String = "", status: ThreadListStatus? = nil, unread: Int = 0) -> ThreadSummary {
        ThreadSummary(id: "\(machine)::\(id)", title: "Thread \(id)", projectName: "goat", machineName: machine, previewText: "",
                      runState: .idle, unreadCount: unread, isPinned: false, isArchived: archived, machineID: machine, status: status, projectID: projectID,
                      launchedBy: launchedBy, sideChatOfThreadID: sideChatOf, parentThreadID: parent, organizedParent: organized)
    }

    func testMoveActionsShowForMovableRowsAndTopLevelOnlyUnderAParent() {
        let root = ThreadRowActionResolver.menu(context(summary("a")))
        XCTAssertTrue(root.contains { $0.action == .moveUnderThread && $0.title == "Move under thread…" })
        XCTAssertFalse(root.contains { $0.action == .moveToTopLevel })
        let child = ThreadRowActionResolver.menu(context(summary("b", organized: .parent("a")), locale: Locale(identifier: "ko")))
        XCTAssertEqual(child.first { $0.action == .moveUnderThread }?.title, "다른 스레드 아래로 이동…")
        XCTAssertEqual(child.first { $0.action == .moveToTopLevel }?.title, "최상위로 이동")
        XCTAssertFalse(ThreadParentRules.hasDisplayParent(summary("c", organized: .detached, launchedBy: "agent")))
        XCTAssertTrue(ThreadParentRules.hasDisplayParent(summary("d", launchedBy: "agent")))
        var fixed = context(summary("e"))
        fixed.canSetParent = false
        XCTAssertFalse(ThreadRowActionResolver.menu(fixed).contains { $0.action == .moveUnderThread })
    }

    func testMoveToGroupListsOtherGroupsANewOneAndLeavingTheCurrentOne() throws {
        var grouped = context(summary("a"))
        grouped.groups = [ThreadRowGroupOption(groupID: "g1", title: "Release", isMember: true),
                          ThreadRowGroupOption(groupID: "g2", title: "Later", isMember: false)]
        let leaving = ThreadRowActionResolver.menu(grouped).first { $0.title == "Move to group" }
        XCTAssertFalse(leaving?.children.contains { $0.action == .newGroupWithThread } ?? true, "its own computer keeps no groups")
        XCTAssertFalse(ThreadRowActionResolver.menu(context(summary("a"))).contains { $0.title == "Move to group" })
        grouped.canCreateGroup = true
        let entry = try XCTUnwrap(ThreadRowActionResolver.menu(grouped).first { $0.title == "Move to group" })
        XCTAssertEqual(entry.children.map(\.action), [
            .setGroupMembership(groupID: "g2", included: true), .newGroupWithThread, .setGroupMembership(groupID: "g1", included: false),
        ])
        XCTAssertEqual(entry.children.last?.title, "Remove from Release")
    }

    /// Web runThreadSectionPick: a person-made group gives the thread up, an agent's batch keeps it.
    func testMovingIntoAGroupLeavesThePersonMadeOneOnly() async throws {
        let (client, fake, socketID, box) = try await makeConnectedClient()
        let viewModel = F.viewModel()
        let store = viewModel.groupsAndAttention
        viewModel.syncThreadGroupsAndAttention(client: client, connectedMachineIDs: [Self.envID])
        func wire(_ id: String, by: String, holds: Bool) -> [String: Any] {
            ["groupId": id, "title": id, "ownerMachine": Self.nodeID, "createdBy": by, "rollbackOnEmpty": false, "position": 0, "revision": 1,
             "members": holds ? [["machineId": Self.nodeID, "threadId": "thr-1", "role": "member"]] : [],
             "createdAt": "2026-12-22T00:00:00Z", "updatedAt": "2026-12-22T00:00:00Z"]
        }
        try await answerGroups(store, fake, socketID, groups: [
            wire("mine", by: "person", holds: true), wire("batch", by: "thr-agent", holds: true), wire("next", by: "person", holds: false),
        ])
        let direct = row(summary("thr-1", machine: Self.envID))
        XCTAssertEqual(store.groupOptions(for: direct.thread, client: client).filter(\.isMember).map(\.groupID).sorted(), ["batch", "mine"])
        await viewModel.perform(.setGroupMembership(groupID: "next", included: true), on: direct, client: client,
                                destinations: ThreadsTabDestinations(openMachines: {}), refresh: {})
        let updates = box.inputs(op: "update_group")
        XCTAssertEqual(updates.map { $0["groupId"] as? String }, ["next", "mine"])
        XCTAssertNil((updates.first?["addMembers"] as? [[String: Any]])?.first?["machineId"])
        XCTAssertEqual((updates.last?["removeMembers"] as? [[String: Any]])?.first?["machineId"] as? String, Self.nodeID)
        store.stopAll()
    }

    /// The hub that relays a thread keeps its groups and knows its machine by node ID, even when the phone is paired
    /// with that machine too and lists it under an environment ID of its own.
    func testARelayedThreadUsesItsHubsGroupsAndItsMachinesNodeID() async throws {
        let (client, fake, socketID, box) = try await makeConnectedClient(second: true)
        let store = F.viewModel().groupsAndAttention
        let secondSocket = Self.socketID(fake, nodeID: Self.secondNodeID, environmentID: Self.secondEnvID)
        client.frames.catalog.recordLocalNodeID(Self.secondNodeID, forTransport: Self.secondEnvID) // as its host_status does
        emit(fake, socketID, ["type": "cards_changed", "cards": [
            ["id": "thr-paired", "title": "Paired", "status": "idle", "machine": ["nodeId": Self.secondNodeID, "name": "Second Mac"]],
            ["id": "thr-peer", "title": "Peer", "status": "idle", "machine": ["nodeId": "node-peer", "name": "Peer"]],
        ]])
        await client.waitForDrainIdle()
        store.syncSubscriptions(client: client, environmentIDs: [Self.envID, Self.secondEnvID, "node-peer"])
        let groups: [[String: Any]] = [["groupId": "hub", "title": "Hub", "ownerMachine": Self.nodeID, "createdBy": "person", "members": []]]
        for frame in fake.rawFramesSent.compactMap({ LiveGoatCoreClientProjections.parseJSONObject($0.text) })
        where frame["type"] as? String == "subscribe_thread_groups" {
            for (environmentID, socket, held) in [(Self.envID, socketID, groups), (Self.secondEnvID, secondSocket, [])] {
                fake.emitInboundFrame(environmentID: environmentID, socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON(
                    ["type": "thread_groups", "subId": frame["subId"] as? String ?? "", "groups": held]))
            }
        }
        let answered = await waitFor { [Self.envID, Self.secondEnvID].allSatisfy { store.groupsSupportedByEnvironment[$0] == true } }
        XCTAssertTrue(answered)
        XCTAssertEqual(store.creationEnvironmentID(selected: nil), Self.secondEnvID, "sorted first, and the wrong computer for these threads")
        for (rawID, machineID, nodeID) in [("thr-paired", Self.secondEnvID, Self.secondNodeID), ("thr-peer", "node-peer", "node-peer")] {
            let thread = summary(rawID, machine: machineID)
            XCTAssertEqual(store.groupEnvironmentID(for: thread, client: client), Self.envID)
            XCTAssertEqual(store.groupOptions(for: thread, client: client).map(\.groupID), ["hub"])
            await store.move(thread, intoGroup: "hub", client: client)
            let added = (box.inputs(op: "update_group").last?["addMembers"] as? [[String: Any]])?.first
            XCTAssertEqual(added?["threadId"] as? String, rawID)
            XCTAssertEqual(added?["machineId"] as? String, nodeID)
        }
        XCTAssertEqual(Self.sentFrames(fake, type: "subscribe_attention").count, 2, "a relayed machine has no socket to subscribe on")
        store.stopAll()
    }

    func testAMemberOnAPairedMachineResolvesByItsThreadID() {
        let group = ThreadGroupRecord(groupID: "g", environmentID: Self.envID, ownerMachine: Self.nodeID, members: [
            ThreadGroupMemberRecord(machineID: "node-other", threadID: "only"), ThreadGroupMemberRecord(machineID: "node-other", threadID: "twice"),
        ])
        let threads = [summary("only", machine: "env-other"), summary("twice", machine: "env-other"), summary("twice", machine: "env-third")]
        let section = ThreadGroupResolution.resolveSections(groups: [group], threads: threads).first
        XCTAssertEqual(section?.threads.map(\.id), ["env-other::only"])
        XCTAssertEqual(section?.unresolvedCount, 1)
    }

    /// Rows a filter hides stay out of the group and its counts.
    func testAMachineOrProjectFilterAlsoFiltersTheThreadsOfAGroup() {
        let ids = [(Self.envID, "a", "web"), (Self.secondEnvID, "b", "web"), (Self.envID, "c", "docs")]
        let group = ThreadGroupRecord(groupID: "g", environmentID: Self.envID, ownerMachine: Self.nodeID,
                                      members: ids.map { ThreadGroupMemberRecord(machineID: $0.0, threadID: $0.1) })
        let threads = ids.map { summary($0.1, machine: $0.0, projectID: $0.2, status: $0.1 == "c" ? .request : .approval) }
        func section(machine: String? = nil, project: String? = nil) -> ResolvedThreadGroupSection? {
            ThreadGroupResolution.resolveSections(groups: [group], threads: threads, machineFilter: machine, projectFilter: project).first
        }
        XCTAssertEqual(section()?.threads.map(\.title), ["Thread a", "Thread b", "Thread c"])
        XCTAssertEqual(section(machine: Self.envID)?.threads.map(\.title), ["Thread a", "Thread c"])
        XCTAssertEqual(section(machine: Self.envID)?.needsAttentionCount, 2)
        XCTAssertEqual(section(machine: Self.envID)?.unresolvedCount, 0)
        XCTAssertEqual(section(machine: Self.secondEnvID)?.threads.map(\.title), ["Thread b"])
        XCTAssertNil(section(machine: "env-none"))
        let docs = ThreadProjectRepositoryCatalog.empty.projectOptions(from: [threads[2]]).first?.key
        XCTAssertEqual(section(project: docs)?.threads.map(\.title), ["Thread c"])
    }

    /// Another computer's group can hold a thread this phone reaches directly. It is offered only to leave it.
    func testAThreadCanLeaveAGroupAnotherComputerKeeps() async throws {
        let (client, fake, _, box) = try await makeConnectedClient(second: true)
        let store = F.viewModel().groupsAndAttention
        let secondSocket = Self.socketID(fake, nodeID: Self.secondNodeID, environmentID: Self.secondEnvID)
        fake.emitInboundFrame(environmentID: Self.secondEnvID, socketID: secondSocket, rawJSON: LiveGoatCoreClientProjections.encodeJSON(
            ["type": "cards_changed", "cards": [["id": "thr-own", "title": "Own", "status": "idle"]]]))
        await client.waitForDrainIdle()
        store.syncSubscriptions(client: client, environmentIDs: [Self.envID])
        let subID = try XCTUnwrap(Self.sentFrames(fake, type: "subscribe_thread_groups").last?["subId"] as? String)
        let members = [["machineId": Self.secondNodeID, "threadId": "thr-own", "role": "member"]]
        let groups = [("holds", members), ("other", [])].map { id, members in
            ["groupId": id, "title": id, "ownerMachine": Self.nodeID, "createdBy": "person", "members": members] as [String: Any]
        }
        emit(fake, Self.socketID(fake, nodeID: Self.nodeID, environmentID: Self.envID), ["type": "thread_groups", "subId": subID, "groups": groups])
        let answered = await waitFor { store.allGroups.count == 2 }; XCTAssertTrue(answered)
        let thread = summary("thr-own", machine: Self.secondEnvID)
        XCTAssertEqual(store.groupOptions(for: thread, client: client), [ThreadRowGroupOption(groupID: "holds", title: "holds", isMember: true)])
        let group = try XCTUnwrap(store.allGroups.first { $0.groupID == "holds" })
        await store.setThreadMembership(thread: thread, in: group, included: false, client: client)
        let removed = (box.inputs(op: "update_group").last?["removeMembers"] as? [[String: Any]])?.first
        XCTAssertEqual(removed?["machineId"] as? String, Self.secondNodeID)
        store.stopAll()
    }

    /// The app reaches the live client through the cutover gate, which must pass the socket and the route on.
    func testTheGatedClientSubscribesAndRoutes() async throws {
        let (client, fake, socketID, _) = try await makeConnectedClient()
        let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(accessGroup: nil, backend: InMemoryKeychainBackend(), protectedDataGate: protectedData)
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData))
        let gated = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
        XCTAssertNil(gated.liveSocketID(environmentID: Self.envID), "nothing passes before the cutover")
        _ = await gate.awaitMigration(waitForUnlock: false)
        emit(fake, socketID, ["type": "cards_changed", "cards": [
            ["id": "thr-peer", "title": "Peer", "status": "idle", "machine": ["nodeId": "node-peer", "name": "Peer"]],
        ]])
        await client.waitForDrainIdle()
        XCTAssertEqual(gated.groupRoute(threadID: "node-peer::thr-peer"),
                       ThreadGroupRoute(environmentID: Self.envID, nodeID: "node-peer", machineNodeID: "node-peer"))
        let store = ThreadsGroupsAndAttentionStore()
        store.syncSubscriptions(client: gated, environmentIDs: [Self.envID])
        let types = ["subscribe_thread_groups", "subscribe_attention"]
        let sent = await waitFor { types.allSatisfy { Self.sentFrames(fake, type: $0).count == 1 } }
        XCTAssertTrue(sent)
        store.stopAll()
    }

    // MARK: I-8 parent

    func testPickerOffersOnlyThreadsThatCanHoldTheSource() {
        let source = summary("source")
        let threads = [
            source, summary("free"), summary("child", organized: .parent("source")), summary("grandchild", organized: .parent("child")),
            summary("other-machine", machine: "mbp"), summary("archived", archived: true), summary("side", sideChatOf: "free"),
            summary("subagent", parent: "free"), summary("unloaded-parent", organized: .parent("not-loaded")),
        ]
        let ids = ThreadParentRules.candidates(for: source, in: threads, query: "").map(\.id)
        XCTAssertEqual(ids, ["mac-studio::free", "mac-studio::unloaded-parent"])
        XCTAssertEqual(ThreadParentRules.candidates(for: source, in: threads, query: "FREE").map(\.id), ["mac-studio::free"])
        XCTAssertFalse(ThreadParentRules.candidates(for: summary("child", organized: .parent("free")), in: threads, query: "")
            .contains { $0.id == "mac-studio::free" }, "the current parent is not a move")
    }

    func testMoveUnderAndToTopLevelCallSetThreadParent() async throws {
        let (client, _, _, box) = try await makeConnectedClient()
        let viewModel = F.viewModel()
        let child = summary("child", machine: Self.envID), parent = summary("parent", machine: Self.envID)
        await viewModel.perform(.moveUnderThread, on: row(child), client: client,
                                destinations: ThreadsTabDestinations(openMachines: {}), refresh: {})
        XCTAssertEqual(viewModel.groupsAndAttention.parentPickerThread, child)
        var refreshes = 0
        await viewModel.setThreadParent(child, to: parent, client: client, refresh: { refreshes += 1 })
        await viewModel.perform(.moveToTopLevel, on: row(child), client: client,
                                destinations: ThreadsTabDestinations(openMachines: {}), refresh: { refreshes += 1 })
        let moves = box.calls.filter { $0.method == "set_thread_parent" }.map(\.params)
        XCTAssertEqual(moves.map { $0["threadId"] as? String }, ["child", "child"])
        XCTAssertEqual(moves.first?["parentThreadId"] as? String, "parent")
        XCTAssertTrue(moves.last?["parentThreadId"] is NSNull)
        XCTAssertEqual(refreshes, 2)
        XCTAssertEqual(viewModel.preferences.expandedLaunchGroups[parent.id], true, "the parent unfolds to show the thread")
        XCTAssertNil(viewModel.alert)
        await viewModel.setThreadParent(child, to: nil, client: PreviewGoatCoreClient(), refresh: {})
        XCTAssertEqual(viewModel.alert?.title, "Could not move thread")
    }

    // MARK: I-27 arrange

    private func plan(_ moved: String, _ ordered: [String], _ keys: [String: String?]) -> [PinnedArrangementPlan.Assignment]? {
        PinnedArrangementPlan.assignments(moved: moved, ordered: ordered, keysByID: keys)
    }

    func testArrangingWritesOneKeyBetweenTheNewNeighbours() throws {
        let keys: [String: String?] = ["a": "bm", "b": "cm", "c": "dm"]
        let top = try XCTUnwrap(plan("c", ["c", "a", "b"], keys))
        XCTAssertEqual(top.map(\.threadID), ["c"])
        XCTAssertLessThan(top[0].orderKey, "bm")
        let middle = try XCTUnwrap(plan("a", ["b", "a", "c"], keys))
        XCTAssertTrue(middle.count == 1 && middle[0].orderKey > "cm" && middle[0].orderKey < "dm")
        XCTAssertNil(plan("a", ["gone", "a"], keys), "the list changed")
        var hidden = keys
        hidden["hidden"] = middle[0].orderKey
        let beside = try XCTUnwrap(plan("a", ["b", "a", "c"], hidden))
        XCTAssertTrue(beside.count == 1 && beside[0].orderKey > middle[0].orderKey && beside[0].orderKey < "dm", "a hidden pin keeps its key")
    }

    func testArrangingUnkeyedPinsSpreadsNewKeysAroundHiddenOnes() throws {
        let spread = LiveGoatCoreClient.generateSpreadPinOrderKeys(count: 4)
        let written = try XCTUnwrap(plan("c", ["a", "c", "b"], ["a": nil, "hidden": spread[1], "b": nil, "c": nil]))
        XCTAssertEqual(written.map(\.threadID), ["a", "c", "b"])
        XCTAssertEqual(written.map(\.orderKey), [spread[0], spread[2], spread[3]])
    }

    func testEachDragSendsOneReorderAndPlanFromKeysJustWritten() async throws {
        let (client, fake, socketID, box) = try await makeConnectedClient()
        emit(fake, socketID, ["type": "cards_changed", "cards": [("p1", "bm"), ("p2", "cm"), ("p3", "dm")].map { id, key in
            ["id": id, "title": id, "status": "idle", "pinnedAt": "2026-12-20T09:00:00Z", "pinOrderKey": key, "updatedAt": "2026-12-20T09:00:00Z"]
        }])
        await client.waitForDrainIdle()
        let threads = try await client.loadWorkspaceSnapshot().threads
        let lifecycle = try await client.loadThreadListLifecycle(threadIDs: threads.map(\.id))
        let model = ArrangeThreadsModel()
        func pinned() -> [ThreadSummary] { model.pinned(threads: threads, lifecycle: lifecycle, now: F.now) }
        func shown() -> [String] { pinned().map(\.title) }
        XCTAssertEqual(shown(), ["p1", "p2", "p3"])
        XCTAssertTrue(pinned().allSatisfy { ArrangeThreadsModel.canMove($0, lifecycle: lifecycle) })
        await model.move(pinned(), from: IndexSet(integer: 2), to: 0, client: client, refresh: {})
        XCTAssertEqual(shown(), ["p3", "p1", "p2"], "held until the host reports it")
        await model.move(pinned(), from: IndexSet(integer: 2), to: 1, client: client, refresh: {})
        XCTAssertEqual(shown(), ["p3", "p2", "p1"])
        let reorders = box.calls.filter { $0.method == "reorder_pinned_thread" }.map(\.params)
        XCTAssertEqual(reorders.map { $0["threadId"] as? String }, ["p3", "p2"])
        let first = try XCTUnwrap(reorders.first?["orderKey"] as? String), second = try XCTUnwrap(reorders.last?["orderKey"] as? String)
        XCTAssertTrue(first < second && second < "bm", "the second drag lands after the key the first one wrote")
        let cached = "env-asleep::p9" // drawn from the last launch, so the phone has no key for it
        let ids = threads.map(\.id).sorted(), asleep = ThreadSummary(id: cached, title: "p9", projectName: "", machineName: "", previewText: "", runState: .idle, unreadCount: 0, isPinned: true)
        XCTAssertEqual(ArrangeThreadsModel.cachedPins(threads + [asleep], client: client), [cached])
        let written = try await client.arrangePinnedThread(threadID: ids[2], orderedThreadIDs: [ids[0], cached, ids[2], ids[1]], knownKeys: [:])
        XCTAssertEqual(Array(written.keys), [ids[2]], "a computer that has sent nothing does not block the others")
        let gone = try? await client.arrangePinnedThread(threadID: ids[2], orderedThreadIDs: ["\(Self.envID)::gone", ids[2]], knownKeys: [:])
        XCTAssertNil(gone, "a thread its live computer no longer pins does")
        model.hostOrderChanged()
        XCTAssertEqual(shown(), ["p1", "p2", "p3"], "then the host's order wins")
        XCTAssertTrue(model.writtenKeys.isEmpty)

        await model.move(pinned(), from: IndexSet(integer: 2), to: 0, client: PreviewGoatCoreClient(), refresh: {})
        XCTAssertNotNil(model.errorMessage)
        XCTAssertEqual(shown(), ["p1", "p2", "p3"], "a failed move goes back")
    }

    func testTheOpenSheetReadsAThreadSnoozedElsewhere() async throws {
        let client = PreviewGoatCoreClient()
        let workspace = isolatedWorkspace(client)
        await workspace.refresh()
        let thread = try XCTUnwrap(workspace.threads.first)
        let model = ArrangeThreadsModel(), until = Date(timeIntervalSince1970: 4_000_000_000)
        var isSnoozed = false
        let sheet = ArrangeThreadsSheetView(viewModel: F.viewModel(), workspace: workspace, refresh: {}, onClose: {}, model: model)
        let seen = await host(sheet) {
            if model.lifecycle != nil && !isSnoozed {
                isSnoozed = true
                Task {
                    try? await client.snoozeThread(threadID: thread.id, until: until)
                    NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
                }
            }
            return model.lifecycle?.lifecycle(for: thread.id).snoozedUntil == until
        }
        XCTAssertTrue(seen)
    }

    func testRequestsDuringAReadShareOneMoreRead() async {
        let model = ArrangeThreadsModel(), client = PreviewGoatCoreClient()
        var reads = 0
        func load() async { await model.loadLifecycle(threads: { reads += 1; return [] }, client: client, fallback: .empty) }
        for request in (0..<3).map({ _ in Task { await load() } }) { await request.value }
        XCTAssertEqual(reads, 2)
    }

    func testTheTabSuppliesArrangeThreadsAndOpensTheSheet() {
        let viewModel = F.viewModel()
        let workspace = isolatedWorkspace(PreviewGoatCoreClient())
        XCTAssertNil(ThreadsTabDestinations.workspaceDefaults(workspace).arrangeThreads)
        ThreadsTabDestinations.workspaceDefaults(workspace, viewModel: viewModel).arrangeThreads?()
        XCTAssertTrue(viewModel.groupsAndAttention.isArrangePresented)
    }

    // MARK: I-27 new thread on branch

    private func branchClient(_ refs: [NewTaskBranchRef]) -> PreviewGoatCoreClient {
        let client = PreviewGoatCoreClient()
        client.newTask.lock.withLock { client.newTask.branchesByCwd["/repo"] = refs }
        return client
    }

    func testBranchDraftStartsWhereTheBranchIsCheckedOut() async throws {
        let client = branchClient([
            NewTaskBranchRef(name: "main", current: true), NewTaskBranchRef(name: "feature", worktreePath: "/worktrees/feature"),
            NewTaskBranchRef(name: "feature-2"),
        ])
        func workspace(_ name: String) async throws -> NewTaskWorkspaceSelection {
            try await ThreadBranchDraft.workspace(branch: name, folder: "/repo", environmentID: "mac-studio", client: client)
        }
        let main = try await workspace("main")
        XCTAssertTrue(main.mode == .local && main.worktreePath == nil && main.branch?.name == "main")
        let feature = try await workspace("feature")
        XCTAssertTrue(feature.mode == .local && feature.worktreePath == "/worktrees/feature")
        let elsewhere = try await workspace("feature-2")
        XCTAssertTrue(elsewhere.mode == .worktree && elsewhere.branch?.name == "feature-2" && elsewhere.worktreePath == nil)
        do {
            _ = try await workspace("gone")
            XCTFail("a deleted branch opens nothing")
        } catch {
            XCTAssertEqual(error.localizedDescription, "The branch “gone” is no longer in this project.")
        }
        XCTAssertTrue(client.newTask.lock.withLock { client.newTask.switchedRefs.isEmpty }, "the project folder keeps its branch")
    }

    func testNewThreadOnBranchOpensADraftOnThatBranch() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("b22-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let drafts = NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let client = branchClient([NewTaskBranchRef(name: "feature", worktreePath: "/worktrees/feature")])
        let workspace = isolatedWorkspace(client)
        NewTaskDestinations.register(into: workspace.navigator.registry, workspace: workspace, store: drafts)
        let thread = ThreadSummary(id: "thr", title: "T", projectName: "goat", machineName: "mac-studio", previewText: "", runState: .idle,
                                   unreadCount: 0, isPinned: false, machineID: "mac-studio", projectID: "project-1", projectWorkspaceRoot: "/repo")
        let viewModel = F.viewModel()
        let destinations = ThreadsTabDestinations.workspaceDefaults(workspace, viewModel: viewModel, draftStore: drafts)
        let context = viewModel.rowActionContext(for: row(thread, ThreadListLifecycle(branch: "feature")), destinations: destinations, client: client)
        XCTAssertTrue(ThreadRowActionResolver.menu(context).contains { $0.action == .newThreadOnBranch })

        await viewModel.perform(.newThreadOnBranch, on: row(thread, ThreadListLifecycle(branch: "feature")), client: client,
                                destinations: destinations, refresh: {})
        XCTAssertNil(viewModel.alert)
        guard case .thread(.draft(let draft))? = workspace.navigator.path.last else { return XCTFail("no draft opened") }
        let record = try XCTUnwrap(drafts.record(NewTaskFlowStore.draftID(for: draft)))
        XCTAssertEqual(record.environmentId, "mac-studio")
        XCTAssertEqual(record.projectId, "project-1")
        XCTAssertEqual(record.workspace.branch?.name, "feature")
        XCTAssertEqual(record.workspace.worktreePath, "/worktrees/feature")

        await viewModel.perform(.newThreadOnBranch, on: row(thread, ThreadListLifecycle(branch: "gone")), client: client,
                                destinations: destinations, refresh: {})
        XCTAssertEqual(viewModel.alert?.title, "Could not start a thread on this branch")
        XCTAssertEqual(drafts.records.count, 1, "a failed start leaves no draft behind")
    }

    // MARK: Renders

    #if !canImport(AppKit)
    /// Opt-in PNGs (GOAT_SNAPSHOT_DIR=<dir>): the tab with no groups, with groups and attention, and both sheets.
    func testWriteOrganizeSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let (client, fake, socketID, _) = try await makeConnectedClient()
        let cards: [[String: Any]] = [("p1", "Release checklist", "bm"), ("p2", "Relay reconnect fix", "cm"), ("p3", "Docs pass", "dm")].map { id, title, key in
            ["id": id, "title": title, "status": "idle", "pinnedAt": "2026-12-20T09:00:00Z", "pinOrderKey": key, "updatedAt": "2026-12-20T09:00:00Z"]
        } + [("t1", "Thread groups on the phone"), ("t2", "Branch picker polish")].map { id, title in
            ["id": id, "title": title, "status": "idle", "updatedAt": "2026-12-20T08:00:00Z", "workspace": ["root": "/repo", "branch": "main"]]
        }
        emit(fake, socketID, ["type": "cards_changed", "cards": cards])
        await client.waitForDrainIdle()
        let workspace = isolatedWorkspace(client)
        await workspace.refresh()
        let viewModel = F.viewModel()
        let store = viewModel.groupsAndAttention
        await viewModel.loadLifecycle(threads: workspace.threads, client: client)
        viewModel.syncThreadGroupsAndAttention(client: client, connectedMachineIDs: [Self.envID])
        try await answerGroups(store, fake, socketID)
        let source = try XCTUnwrap(workspace.threads.first { $0.title == "Branch picker polish" })
        func write(_ name: String, _ view: some View) async throws {
            for (language, scheme) in [("en", ColorScheme.light), ("ko", ColorScheme.dark)] {
                GoatL10n.setActiveLocale(Locale(identifier: language))
                let palette = GoatColorPalette.resolved(for: scheme)
                let data = await render(view.environment(\.goatPalette, palette).environment(\.colorScheme, scheme)
                    .environment(\.locale, Locale(identifier: language)).environment(\.scenePhase, .active))
                try XCTUnwrap(data).write(to: directory.appendingPathComponent("\(name)-\(language)-\(scheme == .dark ? "dark" : "light").png"))
            }
            GoatL10n.setActiveLocale(Locale(identifier: "en"))
        }
        try await write("tab-first-group", ThreadsTabView(workspace: workspace, viewModel: viewModel))
        try await answerGroups(store, fake, socketID, groups: [["groupId": "g", "title": "Build 22", "ownerMachine": Self.nodeID, "createdBy": "person",
            "rollbackOnEmpty": false, "position": 0, "revision": 1, "createdAt": "2026-12-22T00:00:00Z", "updatedAt": "2026-12-22T00:00:00Z",
            "members": [["machineId": Self.nodeID, "threadId": "t1", "role": "member"], ["machineId": Self.nodeID, "threadId": "p2", "role": "member"]]]])
        let subID = try XCTUnwrap(Self.sentFrames(fake, type: "subscribe_attention").last?["subId"] as? String)
        emit(fake, socketID, ["type": "attention", "subId": subID, "events": [["botId": "b", "botName": "GOAT", "threadId": "bot-1", "eventId": "e", "sequence": 1,
            "kind": "approval", "generation": 1, "occurredAt": "2099-01-01T00:00:00Z"]]])
        let ready = await waitFor { !store.attentionEvents.isEmpty && !store.allGroups.isEmpty }
        XCTAssertTrue(ready)
        try await write("tab-groups", ThreadsTabView(workspace: workspace, viewModel: viewModel))
        try await write("arrange", ArrangeThreadsSheetView(viewModel: viewModel, workspace: workspace, refresh: {}, onClose: {}))
        try await write("move-under", ThreadParentPickerSheet(source: source, threads: workspace.threads, onClose: {}, onPick: { _ in }))
        store.stopAll()
    }

    private func render(_ view: some View) async -> Data? {
        let size = CGSize(width: 390, height: 844)
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.rootViewController = UIHostingController(rootView: view)
        window.makeKeyAndVisible()
        defer { window.isHidden = true; window.rootViewController = nil }
        // discipline-allow: test-fixed-sleep layout settles before an opt-in render; no child process or deadline
        try? await Task.sleep(for: .milliseconds(900))
        // A hostless test window has no scene, so drawHierarchy would be black.
        return UIGraphicsImageRenderer(size: size).pngData { window.layer.render(in: $0.cgContext) }
    }
    #endif
}
