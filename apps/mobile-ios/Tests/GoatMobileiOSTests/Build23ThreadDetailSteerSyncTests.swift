import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 lane L5: steer, stop, sync and turn control in the thread screen.
@MainActor
final class Build23ThreadDetailSteerSyncTests: XCTestCase {
    static let en = Locale(identifier: "en_US")
    static let ko = Locale(identifier: "ko_KR")
    static let threadID = "env-1::thr-1"

    struct Host {
        let client: LiveGoatCoreClient
        let bridge: FakeNativeClientBridge
        let socket: String
    }

    final class Calls: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [(method: String, params: [String: Any])] = []
        func append(_ method: String, _ json: String) {
            let params = LiveGoatCoreClientProjections.parseJSONObject(json) ?? [:]
            lock.withLock { stored.append((method, params)) }
        }
        func named(_ method: String) -> [[String: Any]] {
            lock.withLock { stored.filter { $0.method == method }.map(\.params) }
        }
    }

    nonisolated static func json(_ value: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(value) }

    func makeHost(
        lines: @escaping @Sendable () -> [[String: Any]], calls: Calls = Calls(),
        other: (@Sendable (String, [String: Any]) -> (ok: Bool, resultJSON: String?, error: String?)?)? = nil
    ) async throws -> Host {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-1", nodeID: "node-1", displayName: "env-1",
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = bridge.openedSockets.first { $0.nodeID == "node-1" }?.socketID ?? "sock-env-1"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-1", socketID: socket, state: "connected", detail: nil)], hasMore: false
        ))
        await client.waitForDrainIdle()
        bridge.emitInboundFrame(environmentID: "env-1", socketID: socket, rawJSON: Self.json([
            "type": "phone_hello", "environmentId": "env-1", "nodeId": "node-1", "label": "env-1",
            "platform": "darwin", "scopes": ["orchestration:read", "orchestration:operate"],
        ]))
        bridge.rpcResponder = { method, params in
            calls.append(method, params)
            if method == "read_page" {
                return (true, Self.json(["type": "page", "threadId": "thr-1", "lines": lines(), "hasMore": false]), nil)
            }
            return other?(method, LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:]) ?? (true, "{}", nil)
        }
        return Host(client: client, bridge: bridge, socket: socket)
    }

    func sendCard(_ host: Host, _ extra: [String: Any], thread: String = "thr-1") {
        var card: [String: Any] = [
            "id": thread, "title": "Work", "status": "running", "activeRunId": "run_1", "appliedSeq": 9,
            "updatedAt": "2026-12-22T01:00:05Z", "createdAt": "2026-12-22T01:00:00Z", "followUpMode": "steer",
        ]
        card.merge(extra) { _, new in new }
        host.bridge.emitInboundFrame(environmentID: "env-1", socketID: host.socket, rawJSON: Self.json([
            "type": "card_changed", "subId": "cards", "card": card,
        ]))
    }

    func openThread(_ host: Host) async -> ThreadDetailViewModel {
        let vm = ThreadDetailViewModel(threadID: Self.threadID, machineID: "env-1", client: host.client)
        await vm.load()
        return vm
    }

    // MARK: Log lines

    nonisolated static func line(_ seq: Int, _ type: String, _ fields: [String: Any]) -> [String: Any] {
        var line = fields
        line["seq"] = seq
        line["type"] = type
        line["at"] = String(format: "2026-12-22T01:00:%02dZ", seq)
        return line
    }

    /// A turn that is still running, with one answer from the model.
    nonisolated static var running: [[String: Any]] {
        [
            line(1, "thread.created", ["threadId": "thr-1"]),
            line(2, "input.accepted", ["inputId": "in_1", "text": "Build it", "from": "user", "mode": "followup"]),
            line(3, "run.started", ["runId": "run_1", "inputIds": ["in_1"]]),
            line(4, "input.delivered", ["inputId": "in_1", "runId": "run_1", "as": "turn", "outcome": "accepted"]),
            line(5, "item.completed", ["runId": "run_1", "item": [
                "id": "a1", "type": "assistant_message", "text": "On it", "streaming": false,
            ]]),
        ]
    }

    nonisolated static func steerLines(read: Bool) -> [[String: Any]] {
        var lines = running + [
            line(6, "input.accepted", ["inputId": "in_2", "text": "Use Swift", "from": "user", "mode": "steer"]),
            line(7, "input.steering", ["inputId": "in_2", "runId": "run_1"]),
            line(8, "input.delivered", ["inputId": "in_2", "runId": "run_1", "as": "steer", "outcome": "accepted"]),
        ]
        if read { lines.append(line(9, "input.steer_read", ["inputId": "in_2", "runId": "run_1"])) }
        return lines
    }

    // MARK: TS-14 to TS-16 Turn control

    func testAStopPressedOnAnotherDeviceShowsStoppingHere() async throws {
        let host = try await makeHost(lines: { Self.running })
        let vm = await openThread(host)
        XCTAssertNil(vm.activeRunStopState)
        sendCard(host, ["runStop": ["runId": "run_1", "requestedAt": "2026-12-22T01:00:06Z", "background": false]])
        await vm.refreshSilently(afterSave: false)
        XCTAssertEqual(vm.activeRunStopState, .stopping)
        XCTAssertEqual(FloatingWorkingStatus.runStopStatus(for: vm)?.label, "Stopping…")
    }

    func testSteerIsNotOfferedAfterStop() async throws {
        let host = try await makeHost(lines: { Self.running })
        let vm = await openThread(host)
        vm.draftText = "Also add tests"
        XCTAssertEqual(Self.sendLabel(vm), "Steer")
        sendCard(host, ["runStop": ["runId": "run_1", "requestedAt": "2026-12-22T01:00:06Z", "background": false]])
        await vm.refreshSilently(afterSave: false)
        XCTAssertEqual(Self.sendLabel(vm), "Queue")
    }

    func testSteerIsNotOfferedWhileTheContextIsCompacted() async throws {
        let lines = Array(Self.running.prefix(1)) + [
            Self.line(2, "input.accepted", ["inputId": "in_1", "text": "/compact", "from": "user", "mode": "followup"]),
            Self.line(3, "run.started", ["runId": "run_1", "inputIds": ["in_1"]]),
            Self.line(4, "input.delivered", ["inputId": "in_1", "runId": "run_1", "as": "turn", "outcome": "accepted"]),
        ]
        nonisolated(unsafe) let served = lines
        let host = try await makeHost(lines: { served })
        let vm = await openThread(host)
        vm.draftText = "Also add tests"
        XCTAssertEqual(Self.sendLabel(vm), "Queue")
    }

    func testAThreadThatQueuesFollowUpsOffersQueueFirst() async throws {
        let host = try await makeHost(lines: { Self.running })
        let vm = await openThread(host)
        sendCard(host, ["followUpMode": "followup"])
        await vm.refreshSilently(afterSave: false)
        vm.draftText = "Also add tests"
        XCTAssertEqual(Self.sendLabel(vm), "Queue")
    }

    static func sendLabel(_ vm: ThreadDetailViewModel) -> String? {
        if case .send(let presentation) = vm.trailingControl { return presentation.label }
        return nil
    }

    // MARK: Wiring that needs no host

    static func detailSource(_ name: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/Features/Threads/Detail/\(name)"), encoding: .utf8)
    }

    func testTheScreenMountsTheMissingControls() throws {
        let bubble = try Self.detailSource("ThreadMessageComponents.swift")
        XCTAssertTrue(bubble.contains("steer: message.steer"), "TS-01: the footer gets the steer state")
        let detail = try Self.detailSource("ThreadDetailView.swift")
        XCTAssertTrue(detail.contains("keepsListAcrossRuns:"), "I12: Claude keeps its task list across runs")
        XCTAssertTrue(detail.contains("ThreadTurnNoticesView("), "TS-19, TS-21, I05, B03: the notices above the composer")
        let feed = try Self.detailSource("ThreadFeedScrollView.swift")
        XCTAssertTrue(feed.contains(".refreshable"), "TS-11: pull to refresh")
    }
}

