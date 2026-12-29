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

    // MARK: Wiring that needs no host

    static func detailSource(_ name: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/Features/Threads/Detail/\(name)"), encoding: .utf8)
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
}
