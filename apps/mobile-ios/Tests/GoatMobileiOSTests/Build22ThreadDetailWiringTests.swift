import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 22 lane A: the thread detail controls that existed without a way to reach them.
/// P0-4 (phone-refused revert), I-3 (branches), I-7 (hold queue), I-9 (context usage and fork), I-21 (browser float).
@MainActor
final class Build22ThreadDetailWiringTests: XCTestCase {
    private static let en = Locale(identifier: "en_US")
    private static let ko = Locale(identifier: "ko_KR")

    private final class RPCLog: @unchecked Sendable {
        private let lock = NSLock()
        private var storage: [(method: String, params: [String: Any])] = []
        func append(_ method: String, _ json: String) {
            let params = LiveGoatCoreClientProjections.parseJSONObject(json) ?? [:]
            lock.withLock { storage.append((method, params)) }
        }
        func calls(_ method: String) -> [[String: Any]] {
            lock.withLock { storage.filter { $0.method == method }.map(\.params) }
        }
    }

    private struct Host {
        let client: LiveGoatCoreClient
        let bridge: FakeNativeClientBridge
        let sockets: [String: String]
    }

    private final class LockedBox<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: T
        init(_ value: T) { stored = value }
        var value: T { lock.withLock { stored } }
        func withLock(_ body: (inout T) -> Void) { lock.withLock { body(&stored) } }
    }

    private func makeHost(_ machines: [(env: String, node: String)] = [("env-1", "node-1")]) async throws -> Host {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines(machines.map {
            PersistedPairedMachineRecord(
                environmentID: $0.env, nodeID: $0.node, displayName: $0.env,
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
            )
        })
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        var sockets: [String: String] = [:]
        for machine in machines {
            // The app dials one machine first. The others are attached here the way a later dial reports them.
            let socket = bridge.openedSockets.first { $0.nodeID == machine.node }?.socketID ?? "sock-\(machine.env)"
            sockets[machine.env] = socket
            bridge.triggerWake(with: NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: machine.env, socketID: socket, state: "connected", detail: nil)], hasMore: false
            ))
            await client.waitForDrainIdle()
            bridge.emitInboundFrame(environmentID: machine.env, socketID: socket, rawJSON: Self.json([
                "type": "phone_hello", "environmentId": machine.env, "nodeId": machine.node, "label": machine.env,
                "platform": "darwin", "scopes": ["orchestration:read", "orchestration:operate"],
            ]))
        }
        return Host(client: client, bridge: bridge, sockets: sockets)
    }

    private nonisolated static func json(_ value: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(value) }

    /// Answers the one-shot subscribe_host_status the branch gate sends.
    private func answerHostStatus(_ host: Host, env: String = "env-1", branching: Bool?, for vm: ThreadDetailViewModel) async {
        let socket = host.sockets[env] ?? ""
        let before = host.bridge.rawFramesSent.count
        let refresh = Task { await vm.refreshBranchSupport() }
        func subscription() -> String? {
            host.bridge.rawFramesSent.dropFirst(before).lazy
                .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
                .first { $0["type"] as? String == "subscribe_host_status" }?["subId"] as? String
        }
        guard await waitUntilPolled("host status subscription", { subscription() != nil }) else {
            refresh.cancel()
            return
        }
        var frame: [String: Any] = ["type": "host_status", "subId": subscription() ?? ""]
        if let branching { frame["conversationBranching"] = branching }
        host.bridge.emitInboundFrame(environmentID: env, socketID: socket, rawJSON: Self.json(frame))
        await refresh.value
    }

    private nonisolated static func turn(
        _ seq: Int, run: String, input: String, text: String, reply: String? = nil, createdBy: String = "user", echo: Bool = false
    ) -> [[String: Any]] {
        let at = "2026-12-22T00:\(String(format: "%02d", seq % 60)):00Z"
        var lines: [[String: Any]] = [
            ["seq": seq, "at": at, "type": "input.accepted", "inputId": input, "from": ["kind": "user"], "createdBy": createdBy,
             "text": text, "mode": "steer"],
            ["seq": seq + 1, "at": at, "type": "run.started", "runId": run, "inputIds": [input]],
            ["seq": seq + 2, "at": at, "type": "input.delivered", "inputId": input, "runId": run, "as": "turn", "outcome": "accepted"],
            ["seq": seq + 4, "at": at, "type": "run.finished", "runId": run, "outcome": "completed"],
        ]
        lines.insert([
            "seq": seq + 3, "at": at, "type": "item.completed", "runId": run,
            "item": ["id": "reply-\(run)", "type": "assistant_message", "text": reply ?? "Reply \(run)", "status": "completed"],
        ], at: 3)
        return lines
    }

    private nonisolated static func switched(_ seq: Int, head: String?, before: String? = nil) -> [String: Any] {
        var line: [String: Any] = [
            "seq": seq, "at": "2026-12-22T00:\(String(format: "%02d", seq % 60)):30Z", "type": "branch.switched",
            "activeHeadRunId": head.map { $0 as Any } ?? NSNull(), "executionMode": "context_carryover",
        ]
        if let before { line["rewoundBeforeRunId"] = before }
        return line
    }

    private nonisolated static var created: [String: Any] { ["seq": 1, "at": "2026-12-22T00:00:00Z", "type": "thread.created"] }

    /// run_1 -> run_2 -> run_3, rewound before run_2, then run_4: run_2 and run_4 are siblings and run_4 is active.
    private nonisolated static var branched: [[String: Any]] {
        var lines = [created]
        lines += turn(2, run: "run_1", input: "in_1", text: "Build X")
        lines += turn(7, run: "run_2", input: "in_2", text: "Use SQLite")
        lines += turn(12, run: "run_3", input: "in_3", text: "Add index")
        lines.append(switched(17, head: "run_1", before: "run_2"))
        lines += turn(18, run: "run_4", input: "in_4", text: "Use Postgres")
        return lines
    }

    private func servePages(_ host: Host, log: RPCLog, lines: @escaping @Sendable () -> [[String: Any]],
                            other: (@Sendable (String, [String: Any]) -> (ok: Bool, resultJSON: String?, error: String?))? = nil) {
        host.bridge.rpcResponder = { method, params in
            log.append(method, params)
            if method == "read_page" {
                return (true, Self.json(["type": "page", "threadId": "thr-1", "lines": lines(), "hasMore": false]), nil)
            }
            return other?(method, LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:]) ?? (true, "{}", nil)
        }
    }

    // MARK: - P0-4 Revert checkpoint is refused on phones

    func testPhoneHeaderNeverOffersRevertOrItsUndo() async throws {
        let host = try await makeHost()
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        XCTAssertTrue(vm.canUseThreadOpsControl, "The client serves thread controls, so only the phone policy hides revert")
        XCTAssertFalse(vm.canRevertCheckpoint, "phone_policy.rs:792 refuses RevertCheckpoint from a phone")

        let chrome = ThreadChromeViewModel(threadID: "env-1::thr-1", client: host.client)
        let allowed = ThreadHeaderLogic.phoneAllowed(chrome.available(with: .none).union([.undoCheckpointRevert]))
        XCTAssertFalse(allowed.contains(.revertCheckpoint))
        XCTAssertFalse(allowed.contains(.undoCheckpointRevert))
        XCTAssertTrue(allowed.contains(.copyThread))
        XCTAssertTrue(allowed.contains(.findInThread))

        let detail = try ComposerSourceScan.detailSource("ThreadDetailView.swift")
        XCTAssertTrue(detail.contains("ThreadHeaderLogic.phoneAllowed("), "The live header must apply the phone policy")
        XCTAssertFalse(detail.contains("ThreadCheckpointRevertSheetView"), "No revert sheet is mounted on the phone")
    }

    // MARK: - I-3 Branch projection (packages/goat2-client/src/branchTree.test.ts)

    func testProjectionTracksSiblingsActiveRunsAndHiddenTurns() {
        let projection = ThreadBranchProjection.project(lines: Self.branched)
        XCTAssertTrue(projection.hasBranches)
        XCTAssertEqual(projection.activeHeadRunID, "run_4")
        XCTAssertEqual(projection.activeRunIDs, ["run_1", "run_4"])
        XCTAssertNil(projection.rejoinRunID)
        let siblings = projection.siblingsByRunID["run_4"]
        XCTAssertEqual(siblings, ThreadBranchSiblings(runID: "run_4", index: 2, siblings: ["run_2", "run_4"]))
        XCTAssertEqual(siblings?.previousRunID, "run_2")
        XCTAssertNil(siblings?.nextRunID)
        XCTAssertNil(projection.siblingsByRunID["run_1"])
        XCTAssertEqual(projection.hiddenRunIDs, ["run_2", "run_3"])
        XCTAssertTrue(projection.hiddenMessageIDs.isSuperset(of: ["in_2", "in_3"]))

        let rewound = ThreadBranchProjection.project(lines: Self.branched + [Self.switched(23, head: "run_1", before: "run_4")])
        XCTAssertEqual(rewound.activeHeadRunID, "run_1")
        XCTAssertEqual(rewound.rejoinRunID, "run_4", "Return goes to the branch used last")
    }

    func testProjectionHandlesRewindToRootAndSwitchingBack() {
        let first = [Self.created] + Self.turn(2, run: "r1", input: "in1", text: "First")
        let atRoot = ThreadBranchProjection.project(lines: first + [Self.switched(7, head: nil, before: "r1")])
        XCTAssertTrue(atRoot.hasBranches)
        XCTAssertNil(atRoot.activeHeadRunID)
        XCTAssertTrue(atRoot.activeRunIDs.isEmpty)
        XCTAssertEqual(atRoot.rejoinRunID, "r1")

        let back = ThreadBranchProjection.project(lines: first + [Self.switched(7, head: nil, before: "r1")]
            + Self.turn(8, run: "r2", input: "in2", text: "Second") + Self.turn(13, run: "r3", input: "in3", text: "Follow-up")
            + [Self.switched(18, head: "r1")])
        XCTAssertEqual(back.activeRunIDs, ["r1"])
        XCTAssertEqual(back.siblingsByRunID["r1"], ThreadBranchSiblings(runID: "r1", index: 1, siblings: ["r1", "r2"]))
        XCTAssertEqual(back.hiddenRunIDs, ["r2", "r3"])
    }

    func testLinearThreadHidesNothingAndStillKnowsItsRuns() {
        let linear = ThreadBranchProjection.project(
            lines: [Self.created] + Self.turn(2, run: "r1", input: "in1", text: "A") + Self.turn(7, run: "r2", input: "in2", text: "B")
        )
        XCTAssertFalse(linear.hasBranches)
        XCTAssertTrue(linear.hiddenRunIDs.isEmpty)
        XCTAssertTrue(linear.siblingsByRunID.isEmpty)
        XCTAssertEqual(linear.runIDByMessageID["in2"], "r2")
        XCTAssertEqual(linear.editableMessageIDs, ["in1", "in2"])
    }

    /// The page starts at the edited turn, so its parent is only named by the rewind line.
    func testPartialPageStillPairsTheEditedTurnWithItsReplacement() {
        let lines = Self.turn(40, run: "r5", input: "in5", text: "Old") + [Self.switched(45, head: "r4", before: "r5")]
            + Self.turn(46, run: "r9", input: "in9", text: "New")
        let projection = ThreadBranchProjection.project(lines: lines)
        XCTAssertEqual(projection.siblingsByRunID["r9"], ThreadBranchSiblings(runID: "r9", index: 2, siblings: ["r5", "r9"]))
        XCTAssertEqual(projection.hiddenRunIDs, ["r5"])

        // The page starts inside r5: its run.started line is not loaded, only its reply and finish.
        let midTurn = ThreadBranchProjection.project(lines: Array(lines.dropFirst(3)))
        XCTAssertEqual(midTurn.siblingsByRunID["r9"]?.siblings, ["r5", "r9"])
        XCTAssertEqual(midTurn.hiddenRunIDs, ["r5"])
    }

    func testOnlyAPersonsOwnTurnsAreEditable() {
        var lines = [Self.created] + Self.turn(2, run: "r1", input: "mine", text: "Mine")
        lines += Self.turn(7, run: "r2", input: "agent", text: "From an agent", createdBy: "agent")
        lines += [
            ["seq": 12, "type": "input.accepted", "inputId": "steer", "from": ["kind": "user"], "createdBy": "user", "text": "Also", "mode": "steer"],
            ["seq": 13, "type": "input.delivered", "inputId": "steer", "runId": "r2", "as": "steer", "outcome": "accepted"],
        ]
        XCTAssertEqual(ThreadBranchProjection.project(lines: lines).editableMessageIDs, ["mine"])
    }

    // MARK: - I-3 Feed, controls and RPCs

    func testAbandonedPromptsAndRepliesLeaveTheFeedFindAndLatestRun() async throws {
        let host = try await makeHost()
        let log = RPCLog()
        var queued = [Self.created]
        queued += Self.turn(2, run: "run_1", input: "in_1", text: "Build X")
        queued += Self.turn(7, run: "run_2", input: "in_2", text: "Use SQLite")
        queued.append(Self.switched(12, head: "run_1", before: "run_2"))
        queued += Self.turn(13, run: "run_4", input: "in_4", text: "Use Postgres")
        let lines = LockedBox<[[String: Any]]>(queued)
        servePages(host, log: log, lines: { lines.value })
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        await vm.load()
        await vm.refreshBranchProjection()

        let raw = try XCTUnwrap(vm.feedDetail)
        XCTAssertTrue(raw.messages.contains { $0.id == "in_2" }, "The page still carries the abandoned turn")
        let shown = vm.branchVisibleDetail(raw)
        XCTAssertEqual(shown.messages.map(\.id), ["in_1", "reply-run_1", "in_4", "reply-run_4"])
        XCTAssertEqual(shown.feed?.entries.map(\.id), ["in_1", "reply-run_1", "in_4", "reply-run_4"])
        XCTAssertEqual(vm.branchVisibleMessages.last?.id, "reply-run_4")

        // Back to the first branch: the newer turn and its latest run go away.
        lines.withLock { $0 = queued + [Self.switched(18, head: "run_2")] }
        await vm.refreshSilently()
        await vm.refreshBranchProjection()
        let back = vm.branchVisibleDetail(try XCTUnwrap(vm.feedDetail))
        XCTAssertEqual(back.messages.map(\.id), ["in_1", "reply-run_1", "in_2", "reply-run_2"])
        XCTAssertNotEqual(back.feed?.latestRun?.runID, "run_4")
    }

    /// The newest page can hold only the branch that was left. Hiding all of it would leave a blank thread with no way back.
    func testThreadIsNeverBlankWhileItsActiveBranchIsNotLoaded() async throws {
        let host = try await makeHost()
        let servesOlder = LockedBox(false)
        host.bridge.rpcResponder = { method, params in
            guard method == "read_page" else { return (true, "{}", nil) }
            let before = LiveGoatCoreClientProjections.uint64Value(LiveGoatCoreClientProjections.parseJSONObject(params)?["before"])
            let isOlder = before.map { $0 <= 8 } ?? false
            // Opening the thread asks for older lines by itself; here they do not arrive before the test lets them.
            if isOlder, !servesOlder.value { return (false, nil, "busy") }
            let rewind = Self.switched(7, head: nil, before: "run_1")
            let lines = isOlder ? Self.olderBranchLines + [rewind] : Self.newestBranchLines
            return (true, Self.json(["type": "page", "threadId": "thr-1", "lines": lines, "hasMore": !isOlder]), nil)
        }
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        await vm.load()
        await vm.refreshBranchProjection()
        XCTAssertTrue(vm.branchState.projection.isActiveBranchMissing)
        XCTAssertEqual(vm.branchVisibleMessages.map(\.id), ["in_2", "reply-run_2"], "The other branch stays readable until the active one loads")
        XCTAssertNil(vm.branchEditRunID(forMessageID: "in_2"), "A turn of the branch that was left is not edited")

        servesOlder.withLock { $0 = true }
        await vm.loadActiveBranch()
        XCTAssertFalse(vm.branchState.projection.isActiveBranchMissing)
        XCTAssertEqual(vm.branchVisibleMessages.map(\.id), ["in_1", "reply-run_1"])
    }

    /// A page can start on the active turn's last lines. They draw nothing, so the branch still counts as not loaded.
    func testLinesThatDrawNothingDoNotCountAsTheActiveBranch() async throws {
        let first = Self.turn(2, run: "run_1", input: "in_1", text: "First try")
        for (name, kept) in [("run.finished", ["run.finished"]), ("run.started", ["run.started", "run.finished"])] {
            let tail = first.filter { kept.contains($0["type"] as? String ?? "") }
            let lines = tail + [Self.switched(7, head: nil, before: "run_1")] + Self.newestBranchLines
            let projection = ThreadBranchProjection.project(lines: lines)
            XCTAssertTrue(projection.isActiveBranchMissing, name)
            XCTAssertEqual(projection.rejoinRunID, "run_2", name)
        }
        let whole = ThreadBranchProjection.project(lines: first + [Self.switched(7, head: nil, before: "run_1")] + Self.newestBranchLines)
        XCTAssertFalse(whole.isActiveBranchMissing)

        // Whatever the log says, filtering never empties a thread that has messages.
        var stale = whole
        stale.hiddenMessageIDs = ["only"]
        let detail = ThreadDetailSnapshot(
            summary: ThreadSummary(id: "t", title: "T", projectName: "", machineName: "", previewText: "", runState: .idle,
                                   unreadCount: 0, isPinned: false, machineID: "env-1", projectID: ""),
            messages: [ThreadMessageItem(id: "only", role: .user, authorLabel: "You", body: "Hi", timestampLabel: "", isStreaming: false)],
            activeModelLabel: "Codex"
        )
        XCTAssertEqual(stale.visible(detail).messages.map(\.id), ["only"])
    }

    private nonisolated static var olderBranchLines: [[String: Any]] {
        [created] + turn(2, run: "run_1", input: "in_1", text: "First try")
    }

    private nonisolated static var newestBranchLines: [[String: Any]] {
        turn(8, run: "run_2", input: "in_2", text: "Second try") + [switched(13, head: "run_1")]
    }

    func testBranchControlsNeedTheThreadsOwnHostAndItsBranchingFlag() async throws {
        let host = try await makeHost()
        let log = RPCLog()
        servePages(host, log: log, lines: { Self.branched })
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        await vm.load()
        await vm.refreshBranchProjection()
        XCTAssertFalse(vm.canShowBranchControls, "Hidden until the host says it serves branching")
        await answerHostStatus(host, branching: nil, for: vm)
        XCTAssertFalse(vm.canShowBranchControls, "An older host omits conversationBranching")
        await answerHostStatus(host, branching: true, for: vm)
        XCTAssertTrue(vm.canShowBranchControls)
        XCTAssertEqual(vm.branchEditRunID(forMessageID: "in_4"), "run_4")
        XCTAssertEqual(vm.branchSiblings(forMessageID: "in_4")?.siblings, ["run_2", "run_4"])
        XCTAssertNil(vm.branchSiblings(forMessageID: "in_1"))

        let peer = ThreadDetailViewModel(threadID: "env-1::goat2-remote:peer-9:thr-1", machineID: "env-1", client: host.client)
        await peer.load()
        await peer.refreshBranchProjection()
        peer.branchState.hostSupportsBranching = true
        XCTAssertFalse(peer.canShowBranchControls, "phone_policy.rs:206-215 refuses branch frames for a peer's thread")
        XCTAssertNil(peer.branchEditRunID(forMessageID: "in_4"))
        XCTAssertNil(peer.branchSiblings(forMessageID: "in_4"))
    }

    func testEditAndSwitchSendOnlyFieldsAPhoneMaySend() async throws {
        let host = try await makeHost([("env-1", "node-1"), ("env-2", "node-2")])
        let log = RPCLog()
        servePages(host, log: log, lines: { Self.branched }) { method, _ in
            guard method == "rewind_branch" || method == "switch_branch" else { return (true, "{}", nil) }
            return (true, #"{"branchSwitched":{"threadId":"thr-1","seq":30,"activeHeadRunId":"run_1","executionMode":"native_fork","switched":true}}"#, nil)
        }
        // An unscoped id on the second machine must not fall back to the first one.
        let vm = ThreadDetailViewModel(threadID: "thr-1", machineID: "env-2", client: host.client)
        await vm.load()
        await vm.refreshBranchProjection()
        await answerHostStatus(host, env: "env-2", branching: true, for: vm)
        vm.beginRewindEdit(targetRunID: "run_4", originalText: "Use Postgres")
        XCTAssertEqual(vm.branchState.pendingRewindRunID, "run_4")
        XCTAssertEqual(vm.branchState.rewindEditedText, "Use Postgres")
        let rewound = await vm.rewindBranch(targetRunID: "run_4", newText: "Use MySQL")
        XCTAssertNotNil(rewound)
        XCTAssertNil(vm.branchState.pendingRewindRunID, "A sent edit closes its sheet")
        let switched = await vm.switchBranch(targetRunID: "run_2")
        XCTAssertNotNil(switched)

        let rewind = try XCTUnwrap(log.calls("rewind_branch").first)
        XCTAssertEqual(Set(rewind.keys).subtracting(["clientRequestId"]), ["threadId", "targetRunId", "newText"])
        let change = try XCTUnwrap(log.calls("switch_branch").first)
        XCTAssertEqual(Set(change.keys).subtracting(["clientRequestId"]), ["threadId", "targetRunId"])
        let environments = host.bridge.recordedRPCs.filter { $0.method.hasSuffix("_branch") }.map(\.environmentID)
        XCTAssertEqual(environments, ["env-2", "env-2"])
    }

    func testRefusedEditStaysInItsSheetWithTheError() async throws {
        let host = try await makeHost()
        let log = RPCLog()
        servePages(host, log: log, lines: { Self.branched }) { method, _ in
            guard method == "rewind_branch" else { return (true, "{}", nil) }
            return (false, nil, "Thread is busy")
        }
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        await vm.load()
        await vm.refreshBranchProjection()
        await answerHostStatus(host, branching: true, for: vm)
        vm.beginRewindEdit(targetRunID: "run_4", originalText: "Use Postgres")
        vm.branchState.rewindEditedText = "Use MySQL"
        let result = await vm.rewindBranch(targetRunID: "run_4", newText: "Use MySQL")
        XCTAssertNil(result)
        XCTAssertEqual(vm.branchState.pendingRewindRunID, "run_4")
        XCTAssertEqual(vm.branchState.rewindEditedText, "Use MySQL", "The typed text is kept")
        XCTAssertNotNil(vm.branchState.lastBranchError)
        XCTAssertNil(vm.sessionActionAlert, "An alert behind an open sheet would never be seen")
    }

    func testMessageMenuOffersEditOnlyForUserMessages() {
        XCTAssertTrue(ThreadMessageContextMenuSpec.actions(role: .user, text: "Hi", hasFork: false, canRead: false, hasEditMessage: true)
            .contains(.editMessage))
        XCTAssertFalse(ThreadMessageContextMenuSpec.actions(role: .user, text: "Hi", hasFork: false, canRead: false).contains(.editMessage))
        XCTAssertFalse(ThreadMessageContextMenuSpec.actions(role: .assistant, text: "Hi", hasFork: false, canRead: false, hasEditMessage: true)
            .contains(.editMessage))
    }

    // MARK: - I-7 Hold queue

    private nonisolated static func queueCheckpoint(revision: Int, inputs: [String]) -> [String: Any] {
        ["seq": 30, "type": "checkpoint", "card": ["queueRevision": revision],
         "fold": ["queuedInputs": inputs.map { ["inputId": $0, "text": "Queued \($0)", "mode": "followup"] }]]
    }

    private nonisolated static func queueState(_ revision: Int, held: Bool, inputs: [String] = ["q1"]) -> String {
        json(["queueState": ["threadId": "thr-1", "queueRevision": revision, "held": held,
                             "queuedInputs": inputs.map { ["inputId": $0, "text": "Queued \($0)", "mode": "followup"] }]])
    }

    func testHoldThenResumeUsesTheRevisionTheHostReturned() async throws {
        let host = try await makeHost()
        let log = RPCLog()
        servePages(host, log: log, lines: { [Self.created, Self.queueCheckpoint(revision: 4, inputs: ["q1"])] }) { method, params in
            switch method {
            case "list_queued": return (true, Self.queueState(4, held: false), nil)
            case "hold_queue":
                let held = params["held"] as? Bool ?? false
                return (true, Self.queueState(held ? 5 : 6, held: held), nil)
            default: return (true, "{}", nil)
            }
        }
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        await vm.load()
        XCTAssertTrue(vm.canHoldQueue)
        await vm.refreshQueueHold()
        XCTAssertFalse(vm.queueHoldState.isHeld)

        let held = await vm.setQueueHeld(true)
        XCTAssertTrue(held)
        XCTAssertTrue(vm.queueHoldState.isHeld)
        // A page that still carries revision 4 must not make Resume send a stale revision.
        await vm.refreshSilently()
        let resumed = await vm.setQueueHeld(false)
        XCTAssertTrue(resumed)
        XCTAssertFalse(vm.queueHoldState.isHeld)
        let calls = log.calls("hold_queue")
        XCTAssertEqual(calls.map { $0["held"] as? Bool }, [true, false])
        XCTAssertEqual(calls.map { LiveGoatCoreClientProjections.uint64Value($0["expectedQueueRevision"]) }, [4, 5])
    }

    func testQueueHeldElsewhereShowsHeldAndAStaleHoldReportsTheChange() async throws {
        let host = try await makeHost()
        let log = RPCLog()
        let listed = LockedBox<String>(Self.queueState(4, held: true))
        servePages(host, log: log, lines: { [Self.created, Self.queueCheckpoint(revision: 4, inputs: ["q1"])] }) { method, _ in
            switch method {
            case "list_queued": return (true, listed.value, nil)
            case "hold_queue": return (false, nil, "queue revision mismatch")
            default: return (true, "{}", nil)
            }
        }
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        await vm.load()
        await vm.refreshQueueHold()
        XCTAssertTrue(vm.queueHoldState.isHeld, "Another device held the queue")

        listed.withLock { $0 = Self.queueState(9, held: false, inputs: ["q2", "q1"]) }
        let resumed = await vm.setQueueHeld(false)
        XCTAssertFalse(resumed)
        XCTAssertTrue(vm.queueHoldState.showsConflict)
        XCTAssertFalse(vm.queueHoldState.isHeld)
        XCTAssertEqual(vm.queueRevision, 9)
        XCTAssertEqual(vm.hostQueuedInputs.map(\.inputID), ["q2", "q1"])
        XCTAssertNil(vm.sessionActionAlert, "A changed queue is explained in the strip")
    }

    func testHoldIsOnlyForHostQueuedMessagesAndHasBothLanguages() async throws {
        let host = try await makeHost()
        servePages(host, log: RPCLog(), lines: { [Self.created] })
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        await vm.load()
        XCTAssertFalse(vm.canHoldQueue, "Messages waiting on the phone are not in the host queue")

        XCTAssertEqual(ThreadQueueHoldL10n.holdButton(held: false, locale: Self.en), "Hold")
        XCTAssertEqual(ThreadQueueHoldL10n.holdButton(held: true, locale: Self.en), "Resume")
        XCTAssertEqual(ThreadQueueHoldL10n.holdButton(held: false, locale: Self.ko), "보류")
        XCTAssertEqual(ThreadQueueHoldL10n.holdButton(held: true, locale: Self.ko), "재개")
        XCTAssertEqual(ThreadQueueHoldL10n.heldBadge(locale: Self.ko), "보류됨")
        XCTAssertEqual(ThreadQueueHoldL10n.queuedCount(1, locale: Self.en), "1 queued message")
        XCTAssertEqual(ThreadQueueHoldL10n.queuedCount(2, locale: Self.ko), "대기 중인 메시지 2개")
        XCTAssertTrue(try ComposerSourceScan.detailSource("ThreadQueueStripView.swift").contains("setQueueHeld("))
    }

    // MARK: - I-9 Context usage and pre-compact fork

    private nonisolated static func usageFrame(_ used: Int, last: Int? = nil, max: Int? = 200_000, thread: String = "thr-1", at: String) -> String {
        var usage: [String: Any] = ["usedTokens": used]
        if let last { usage["lastUsedTokens"] = last }
        if let max { usage["maxTokens"] = max }
        return json(["type": "thread_usage", "subId": "s", "threadId": thread, "usage": usage, "updatedAt": at])
    }

    private nonisolated static func finished(_ seq: Int, used: Int, max: Int = 200_000, at: String) -> [String: Any] {
        ["seq": seq, "at": at, "type": "run.finished", "runId": "r\(seq)", "outcome": "completed",
         "tokenUsage": ["usedTokens": used, "maxTokens": max]]
    }

    func testMeterReadsTheStoredUsageOfThisThreadOnThisMachine() async throws {
        let host = try await makeHost([("env-1", "node-1"), ("env-2", "node-2")])
        servePages(host, log: RPCLog(), lines: { [Self.created] })
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        await vm.load()
        await vm.refreshContextUsage()
        XCTAssertNil(vm.contextUsageState.usage, "No usage reported yet")

        host.bridge.emitInboundFrame(environmentID: "env-2", socketID: host.sockets["env-2"] ?? "sock-env-2",
                                     rawJSON: Self.usageFrame(190_000, at: "2026-12-22T01:00:00Z"))
        await vm.refreshContextUsage()
        XCTAssertNil(vm.contextUsageState.usage, "The same thread id on another machine is another thread")

        host.bridge.emitInboundFrame(environmentID: "env-1", socketID: host.sockets["env-1"] ?? "",
                                     rawJSON: Self.usageFrame(84_000, at: "2026-12-22T01:00:00Z"))
        await vm.refreshContextUsage()
        let usage = try XCTUnwrap(vm.contextUsageState.usage)
        XCTAssertEqual(ThreadContextUsageL10n.percent(usage, locale: Self.en), "42% used")
        XCTAssertEqual(ThreadContextUsageL10n.percent(usage, locale: Self.ko), "42% 사용")
        XCTAssertEqual(ThreadContextUsageL10n.tokens(usage, locale: Self.en), "84k / 200k tokens")
        XCTAssertFalse(vm.canPreCompactFork)
    }

    func testIdleThreadUsesItsLastFinishedRunAndAClearedOneShowsNothing() throws {
        let finished = Self.finished(9, used: 160_000, at: "2026-12-22T00:30:00Z")
        let idle = try XCTUnwrap(ThreadContextUsage.resolve(lines: [Self.created, finished], live: nil))
        XCTAssertEqual(idle.fraction ?? 0, 0.8, accuracy: 0.0001)
        XCTAssertTrue(idle.recommendsFork)

        for type in ["session.cleared", "branch.switched"] {
            let reset: [String: Any] = ["seq": 10, "at": "2026-12-22T00:40:00Z", "type": type]
            XCTAssertNil(ThreadContextUsage.resolve(lines: [Self.created, finished, reset], live: nil), type)
        }
        let checkpoint: [String: Any] = ["seq": 11, "at": "2026-12-22T00:50:00Z", "type": "checkpoint",
                                         "card": ["contextUsage": ["usedTokens": 10_000, "maxTokens": 200_000]]]
        XCTAssertEqual(ThreadContextUsage.resolve(lines: [finished, checkpoint], live: nil)?.usedTokens, 10_000)
    }

    func testLiveUsageLosesToANewerRunOrAClear() async throws {
        let host = try await makeHost()
        host.bridge.emitInboundFrame(environmentID: "env-1", socketID: host.sockets["env-1"] ?? "",
                                     rawJSON: Self.usageFrame(100_000, at: "2026-12-22T00:30:00Z"))
        let live = try XCTUnwrap(host.client.frames.latestThreadUsage(environmentID: "env-1", threadID: "thr-1"))
        let older = Self.finished(9, used: 50_000, at: "2026-12-22T00:20:00Z")
        let newer = Self.finished(12, used: 150_000, at: "2026-12-22T00:40:00Z")
        XCTAssertEqual(ThreadContextUsage.resolve(lines: [older], live: live)?.usedTokens, 100_000)
        XCTAssertEqual(ThreadContextUsage.resolve(lines: [older, newer], live: live)?.usedTokens, 150_000)
        let cleared: [String: Any] = ["seq": 13, "at": "2026-12-22T00:35:00Z", "type": "session.cleared"]
        XCTAssertNil(ThreadContextUsage.resolve(lines: [older, cleared], live: live))
    }

    /// The host compares lastUsedTokens ?? lastInputTokens ?? usedTokens with 65% (pre_compaction.rs:36-59).
    func testForkThresholdMatchesTheHost() async throws {
        let host = try await makeHost()
        func usage(_ used: Int, last: Int?, second: Int) throws -> ThreadContextUsage {
            host.bridge.emitInboundFrame(environmentID: "env-1", socketID: host.sockets["env-1"] ?? "",
                                         rawJSON: Self.usageFrame(used, last: last, max: 100, at: "2026-12-22T00:30:0\(second)Z"))
            let live = host.client.frames.latestThreadUsage(environmentID: "env-1", threadID: "thr-1")
            return try XCTUnwrap(ThreadContextUsage.resolve(lines: [], live: live))
        }
        XCTAssertTrue(try usage(65, last: nil, second: 1).recommendsFork)
        XCTAssertFalse(try usage(64, last: nil, second: 2).recommendsFork)
        XCTAssertFalse(try usage(90, last: 40, second: 3).recommendsFork)
        XCTAssertTrue(try usage(10, last: 70, second: 4).recommendsFork)
    }

    func testPreCompactForkNeverForcesAndOpensTheForkOnTheThreadsMachine() async throws {
        let host = try await makeHost()
        let log = RPCLog()
        servePages(host, log: log, lines: { [Self.created, Self.finished(9, used: 160_000, at: "2026-12-22T00:30:00Z")] }) { method, _ in
            guard method == "pre_compact_fork" else { return (true, "{}", nil) }
            return (true, #"{"preCompactFork":{"threadId":"thr-fork","sourceThreadId":"thr-1","usedTokens":160000,"maxTokens":200000,"usageRatio":0.8,"thresholdRatio":0.65,"checkpointSummary":{},"renderedMarkdown":""}}"#, nil)
        }
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        await vm.load()
        await vm.refreshContextUsage()
        XCTAssertTrue(vm.canPreCompactFork)
        let forked = await vm.preCompactFork()
        XCTAssertTrue(forked)
        let call = try XCTUnwrap(log.calls("pre_compact_fork").first)
        XCTAssertNil(call["force"])
        XCTAssertNil(call["machine"])
        XCTAssertEqual(vm.openedForkedThread?.id, "env-1::thr-fork")
        XCTAssertEqual(vm.openedForkedThread?.machineID, "env-1")

        let peer = ThreadDetailViewModel(threadID: "env-1::goat2-remote:peer-9:thr-1", machineID: "env-1", client: host.client)
        await peer.load()
        await peer.refreshContextUsage()
        let peerForked = await peer.preCompactFork()
        XCTAssertTrue(peerForked)
        XCTAssertEqual((log.calls("pre_compact_fork").last?["machine"] as? [String: Any])?["nodeId"] as? String, "peer-9")
        XCTAssertEqual(peer.openedForkedThread?.id, "env-1::goat2-remote:peer-9:thr-fork")

        XCTAssertEqual(ThreadContextUsageL10n.fork(busy: false, locale: Self.en), "Fork with checkpoint summary")
        XCTAssertEqual(ThreadContextUsageL10n.fork(busy: false, locale: Self.ko), "체크포인트 요약으로 분기")
        // The CEO took the usage and fork row off the composer (2026-12-22). The state and the fork call stay.
        XCTAssertFalse(try ComposerSourceScan.detailSource("ThreadComposerBarView.swift").contains("ThreadContextUsageMeterView("))
    }

    // MARK: - I-21 Live browser float

    func testBrowserFloatMountsOnlyWhereItCanStreamAndOpen() throws {
        func mounts(service: Bool = true, open: Bool = true, loaded: Bool = true, draft: Bool = false, offline: Bool = false,
                    thread: String = "env-1::thr-1") -> Bool {
            ThreadLiveBrowserFloatMount.shouldMount(
                hasService: service, canOpen: open, isLoaded: loaded, isDraft: draft, isOffline: offline, threadID: thread
            )
        }
        XCTAssertTrue(mounts())
        XCTAssertFalse(mounts(service: false))
        XCTAssertFalse(mounts(open: false))
        XCTAssertFalse(mounts(loaded: false))
        XCTAssertFalse(mounts(draft: true))
        XCTAssertFalse(mounts(offline: true))
        XCTAssertFalse(mounts(thread: "env-1::goat2-remote:peer-9:thr-1"), "RN does not stream a peer's browser")

        func feed(_ action: ThreadFeedToolAction) -> ThreadFeedSource {
            ThreadFeedSource(entries: [.activity(ThreadFeedActivity(
                id: "a", createdAt: Date(timeIntervalSince1970: 0), runID: "r", kind: .dynamicTool, lifecycle: .completed, action: action
            ))])
        }
        XCTAssertTrue(ThreadLiveBrowserFloatMount.hasBrowserWork(feed(.browser)))
        XCTAssertFalse(ThreadLiveBrowserFloatMount.hasBrowserWork(feed(.command)))
        XCTAssertFalse(ThreadLiveBrowserFloatMount.hasBrowserWork(nil))
        XCTAssertTrue(try ComposerSourceScan.detailSource("ThreadDetailView.swift").contains("ThreadLiveBrowserFloatMount("))
    }

    func testEveryDetailFileStaysUnderTheLineLimit() throws {
        for name in ["ThreadDetailView.swift", "ThreadComposerBarView.swift", "ThreadMessageComponents.swift"] {
            let lines = try ComposerSourceScan.detailSource(name).split(separator: "\n", omittingEmptySubsequences: false).count
            XCTAssertLessThan(lines, 800, name)
        }
    }
}

private extension ComposerSourceScan {
    static func detailSource(_ name: String, filePath: String = #filePath) throws -> String {
        let root = URL(fileURLWithPath: filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/Features/Threads/Detail/\(name)"), encoding: .utf8)
    }
}