// MARK: - TS-01 and TS-23 Steer badge

extension Build23ThreadDetailSteerSyncTests {
    func testASteeredMessageSaysSoAndSaysWhenItIsStillUnread() async throws {
        let waitingHost = try await makeHost(lines: { Self.steerLines(read: false) })
        let waiting = await openThread(waitingHost)
        let unread = try XCTUnwrap(waiting.messages.first { $0.id == "in_2" })
        XCTAssertEqual(unread.steer, .waiting)
        XCTAssertEqual(unread.steer?.label(locale: Self.en), "Steer · waiting to be read")
        XCTAssertEqual(unread.steer?.label(locale: Self.ko), "추가 지시 · 아직 안 읽음")
        XCTAssertNil(waiting.messages.first { $0.id == "in_1" }?.steer, "The message that started the turn steered nothing")

        let readHost = try await makeHost(lines: { Self.steerLines(read: true) })
        let read = await openThread(readHost)
        XCTAssertEqual(read.messages.first { $0.id == "in_2" }?.steer?.label(locale: Self.en), "Steer")
        // The feed draws its own copy of the message, so the state must reach that one too.
        let inFeed = read.feedDetail?.feed?.entries.compactMap { entry -> ThreadMessageSteer? in
            if case .message(let message) = entry, message.id == "in_2" { return message.item.steer }
            return nil
        }
        XCTAssertEqual(inFeed, [.steered(promoted: false)])
    }

