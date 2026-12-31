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

    // MARK: - I-3 Feed, controls and RPCs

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

    func testAnUntouchedEditOfWordsThatStartWithAQuoteHasNoChanges() async throws {
        try requireSharedCore()
        let host = try await makeHost()
        servePages(host, log: RPCLog(), lines: { Self.branched }) { _, _ in (true, "{}", nil) }
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-1", machineID: "env-1", client: host.client)
        await vm.load()
        await vm.refreshBranchProjection()
        await answerHostStatus(host, branching: true, for: vm)
        let words = "> See the log.\n\nWhy?"
        var message = ThreadMessageItem(id: "q", role: .user, authorLabel: "", body: words, timestampLabel: "", isStreaming: false)
        message.quote = GoatQuotedMessage(excerpt: "Fixed.")
        vm.beginRewindEdit(targetRunID: "run_4", message: message)
        XCTAssertEqual(vm.branchState.rewindEditedText, words)
        XCTAssertEqual(vm.branchState.rewindOriginalText, words, "closing it does not ask to discard changes")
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

    // MARK: - I-9 Context usage and pre-compact fork

    private nonisolated static func finished(_ seq: Int, used: Int, max: Int = 200_000, at: String) -> [String: Any] {
        ["seq": seq, "at": at, "type": "run.finished", "runId": "r\(seq)", "outcome": "completed",
         "tokenUsage": ["usedTokens": used, "maxTokens": max]]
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
}

private extension ComposerSourceScan {
    static func detailSource(_ name: String, filePath: String = #filePath) throws -> String {
        let root = URL(fileURLWithPath: filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/Features/Threads/Detail/\(name)"), encoding: .utf8)
    }
}
