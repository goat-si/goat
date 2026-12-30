import Foundation
import SwiftUI
import XCTest
import os
@testable import GoatMobileiOSCore

/// Build 24 lane 7: Edit, Fork and < 1 / 2 > on a user message, as the web has them (#6159).
@MainActor
final class Build24ConversationBranchingTests: XCTestCase {
    private static let en = Locale(identifier: "en_US")
    private nonisolated static let hash = String(repeating: "a", count: 64)
    private nonisolated static let freshHash = String(repeating: "b", count: 64)

    private typealias Reply = (ok: Bool, resultJSON: String?, error: String?)

    private final class Box<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: T
        init(_ value: T) { stored = value }
        var value: T { lock.withLock { stored } }
        func set(_ value: T) { lock.withLock { stored = value } }
    }

    private struct Host {
        let client: LiveGoatCoreClient
        let bridge: FakeNativeClientBridge
        let socket: String

        func attach() async {
            bridge.triggerWake(with: NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: "env-1", socketID: socket, state: "connected", detail: nil)], hasMore: false
            ))
            await client.waitForDrainIdle()
            bridge.emitInboundFrame(environmentID: "env-1", socketID: socket, rawJSON: Build24ConversationBranchingTests.json([
                "type": "phone_hello", "environmentId": "env-1", "nodeId": "node-1", "label": "env-1",
                "platform": "darwin", "scopes": ["orchestration:read", "orchestration:operate"],
            ]))
        }

        func frames(_ type: String) -> [[String: Any]] {
            bridge.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }.filter { $0["type"] as? String == type }
        }

        var branchingSubscriptions: [String] {
            frames("subscribe_host_status").compactMap { $0["subId"] as? String }.filter { $0.hasPrefix("sub-branching") }
        }

        func sendStatus(_ flags: [String: Bool], to subID: String) {
            var frame: [String: Any] = ["type": "host_status", "subId": subID]
            for (flag, isOn) in flags { frame[flag] = isOn }
            bridge.emitInboundFrame(environmentID: "env-1", socketID: socket, rawJSON: Build24ConversationBranchingTests.json(frame))
        }

        func calls(_ method: String) -> [[String: Any]] {
            bridge.recordedRPCs.filter { $0.method == method }.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) }
        }
    }

    private func makeHost(attached: Bool = true) async throws -> Host {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-1", nodeID: "node-1", displayName: "env-1",
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        if attached { _ = try await client.loadWorkspaceSnapshot() }
        let host = Host(client: client, bridge: bridge, socket: bridge.openedSockets.first?.socketID ?? "sock-env-1")
        if attached { await host.attach() }
        return host
    }

    private func serve(_ host: Host, lines: @escaping @Sendable () -> [[String: Any]],
                       other: (@Sendable (String, [String: Any]) -> Reply?)? = nil) {
        host.bridge.rpcResponder = { method, params in
            if let reply = other?(method, LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:]) { return reply }
            guard method == "read_page" else { return (true, "{}", nil) }
            return (true, Self.json(["type": "page", "threadId": "thr-1", "lines": lines(), "hasMore": false]), nil)
        }
    }

    private func openThread(_ host: Host, id: String = "env-1::thr-1", drafts: ComposerDraftStore? = nil) async -> ThreadDetailViewModel {
        let vm = ThreadDetailViewModel(threadID: id, machineID: "env-1", client: host.client, draftStore: drafts)
        await vm.load()
        await vm.refreshBranchProjection()
        return vm
    }

    /// Runs the watch the thread screen runs, answers its subscription and waits for the answer to arrive.
    private func watch(_ vm: ThreadDetailViewModel, on host: Host, flags: [String: Bool]) async throws -> Task<Void, Never> {
        let task = Task { await vm.refreshBranchSupport(keepsWatching: true, retryAfter: .milliseconds(5)) }
        let isAsked = await waitUntilPolled("host status subscription") { !host.branchingSubscriptions.isEmpty }
        XCTAssertTrue(isAsked)
        host.sendStatus(flags, to: try XCTUnwrap(host.branchingSubscriptions.last))
        let wanted = ThreadBranchHostSupport(hostStatus: flags)
        await waitUntilPolled("host flags") {
            vm.branchState.hostSupportsBranching == wanted.ownThreads && vm.branchState.hostRestoresFiles == wanted.phoneFileRestore
        }
        return task
    }

    private nonisolated static func json(_ value: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(value) }

    private nonisolated static func at(_ seq: Int) -> String { "2026-12-22T00:\(String(format: "%02d", seq % 60)):00Z" }

    /// A turn as the host logs it for an idle thread: accepted with mode "steer" and startsRun, then delivered as a turn.
    private nonisolated static func turn(_ seq: Int, run: String, input: String, text: String) -> [[String: Any]] {
        [
            accepted(seq, input, text: text, startsRun: true),
            ["seq": seq + 1, "at": at(seq), "type": "run.started", "runId": run, "inputIds": [input]],
            ["seq": seq + 2, "at": at(seq), "type": "input.delivered", "inputId": input, "runId": run, "as": "turn", "outcome": "accepted"],
            ["seq": seq + 3, "at": at(seq), "type": "item.completed", "runId": run,
             "item": ["id": "reply-\(run)", "type": "assistant_message", "text": "Reply \(run)", "status": "completed"]],
            ["seq": seq + 4, "at": at(seq), "type": "run.finished", "runId": run, "outcome": "completed"],
        ]
    }

    private nonisolated static func accepted(_ seq: Int, _ input: String, text: String, startsRun: Bool = false) -> [String: Any] {
        var line: [String: Any] = ["seq": seq, "at": at(seq), "type": "input.accepted", "inputId": input, "from": ["kind": "user"],
                                   "createdBy": "user", "text": text, "mode": "steer"]
        if startsRun { line["startsRun"] = true }
        return line
    }

    private nonisolated static var created: [String: Any] { ["seq": 1, "at": at(1), "type": "thread.created"] }

    private nonisolated static var twoTurns: [[String: Any]] {
        [created] + turn(2, run: "run_1", input: "in_1", text: "Build X") + turn(7, run: "run_2", input: "in_2", text: "Use SQLite")
    }

    private func draftStore() -> ComposerDraftStore {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b24-l7-\(UUID().uuidString)")
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        return ComposerDraftStore(fileURL: folder.appendingPathComponent("drafts.json"), scheduler: { _, _ in })
    }

    // MARK: - 1 Fork from a prompt

    func testForkStartsAfterTheRunBeforeThePromptAndKeepsThePromptAsDraft() async throws {
        let host = try await makeHost()
        serve(host, lines: { Self.twoTurns }) { method, _ in
            method == "fork_thread" ? (true, #"{"forkedThread":{"threadId":"thr_fork","title":"Fork"}}"#, nil) : nil
        }
        let drafts = draftStore()
        let vm = await openThread(host, drafts: drafts)
        XCTAssertFalse(vm.canShowBranchControls, "Fork needs no branching flag from the host")
        XCTAssertEqual(vm.messageForkPoint(forMessageID: "in_1"), .firstMessage)
        XCTAssertEqual(vm.messageForkPoint(forMessageID: "in_2"), .afterRun("run_1"))
        XCTAssertNil(vm.messageForkPoint(forMessageID: "reply-run_1"))

        let forked = await vm.forkBeforeMessage(id: "in_2", text: "Use SQLite")
        XCTAssertEqual(forked?.id, "env-1::thr_fork")
        XCTAssertEqual(vm.openedForkedThread?.id, "env-1::thr_fork", "The thread screen opens it")
        let call = try XCTUnwrap(host.calls("fork_thread").first)
        XCTAssertEqual(call["runId"] as? String, "run_1")
        XCTAssertNil(call["worktree"])
        XCTAssertNil(vm.branchState.forkingMessageID)

        let opened = ThreadDetailViewModel(threadID: "env-1::thr_fork", machineID: "env-1", client: host.client, draftStore: drafts)
        opened.restoreDraft()
        XCTAssertEqual(opened.draftText, "Use SQLite", "The prompt waits in the new thread's composer")
    }

    // MARK: - 2 host_status that arrives late

    func testTheWatchAsksAgainWhenNoSocketWasAttachedYet() async throws {
        let host = try await makeHost(attached: false)
        serve(host, lines: { Self.twoTurns })
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        let task = Task { await vm.refreshBranchSupport(keepsWatching: true, retryAfter: .milliseconds(5)) }
        defer { task.cancel() }
        XCTAssertTrue(host.branchingSubscriptions.isEmpty)

        _ = try await host.client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(host.bridge.openedSockets.first?.socketID)
        let attached = Host(client: host.client, bridge: host.bridge, socket: socket)
        await attached.attach()
        await waitUntilPolled("subscription after the socket attached") { !attached.branchingSubscriptions.isEmpty }
        attached.sendStatus(["conversationBranching": true], to: try XCTUnwrap(attached.branchingSubscriptions.last))
        await waitUntilPolled("branch controls") { vm.canShowBranchControls }
    }

    // MARK: - 4 Edit sheet and file restore

    private nonisolated static var turns: [[String: Any]] {
        [["turn": 0, "runId": NSNull(), "status": "ready"], ["turn": 1, "runId": "run_1", "status": "ready"],
         ["turn": 2, "runId": "run_2", "status": "ready"]]
    }

    private nonisolated static func plan(_ hash: String, blocked: String? = nil) -> String {
        var plan: [String: Any] = ["checkpointId": "turn:1", "targetCommit": "c", "created": [["path": "a"]],
                                   "modified": [["path": "b"], ["path": "c"]], "deleted": [], "unifiedDiff": "",
                                   "dirtyConflicts": ["b"], "planHash": hash]
        if let blocked { plan["restoreBlocked"] = ["reason": "sharedWorkspace", "message": blocked] }
        return json(["type": "checkpoint_restore", "threadId": "thr-1", "answer": ["status": "planned", "plan": plan]])
    }

    private nonisolated static let rewound: Reply = (
        true, #"{"branchSwitched":{"threadId":"thr-1","seq":30,"activeHeadRunId":"run_1","executionMode":"native_fork","switched":true}}"#, nil
    )

    private static let restoring = ["conversationBranching": true, "remoteConversationBranching": true, "checkpointRestorePlan": true]

    private func openEdit(flags: [String: Bool], other: @escaping @Sendable (String, [String: Any]) -> Reply?) async throws
        -> (host: Host, vm: ThreadDetailViewModel, task: Task<Void, Never>) {
        let host = try await makeHost()
        serve(host, lines: { Self.twoTurns }) { method, params in
            if let reply = other(method, params) { return reply }
            switch method {
            case "vcs_diff": return (true, Self.json(["diff": ["scope": "turn", "state": "ready", "files": [], "turns": Self.turns]]), nil)
            case "checkpoint_restore": return (true, Self.plan(Self.hash), nil)
            case "rewind_branch": return Self.rewound
            default: return nil
            }
        }
        let vm = await openThread(host)
        let task = try await watch(vm, on: host, flags: flags)
        vm.beginRewindEdit(targetRunID: "run_2", originalText: "Use SQLite")
        vm.branchState.rewindEditedText = "Use MySQL"
        await vm.loadRewindCheckpoint()
        return (host, vm, task)
    }

    func testAnEditWithAKeyIsSentOnlyAfterThePersonAgrees() async throws {
        let (host, vm, task) = try await openEdit(flags: ["conversationBranching": true]) { _, _ in nil }
        defer { task.cancel() }
        let secrets = ComposerSecretState.shared, text = "Use sk-" + ["Ab3De5Gh", "7Jk9Mn2P"].joined()
        vm.branchState.rewindEditedText = text
        let refused = await vm.sendRewindEdit()
        XCTAssertNil(refused)
        XCTAssertEqual(secrets.warning(in: vm.rewindSecretScope), .found)
        XCTAssertTrue(host.calls("rewind_branch").isEmpty)
        XCTAssertEqual(vm.branchState.rewindEditedText, text)
        secrets.approve(text, in: vm.rewindSecretScope)
        let sent = await vm.sendRewindEdit()
        XCTAssertNotNil(sent)
        XCTAssertEqual(host.calls("rewind_branch").count, 1)
    }

    func testRestoringFilesSendsTheTurnAndTheHashOfThePlanThatWasShown() async throws {
        let (host, vm, task) = try await openEdit(flags: Self.restoring) { _, _ in nil }
        defer { task.cancel() }
        XCTAssertEqual(vm.branchState.fileRestore.turn, 1, "The files as run_1 left them")
        XCTAssertFalse(vm.branchState.fileRestore.isOn, "Off until the person asks")
        XCTAssertTrue(host.calls("checkpoint_restore").isEmpty)

        await vm.setRestoresFilesWithRewind(true)
        let asked = try XCTUnwrap(host.calls("checkpoint_restore").first)
        XCTAssertEqual(asked["checkpointId"] as? String, "turn:1")
        XCTAssertEqual(asked["dryRun"] as? Bool, true)
        let plan = try XCTUnwrap(vm.branchState.fileRestore.usablePlan)
        XCTAssertEqual([plan.turn, plan.added, plan.edited, plan.deleted, plan.overwrites], [1, 1, 2, 0, 1])
        XCTAssertEqual(plan.hash, Self.hash)
        XCTAssertEqual(ThreadBranchL10n.plan(plan, Self.en),
                       "Files that change: 3 (1 added, 2 edited, 0 deleted). Edits made outside GOAT are overwritten in 1 of them.")

        let result = await vm.sendRewindEdit()
        XCTAssertNotNil(result)
        let sent = try XCTUnwrap(host.calls("rewind_branch").first)
        XCTAssertEqual(sent["restoreCheckpointTurn"] as? Int, 1)
        XCTAssertEqual(sent["expectedPlanHash"] as? String, Self.hash)
        XCTAssertNil(sent["machine"], "The host's own thread names no machine")
        XCTAssertNil(vm.branchState.pendingRewindRunID)
        XCTAssertEqual(vm.branchState.fileRestore, ThreadBranchFileRestore())
    }

    func testSwitchingItOffAgainLeavesTheFilesOut() async throws {
        let (host, vm, task) = try await openEdit(flags: Self.restoring) { _, _ in nil }
        defer { task.cancel() }
        await vm.setRestoresFilesWithRewind(true)
        await vm.setRestoresFilesWithRewind(false)
        await vm.sendRewindEdit()
        let sent = try XCTUnwrap(host.calls("rewind_branch").first)
        XCTAssertNil(sent["restoreCheckpointTurn"])
        XCTAssertNil(sent["expectedPlanHash"])
    }

    func testARefusedPlanKeepsTheEditAndStillSendsWithoutFiles() async throws {
        let refused = #"{"type":"checkpoint_restore","threadId":"thr-1","answer":{"status":"refused","refusal":{"reason":"busy","message":"Busy"}}}"#
        let refusals: [Reply] = [
            (false, nil, "checkpoint_restore is not available to phones"), (true, refused, nil),
            (true, Self.plan(Self.hash, blocked: "Shared folder"), nil),
        ]
        for refusal in refusals {
            let (host, vm, task) = try await openEdit(flags: Self.restoring) { method, _ in method == "checkpoint_restore" ? refusal : nil }
            defer { task.cancel() }
            await vm.setRestoresFilesWithRewind(true)
            XCTAssertNil(vm.branchState.fileRestore.usablePlan)
            XCTAssertFalse(vm.canSendRewindEdit)
            let blocked = await vm.sendRewindEdit()
            XCTAssertNil(blocked)
            XCTAssertTrue(host.calls("rewind_branch").isEmpty)
            XCTAssertEqual(vm.branchState.rewindEditedText, "Use MySQL")

            await vm.setRestoresFilesWithRewind(false)
            XCTAssertTrue(vm.canSendRewindEdit)
            let sent = await vm.sendRewindEdit()
            XCTAssertNotNil(sent)
        }
    }

    func testARefusedDryRunIsReadAsARefusal() {
        for (reason, isStale) in [("busy", false), ("stalePlan", true)] {
            let answer: [String: Any] = ["status": "refused", "refusal": ["reason": reason, "message": "Not now"]]
            XCTAssertThrowsError(try ThreadBranchRestorePlan(turn: 1, root: ["answer": answer])) { error in
                XCTAssertEqual((error as? ThreadBranchRestoreRefusal)?.message, "Not now")
                XCTAssertEqual((error as? ThreadBranchRestoreRefusal)?.isStale, isStale)
            }
        }
    }

    func testAStalePlanIsMadeAgainAndNothingIsReportedAsSent() async throws {
        let plans = Box(0)
        let (host, vm, task) = try await openEdit(flags: Self.restoring) { method, params in
            switch method {
            case "checkpoint_restore":
                plans.set(plans.value + 1)
                return (true, Self.plan(plans.value == 1 ? Self.hash : Self.freshHash), nil)
            case "rewind_branch" where params["expectedPlanHash"] as? String == Self.hash:
                return (true, #"{"checkpointRestore":{"status":"refused","refusal":{"reason":"stalePlan","message":"changed"}}}"#, nil)
            default: return nil
            }
        }
        defer { task.cancel() }
        await vm.setRestoresFilesWithRewind(true)
        let refused = await vm.sendRewindEdit()
        XCTAssertNil(refused, "A refused restore moved neither the files nor the conversation")
        XCTAssertEqual(vm.branchState.pendingRewindRunID, "run_2")
        XCTAssertEqual(vm.branchState.rewindEditedText, "Use MySQL")
        XCTAssertNotNil(vm.branchState.lastBranchError)
        XCTAssertEqual(vm.branchState.fileRestore.usablePlan?.hash, Self.freshHash)

        let sent = await vm.sendRewindEdit()
        XCTAssertNotNil(sent)
        XCTAssertEqual(host.calls("rewind_branch").last?["expectedPlanHash"] as? String, Self.freshHash)
    }

    // MARK: - 5 Threads a hub relays

    private static let peerThread = "env-1::goat2-remote:peer-9:thr-1"

    func testEachThreadFollowsItsOwnFlag() async throws {
        let host = try await makeHost()
        serve(host, lines: { Self.twoTurns })
        let own = await openThread(host)
        let peer = await openThread(host, id: Self.peerThread)
        XCTAssertEqual(own.branchState.isRelayedThread, false)
        XCTAssertEqual(peer.branchState.isRelayedThread, true)
        let cases: [(flags: [String: Any], routes: Bool, own: Bool, peer: Bool)] = [
            ([:], true, false, false),
            (["conversationBranching": true], true, true, false),
            (["conversationBranching": true, "remoteConversationBranching": false], true, true, false),
            (["conversationBranching": true, "remoteConversationBranching": 1], true, true, false),
            (["conversationBranching": true, "remoteConversationBranching": true], true, true, true),
            (["conversationBranching": true, "remoteConversationBranching": true], false, true, false),
        ]
        for (flags, routes, showsOwn, showsPeer) in cases {
            for vm in [own, peer] { vm.applyBranchSupport(ThreadBranchHostSupport(hostStatus: flags), routesRelayedFrames: routes) }
            XCTAssertEqual(own.canShowBranchControls, showsOwn, "\(flags)")
            XCTAssertEqual(peer.canShowBranchControls, showsPeer, "\(flags) routes=\(routes)")
            XCTAssertEqual(peer.branchEditRunID(forMessageID: "in_2"), showsPeer ? "run_2" : nil)
        }
    }

    func testARelayedFrameNamesItsMachineAndCarriesTheRestore() async throws {
        let host = try await makeHost()
        let fields: [String: Any] = ["targetRunId": "run_2", "restoreCheckpointTurn": 1, "expectedPlanHash": Self.hash]
        let request = try host.client.branchRequest("rewind_branch", threadID: Self.peerThread, fields: fields, carriesMachine: { _ in true })
        XCTAssertEqual(request.environmentID, "env-1", "It goes to the hub")
        let sent = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(request.paramsJSON))
        XCTAssertEqual(sent["threadId"] as? String, "thr-1")
        XCTAssertEqual((sent["machine"] as? [String: Any])?["nodeId"] as? String, "peer-9")
        XCTAssertEqual(sent["restoreCheckpointTurn"] as? Int, 1)
        XCTAssertEqual(sent["expectedPlanHash"] as? String, Self.hash)

        XCTAssertThrowsError(try host.client.branchRequest("rewind_branch", threadID: Self.peerThread, fields: fields, carriesMachine: { _ in false }))
        let own = try host.client.branchRequest("switch_branch", threadID: "env-1::thr-1", fields: ["targetRunId": "run_2"])
        XCTAssertNil(LiveGoatCoreClientProjections.parseJSONObject(own.paramsJSON)?["machine"])
    }

    /// Holds before and after the shared routing table learns the two frames.
    func testARelayedThreadShowsControlsOnlyWhenThisBuildCanSendThem() async throws {
        let host = try await makeHost()
        serve(host, lines: { Self.twoTurns }) { method, _ in method == "rewind_branch" ? Self.rewound : nil }
        let peer = await openThread(host, id: Self.peerThread)
        let task = try await watch(peer, on: host, flags: ["conversationBranching": true, "remoteConversationBranching": true])
        defer { task.cancel() }
        let canRoute = ThreadBranchHostSupport.routesRelayedFrames
        XCTAssertEqual(peer.canShowBranchControls, canRoute)
        peer.beginRewindEdit(targetRunID: "run_2", originalText: "Use SQLite")
        let sent = await peer.sendRewindEdit()
        XCTAssertEqual(sent != nil, canRoute)
        let machines = host.calls("rewind_branch").map { ($0["machine"] as? [String: Any])?["nodeId"] as? String }
        XCTAssertEqual(machines, canRoute ? ["peer-9"] : [])
    }
}