    func testASteerIsNoLongerUnreadOnceItsRunEnds() {
        let ended = Self.steerLines(read: false) + [Self.line(10, "run.finished", ["runId": "run_1", "outcome": "completed"])]
        XCTAssertEqual(ThreadMessageSteer.collect(from: ended)["in_2"], .steered(promoted: false))
    }

    func testARefusedSteerIsNoSteer() {
        let refused = Self.running + [
            Self.line(6, "input.steering", ["inputId": "in_2", "runId": "run_1"]),
            Self.line(7, "input.delivered", ["inputId": "in_2", "runId": "run_1", "as": "steer", "outcome": "declined"]),
        ]
        XCTAssertNil(ThreadMessageSteer.collect(from: refused)["in_2"])
    }

    func testOnlyAReplyASteerStoppedIsMarkedCutOff() {
        let interrupted = Self.line(5, "item.completed", ["runId": "run_1", "item": [
            "id": "a1", "type": "assistant_message", "text": "On it", "status": "interrupted",
        ]])
        let steered = Array(Self.running.prefix(4)) + [interrupted] + Array(Self.steerLines(read: true).suffix(4))
        XCTAssertEqual(ThreadMessageSteer.collect(from: steered)["a1"], .cutOff)
        let stopped = Array(Self.running.prefix(4)) + [interrupted, Self.line(6, "run.finished", ["runId": "run_1", "outcome": "interrupted"])]
        XCTAssertNil(ThreadMessageSteer.collect(from: stopped)["a1"], "The person stopped this one")
    }
}

// MARK: - TS-14 to TS-22 Turn control

extension Build23ThreadDetailSteerSyncTests {
    func testAnUnansweredRemoteStopOffersForceStop() async throws {
        let host = try await makeHost(lines: { Self.running })
        let vm = await openThread(host)
        sendCard(host, ["runStop": [
            "runId": "run_1", "requestedAt": "2026-12-22T01:00:06Z", "unresponsiveAt": "2026-12-22T01:00:20Z", "background": false,
        ]])
        await vm.refreshSilently(afterSave: false)
        let status = try XCTUnwrap(FloatingWorkingStatus.runStopStatus(for: vm))
        XCTAssertEqual(status.label, "Not responding to Stop")
        XCTAssertEqual(status.action, .forceStop)
        sendCard(host, [:])
        vm.applyTurnControl()
        XCTAssertNil(vm.activeRunStopState, "The stop is over once the card no longer names it")
    }

    func testAStopForAnotherRunIsNotShown() async throws {
        let host = try await makeHost(lines: { Self.running })
        let vm = await openThread(host)
        sendCard(host, ["runStop": ["runId": "run_0", "requestedAt": "2026-12-22T01:00:06Z", "background": false]])
        vm.applyTurnControl()
        XCTAssertNil(vm.activeRunStopState)
    }

    func testACardResetDropsWhatTheHostNoLongerSays() async throws {
        let host = try await makeHost(lines: { Self.running })
        let vm = await openThread(host)
        sendCard(host, ["runStop": ["runId": "run_1", "requestedAt": "2026-12-22T01:00:06Z", "background": false]])
        vm.applyTurnControl()
        XCTAssertEqual(vm.activeRunStopState, .stopping)
        host.bridge.emitInboundFrame(environmentID: "env-1", socketID: host.socket, rawJSON: Self.json([
            "type": "cards_reset", "subId": "cards", "reason": "initial", "epoch": "e2",
        ]))
        vm.applyTurnControl()
        XCTAssertNil(vm.activeRunStopState)
    }

    func testAThreadThatCollectsFollowUpsKeepsCollecting() async throws {
        let calls = Calls()
        let host = try await makeHost(lines: { Self.running }, calls: calls)
        let vm = await openThread(host)
        sendCard(host, ["followUpMode": "collect"])
        vm.applyTurnControl()
        vm.draftText = "One more thing"
        _ = await vm.sendDraft()
        XCTAssertEqual(calls.named("send_input").last?["mode"] as? String, "collect")
    }

    func testARefusedSteerNowSaysWhyOnItsRow() async throws {
        let queued = Self.running + [Self.line(6, "input.accepted", ["inputId": "in_9", "text": "Later", "from": ["kind": "user"], "mode": "followup"])]
        nonisolated(unsafe) let lines = queued
        let host = try await makeHost(lines: { lines }, other: { method, _ in
            method == "promote_to_steer" ? (false, nil, "The turn is compacting its context.") : nil
        })
        let vm = await openThread(host)
        XCTAssertEqual(vm.hostQueuedInputs.map(\.inputID), ["in_9"])
        let sent = await vm.promoteQueuedMessageToSteer(id: "in_9")
        XCTAssertFalse(sent)
        XCTAssertEqual(vm.turnControl.steerRefusals["in_9"]?.contains("compacting"), true, "\(vm.turnControl.steerRefusals)")
        XCTAssertNil(vm.sessionActionAlert)
    }

    func testQueuedReportsWakesAndModelOverridesCannotSteer() throws {
        let report = try XCTUnwrap(ThreadQueuedInputSummary.parse([
            "inputId": "in_3", "text": "Done", "mode": "followup", "source": ["kind": "child", "threadId": "thr-2"],
        ]))
        XCTAssertFalse(report.isFromPerson)
        let wake = try XCTUnwrap(ThreadQueuedInputSummary.parse([
            "inputId": "in_4", "text": "[board wake] Board brd_1 has event 3", "mode": "followup", "source": ["kind": "system"],
        ]))
        XCTAssertFalse(wake.isFromPerson)
        let other = try XCTUnwrap(ThreadQueuedInputSummary.parse([
            "inputId": "in_5", "text": "Ask Codex", "mode": "followup", "source": ["kind": "user"], "modelOverride": ["model": "gpt"],
        ]))
        XCTAssertTrue(other.isFromPerson)
        XCTAssertTrue(other.hasModelOverride)
        XCTAssertTrue(other.replacing(text: "Edited").hasModelOverride, "An edit keeps the override")
    }

    func testTheLiveRowNamesCompactionAndTheStartingProvider() async throws {
        let starting = Array(Self.running.prefix(3))
        nonisolated(unsafe) let lines = starting
        let host = try await makeHost(lines: { lines })
        let vm = await openThread(host)
        XCTAssertTrue(vm.turnControl.isProviderStarting)
        XCTAssertEqual(vm.runState.phase, .running)
        XCTAssertFalse(vm.runState.canSteer, "There is no turn to steer yet")
        XCTAssertEqual(vm.turnStatusLabel(locale: Self.en)?.hasPrefix("Starting"), true)
        XCTAssertFalse(LiveGoatCoreClient.isProviderStarting(lines: Self.running))
    }

    func testProviderWaitUsesTheHostsCauseAttemptAndTimes() throws {
        let retrying = try XCTUnwrap(ThreadProviderWait(wire: [
            "state": "retrying", "runId": "run_1", "since": "2026-12-22T01:00:00Z", "nextRetryAt": "2026-12-22T01:00:30Z",
            "failure": ["class": "usage_limit", "message": "429"], "retry": ["attempt": 2, "maxAttempts": 5],
        ]))
        let words = ThreadProviderWaitWords(retrying, isKorean: false, formatTime: { _ in "10:00:30" })
        XCTAssertEqual(words.title, "The provider is rate limiting")
        XCTAssertEqual(words.detail, "Attempt 2 of 5 · next try at 10:00:30 · 429")
        XCTAssertNil(ThreadProviderWait(wire: ["state": "something_new", "runId": "run_1"]))
    }

    func testAnExhaustedProviderCanBeRetriedFromTheThread() async throws {
        let calls = Calls()
        let failed = Self.running + [Self.line(6, "run.finished", ["runId": "run_1", "outcome": "failed"])]
        nonisolated(unsafe) let lines = failed
        let host = try await makeHost(lines: { lines }, calls: calls)
        let vm = await openThread(host)
        sendCard(host, ["status": "failed", "activeRunId": NSNull(), "providerWait": [
            "state": "exhausted", "runId": "run_1", "since": "2026-12-22T01:00:06Z", "failure": ["class": "transport_error", "message": "Lost"],
        ]])
        vm.applyTurnControl()
        XCTAssertEqual(vm.visibleProviderWait?.state, .exhausted)
        await vm.perform(.retryProvider)
        XCTAssertEqual(calls.named("retry_thread").first?["expectedRunId"] as? String, "run_1")
    }

    func testASilenceNoticeEndsWithNewerWork() async throws {
        let host = try await makeHost(lines: { Self.running })
        let vm = await openThread(host)
        let silent: [String: Any] = ["state": "silent", "runId": "run_1", "since": "2026-12-22T01:00:05Z"]
        sendCard(host, ["providerWait": silent])
        vm.applyTurnControl()
        XCTAssertNotNil(vm.visibleProviderWait)
        sendCard(host, ["providerWait": silent.merging(["since": "2026-12-22T00:50:00Z"]) { _, new in new }])
        vm.applyTurnControl()
        XCTAssertNil(vm.visibleProviderWait, "The thread shows a message from after the silence began")
    }

    func testGoalAndPersistenceControlsReachTheHost() async throws {
        let calls = Calls()
        let host = try await makeHost(lines: { Self.running }, calls: calls)
        let vm = await openThread(host)
        sendCard(host, ["goal": ["objective": "Ship it", "status": "active", "tokensUsed": 12_000, "checks": 1], "persistencePausedRunId": "run_0"])
        vm.applyTurnControl()
        let goal = try XCTUnwrap(vm.turnControl.control.goal)
        let copy = ThreadStatusCopy(locale: Self.en)
        XCTAssertEqual(copy.state(of: goal, isWorking: true), "Pursuing goal")
        XCTAssertEqual(copy.usage(of: goal).map(\.value), ["12k", "1"])
        await vm.perform(.pauseGoal)
        XCTAssertEqual(calls.named("goal_control").first?["action"] as? String, "pause")
        await vm.perform(.resumePersistence)
        XCTAssertEqual(calls.named("persistence_control").first?["expectedRunId"] as? String, "run_0")
    }
}

// MARK: - TS-09, TS-11 and TS-12 Sync

extension Build23ThreadDetailSteerSyncTests {
    func testTheHeaderSaysWhatIsLoading() async throws {
        let host = try await makeHost(lines: { Self.running })
        let vm = ThreadDetailViewModel(threadID: Self.threadID, machineID: "env-1", client: host.client)
        XCTAssertEqual(vm.syncLabel(locale: Self.en), "Loading messages…")
        await vm.load()
        XCTAssertNil(vm.syncLabel(locale: Self.en))
        vm.opening.link = .syncing
        XCTAssertEqual(vm.syncLabel(locale: Self.en), "Syncing messages…")
        XCTAssertEqual(vm.syncLabel(locale: Self.ko), "메시지 동기화 중…")
    }

    private func connectNextDial(_ host: Host, after count: Int) -> Task<Void, Never> {
        let bridge = host.bridge
        return Task {
            for _ in 0..<200 {
                if bridge.openedSockets.count > count, let socket = bridge.openedSockets.last?.socketID {
                    bridge.triggerWake(with: NativeChangeBatch(
                        changes: [.socketStateChanged(environmentID: "env-1", socketID: socket, state: "connected", detail: nil)], hasMore: false
                    ))
                    return
                }
                try? await Task.sleep(for: .milliseconds(10))  // discipline-allow: test-fixed-sleep bounded poll
            }
        }
    }

    func testPullToRefreshRedialsAMachineThatWentAway() async throws {
        let calls = Calls()
        let host = try await makeHost(lines: { Self.running }, calls: calls)
        let vm = await openThread(host)
        host.bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-1", socketID: host.socket, state: "disconnected", detail: "1006")], hasMore: false
        ))
        await host.client.waitForDrainIdle()
        let dials = host.bridge.openedSockets.count, reads = calls.named("read_page").count
        let connect = connectNextDial(host, after: dials)
        await vm.refreshFromPull()
        await connect.value
        XCTAssertGreaterThan(host.bridge.openedSockets.count, dials, "A pull dials now and does not wait for the retry timer")
        XCTAssertGreaterThan(calls.named("read_page").count, reads)
        XCTAssertFalse(vm.isMachineOffline)
        XCTAssertFalse(vm.opening.isRequesting)
    }

    func testPullToRefreshReplacesASocketThatStoppedAnswering() async throws {
        let host = try await makeHost(lines: { Self.running })
        let responder = host.bridge.rpcResponder
        host.bridge.rpcResponder = nil
        let dials = host.bridge.openedSockets.count
        let connect = connectNextDial(host, after: dials)
        let recovered = await host.client.recoverThreadConnection(
            threadID: Self.threadID, machineID: "env-1", probeTimeout: .milliseconds(100), dialTimeout: .seconds(3)
        )
        await connect.value
        host.bridge.rpcResponder = responder
        XCTAssertTrue(recovered)
        XCTAssertTrue(host.bridge.closedSockets.contains(host.socket), "The dead socket is closed")
        XCTAssertGreaterThan(host.bridge.openedSockets.count, dials)
    }

    func testPullToRefreshKeepsASocketThatAnswers() async throws {
        let host = try await makeHost(lines: { Self.running })
        let vm = await openThread(host)
        let dials = host.bridge.openedSockets.count
        await vm.refreshFromPull()
        XCTAssertEqual(host.bridge.openedSockets.count, dials)
    }

    func testTheHostTellsWhetherAnUncertainMessageArrived() async throws {
        let accepted = Self.running + [Self.line(6, "input.accepted", [
            "inputId": "in_7", "text": "Hi", "from": ["kind": "user"], "mode": "followup", "clientRequestId": "req-7",
        ])]
        nonisolated(unsafe) let lines = accepted
        let host = try await makeHost(lines: { lines })
        _ = await openThread(host)
        XCTAssertTrue(host.client.hostAcceptedInput(threadID: Self.threadID, machineID: "env-1", clientRequestID: "req-7"))
        XCTAssertFalse(host.client.hostAcceptedInput(threadID: Self.threadID, machineID: "env-1", clientRequestID: "req-8"))
    }
}

// MARK: - B03 Workspace

extension Build23ThreadDetailSteerSyncTests {
    func testAMissingWorktreeCanStartFresh() async throws {
        let calls = Calls()
        let host = try await makeHost(lines: { Self.running }, calls: calls, other: { method, _ in
            switch method {
            case "get_thread_workspace_status":
                (true, Self.json(["threadWorkspaceStatus": [
                    "threadId": "thr-1", "state": "missing", "worktreePath": "/w", "branch": "feat", "snapshot": NSNull(), "recreatable": true,
                ]]), nil)
            case "restore_thread_workspace":
                (true, Self.json(["threadWorkspaceRestore": [
                    "threadId": "thr-1", "worktreePath": "/w2", "branch": "feat-2", "headSha": "a", "restoredFrom": "fresh", "setupScript": "none",
                ]]), nil)
            default: nil
            }
        })
        let vm = await openThread(host)
        await vm.refreshWorkspaceRecovery()
        XCTAssertTrue(vm.workspaceRecovery.needsRecovery)
        await vm.restoreWorkspace(.fresh)
        XCTAssertEqual(calls.named("restore_thread_workspace").first?["mode"] as? String, "fresh")
        XCTAssertNotNil(vm.workspaceRecovery.outcome)
    }
}
