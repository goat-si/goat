import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Focused red-first regression & parity suite for lane `iOS-TF5-B`:
/// - `P0-10`: `createTerminalBackingThread` strips `goat2-folder:` -> `cwd` (never verbatim `projectId`).
/// - `P0-11`: Multi-machine terminal ID collision (`t1`/`t2`) never overwrites or misroutes across machines.
/// - `P0-12`: Non-active paired machine `TerminalViewModel` / `TerminalRouteScreen` routes to route `environmentID`.
/// - `P0-13`: `subscribe_terminal` unsubscribes on cancel, filters by `subId`, preserves empty `reset: true` (`terminal_clear`).
/// - `P0-14`: `reconnectTerminalSession` (`terminal_restart`) adopts new host `terminalId` and migrates queued inputs.
/// - `P1-13`: Live `terminal_resized`, `terminal_resume`, `signaled` non-fatal recovery, exit navigation, and WS-drop cursor resubscribe.
/// - `P1-14`: Fleet remote `machine` routing across all terminal RPCs, fire-and-forget frames, subscriptions, and launcher snapshot.
/// - `P1-23`: Files Browser `canWriteFiles` / `createDirectory` never falls back to `create_directory` on project scopes.
/// - `P2-7` / `P2-8`: Staged launch `onOpened` with host-assigned `terminalId`; >65,536 UTF-16 `terminal_input` chunking.
final class LiveTF5BTerminalsFilesTests: XCTestCase {

    // MARK: - Helpers

    /// Bounded cooperative wait using `Task.yield()` (no fixed sleep; zero `test-fixed-sleep` findings).
    @MainActor
    private static func waitUntil(
        timeoutSeconds: TimeInterval = 2.0,
        condition: @MainActor () -> Bool
    ) async {
        let deadline = Date().addingTimeInterval(timeoutSeconds)
        while !condition() && Date() < deadline {
            await Task.yield()
        }
    }

    private static func waitUntilAsync(
        timeoutSeconds: TimeInterval = 2.0,
        condition: @Sendable () -> Bool
    ) async {
        let deadline = Date().addingTimeInterval(timeoutSeconds)
        while !condition() && Date() < deadline {
            await Task.yield()
        }
    }

    private static func makeClient(
        machines: [(envID: String, nodeID: String, name: String)]
    ) async throws -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, socketsByEnv: [String: String]) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines(machines.map { m in
            PersistedPairedMachineRecord(
                environmentID: m.envID,
                nodeID: m.nodeID,
                displayName: m.name,
                remoteNoisePubB64: Data(repeating: 0x41, count: 32).base64EncodedString(),
                relays: [],
                direct: [],
                hostAddress: "",
                routeKindRaw: "tailscale_direct"
            )
        })
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        // Only the home machine dials on load (two-socket governor); connecting another one is an explicit user action.
        for m in machines.dropFirst() { _ = try await client.reconnectMachine(id: m.envID) }
        let envByNode = Dictionary(uniqueKeysWithValues: machines.map { ($0.nodeID, $0.envID) })
        var socketsByEnv: [String: String] = [:]
        for opened in bridge.openedSockets {
            if let env = envByNode[opened.nodeID] {
                socketsByEnv[env] = opened.socketID
            }
        }
        for m in machines {
            let sock = try XCTUnwrap(socketsByEnv[m.envID])
            bridge.emitInboundFrame(
                environmentID: m.envID,
                socketID: sock,
                rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                    "type": "phone_hello",
                    "environmentId": m.envID,
                    "nodeId": m.nodeID,
                    "label": m.name,
                    "platform": "darwin",
                    "scopes": ["filesystem:read", "filesystem:write", "terminal:read", "terminal:operate"],
                ])
            )
        }
        return (client, bridge, socketsByEnv)
    }

    // MARK: - P0-10: New Terminal Backing Thread `goat2-folder:` Stripping

    func testP0_10_createTerminalBackingThreadStripsGoat2FolderPrefixAndEmitsCwd() async throws {
        let (client, bridge, _) = try await Self.makeClient(machines: [("env-1", "node-1", "Studio")])
        bridge.rpcResponder = { method, _ in
            if method == "start_thread" {
                return (true, #"{"threadId":"thr-created-1"}"#, nil)
            }
            return (true, "{}", nil)
        }

        // 1. Folder path `goat2-folder:/work/repo` -> must send `cwd: "/work/repo"` and NO `projectId`.
        let id1 = try await client.createTerminalBackingThread(CreateTerminalBackingThreadRequest(
            environmentId: "env-1",
            threadId: "client-1",
            projectId: "goat2-folder:/work/repo",
            title: "New chat",
            modelSelection: TerminalLauncherModelSelection(instanceId: "codex-1", model: "gpt-6.1")
        ))
        XCTAssertEqual(id1, "thr-created-1")
        let call1 = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "start_thread" })
        let params1 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call1.paramsJSON))
        XCTAssertNil(params1["projectId"], "P0-10: goat2-folder: must NOT be sent as projectId")
        XCTAssertEqual(params1["cwd"] as? String, "/work/repo")

        // 2. No-project `goat2-folder:~` -> must omit both `projectId` and literal `"~"`.
        _ = try await client.createTerminalBackingThread(CreateTerminalBackingThreadRequest(
            environmentId: "env-1",
            threadId: "client-2",
            projectId: "goat2-folder:~",
            title: "New chat",
            modelSelection: TerminalLauncherModelSelection(instanceId: "codex-1", model: "gpt-6.1")
        ))
        let call2 = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "start_thread" })
        let params2 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call2.paramsJSON))
        XCTAssertNil(params2["projectId"])
        XCTAssertNil(params2["cwd"], "P0-10: goat2-folder:~ must omit cwd so host uses home dir")

        // 3. Real project ID -> keeps `projectId`.
        _ = try await client.createTerminalBackingThread(CreateTerminalBackingThreadRequest(
            environmentId: "env-1",
            threadId: "client-3",
            projectId: "proj-real-42",
            title: "New chat",
            modelSelection: TerminalLauncherModelSelection(instanceId: "codex-1", model: "gpt-6.1")
        ))
        let call3 = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "start_thread" })
        let params3 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call3.paramsJSON))
        XCTAssertEqual(params3["projectId"] as? String, "proj-real-42")
    }

    // MARK: - P0-11: Multi-Machine Terminal ID Collision (`t1`/`t2`)

    func testP0_11_multiMachineTerminalIDCollisionRoutesToExactMachine() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient(machines: [
            ("env-a", "node-a", "MacBook Pro"),
            ("env-b", "node-b", "Mac Studio"),
        ])
        let socketA = try XCTUnwrap(socketsByEnv["env-a"])
        let socketB = try XCTUnwrap(socketsByEnv["env-b"])

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            let tid = (params["threadId"] as? String) ?? "thr-x"
            switch method {
            case "terminal_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": "t1",
                        "threadId": tid,
                        "cwd": tid == "thr-a" ? "/repo-a" : "/repo-b",
                        "title": tid == "thr-a" ? "Shell A" : "Shell B",
                        "cols": 80,
                        "rows": 24,
                        "live": true,
                    ],
                ]), nil)
            case "terminal_clear", "terminal_close":
                return (true, #"{"accepted":true}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        // Open terminal `t1` on Machine A AND terminal `t1` on Machine B.
        let snapA = try await client.openTerminal(environmentID: "env-a", threadID: "thr-a", terminalID: "term-1", cwd: "/repo-a", initialInput: nil)
        let snapB = try await client.openTerminal(environmentID: "env-b", threadID: "thr-b", terminalID: "term-1", cwd: "/repo-b", initialInput: nil)

        let idA = try XCTUnwrap(snapA.activeSessionID)
        let idB = try XCTUnwrap(snapB.activeSessionID)
        XCTAssertNotEqual(idA, idB, "P0-11: Sessions with identical raw terminalId `t1` on different machines must not collide")

        // Sending input to Machine A's `t1` must hit ONLY socketA with wire `terminalId: "t1"`.
        _ = try await client.sendTerminalInput(sessionID: idA, input: "echo from-a\r")
        let inputA = try XCTUnwrap(bridge.rawFramesSent.last { $0.text.contains("echo from-a") })
        XCTAssertEqual(inputA.socketID, socketA, "P0-11: Input for Machine A's t1 must route to Machine A's socket")
        let inputAObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(inputA.text))
        XCTAssertEqual(inputAObj["terminalId"] as? String, "t1")

        // Sending input to Machine B's `t1` must hit ONLY socketB with wire `terminalId: "t1"`.
        _ = try await client.sendTerminalInput(sessionID: idB, input: "echo from-b\r")
        let inputB = try XCTUnwrap(bridge.rawFramesSent.last { $0.text.contains("echo from-b") })
        XCTAssertEqual(inputB.socketID, socketB, "P0-11: Input for Machine B's t1 must route to Machine B's socket")
        let inputBObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(inputB.text))
        XCTAssertEqual(inputBObj["terminalId"] as? String, "t1")

        // Resizing Machine A's `t1` must hit ONLY socketA.
        _ = try await client.resizeTerminal(sessionID: idA, cols: 100, rows: 30)
        let resizeA = try XCTUnwrap(bridge.rawFramesSent.last { $0.text.contains("\"terminal_resize\"") })
        XCTAssertEqual(resizeA.socketID, socketA)
        let resizeAObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(resizeA.text))
        XCTAssertEqual(resizeAObj["terminalId"] as? String, "t1")

        // Closing Machine A's `t1` must leave Machine B's `t1` intact and hit ONLY env-a!
        let remainingAfterCloseA = try await client.closeTerminalSession(sessionID: idA)
        let closeRPC = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_close" })
        XCTAssertEqual(closeRPC.environmentID, "env-a")
        XCTAssertTrue(remainingAfterCloseA.sessions.contains(where: { $0.environmentID == "env-b" }), "Closing env-a t1 must not delete env-b t1")
    }

    // MARK: - P0-12: Non-Active Paired Machine Terminal Calls Route to Route Environment

    @MainActor
    func testP0_12_nonActiveMachineTerminalViewModelRoutesToRouteEnvironment() async throws {
        let (client, bridge, _) = try await Self.makeClient(machines: [
            ("env-active", "node-active", "Active Mac"),
            ("env-secondary", "node-secondary", "Secondary Mac"),
        ])
        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            let tid = (params["threadId"] as? String) ?? ""
            switch method {
            case "terminal_list":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["terminals": []]), nil)
            case "terminal_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": "t-sec-1",
                        "threadId": tid,
                        "cwd": "/sec/repo",
                        "title": "zsh",
                        "cols": 80,
                        "rows": 24,
                        "live": true,
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        // Route targets `env-secondary` (NOT `env-active`) with raw `threadID: "thr-sec"`.
        let vm = TerminalViewModel(
            threadID: "thr-sec",
            client: client,
            environmentID: "env-secondary",
            target: .new
        )
        await vm.loadRoute()

        let listRPCs = bridge.recordedRPCs.filter { $0.method == "terminal_list" }
        XCTAssertFalse(listRPCs.isEmpty)
        XCTAssertTrue(listRPCs.allSatisfy { $0.environmentID == "env-secondary" }, "P0-12: terminal_list must route to env-secondary, not env-active")

        let openRPCs = bridge.recordedRPCs.filter { $0.method == "terminal_open" }
        XCTAssertFalse(openRPCs.isEmpty)
        XCTAssertTrue(openRPCs.allSatisfy { $0.environmentID == "env-secondary" }, "P0-12: terminal_open must route to env-secondary, not env-active")

        // Opening another session from menu must also route to `env-secondary`.
        await vm.openSession("term-2")
        let lastOpen = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        XCTAssertEqual(lastOpen.environmentID, "env-secondary")
    }

    // MARK: - P0-13: `subscribe_terminal` Unsubscribes, Filters `subId`, Preserves Empty `reset: true`

    func testP0_13_subscribeTerminalUnsubscribesAndFiltersBySubIdAndPreservesEmptyReset() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient(machines: [("env-1", "node-1", "Studio")])
        let sock = try XCTUnwrap(socketsByEnv["env-1"])
        bridge.rpcResponder = { method, _ in
            if method == "terminal_open" {
                return (true, #"{"terminal":{"terminalId":"t1","threadId":"thr-1","cwd":"/repo","title":"zsh","cols":80,"rows":24,"live":true}}"#, nil)
            }
            return (true, "{}", nil)
        }
        let opened = try await client.openTerminal(environmentID: "env-1", threadID: "thr-1", terminalID: "t1", cwd: "/repo", initialInput: nil)
        let sessionID = try XCTUnwrap(opened.activeSessionID)

        // 1. Subscribe, capture its `subId`, then cancel -> must send `unsubscribe` with matching `subId`.
        let stream1 = try await client.subscribeTerminalOutput(sessionID: sessionID)
        let subFrame1 = try XCTUnwrap(bridge.rawFramesSent.last { $0.text.contains("\"subscribe_terminal\"") })
        let subObj1 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(subFrame1.text))
        let subID1 = try XCTUnwrap(subObj1["subId"] as? String)
        XCTAssertEqual(subObj1["terminalId"] as? String, "t1")

        let consumer1 = Task {
            for try await _ in stream1 {}
        }
        await Task.yield()
        consumer1.cancel()
        _ = try? await consumer1.value
        await Self.waitUntilAsync {
            bridge.rawFramesSent.contains { raw in
                guard let obj = LiveGoatCoreClientProjections.parseJSONObject(raw.text) else { return false }
                return (obj["type"] as? String) == "unsubscribe" && (obj["subId"] as? String) == subID1
            }
        }

        let unsubFrame = bridge.rawFramesSent.first { raw in
            guard let obj = LiveGoatCoreClientProjections.parseJSONObject(raw.text) else { return false }
            return (obj["type"] as? String) == "unsubscribe" && (obj["subId"] as? String) == subID1
        }
        XCTAssertNotNil(unsubFrame, "P0-13: Cancelling subscribeTerminalOutput must send unsubscribe for subId")

        // 2. Resubscribe -> frames tagged with stale `subID1` must be ignored (no 2x duplicate output),
        //    and empty `reset: true` (`terminal_clear`) must NOT be dropped!
        let stream2 = try await client.subscribeTerminalOutput(sessionID: sessionID)
        let subFrame2 = try XCTUnwrap(bridge.rawFramesSent.last { $0.text.contains("\"subscribe_terminal\"") })
        let subObj2 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(subFrame2.text))
        let subID2 = try XCTUnwrap(subObj2["subId"] as? String)
        XCTAssertNotEqual(subID1, subID2)

        final class Collector: @unchecked Sendable {
            private let lock = NSLock()
            var chunks: [Data] = []
            func append(_ d: Data) { lock.withLock { chunks.append(d) } }
            var count: Int { lock.withLock { chunks.count } }
            var snapshot: [Data] { lock.withLock { chunks } }
        }
        let collector = Collector()
        let consumer2 = Task {
            for try await chunk in stream2 {
                collector.append(chunk)
                if collector.count >= 2 { break }
            }
        }
        await Task.yield()

        // Stale subID1 frame must be ignored.
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "terminal_output",
                "subId": subID1,
                "terminalId": "t1",
                "cursor": ["epoch": 1, "position": 5],
                "data": "STALE",
            ])
        )
        // Live subID2 empty reset (`terminal_clear`).
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "terminal_output",
                "subId": subID2,
                "terminalId": "t1",
                "cursor": ["epoch": 1, "position": 0],
                "data": "",
                "reset": true,
            ])
        )
        // Live subID2 normal output.
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "terminal_output",
                "subId": subID2,
                "terminalId": "t1",
                "cursor": ["epoch": 1, "position": 5],
                "data": "FRESH",
            ])
        )

        await Self.waitUntilAsync { collector.count >= 2 }
        consumer2.cancel()
        _ = try? await consumer2.value

        let received = collector.snapshot
        XCTAssertEqual(received.count, 2, "P0-13: Must receive empty reset signal + FRESH without STALE")
        XCTAssertTrue(received[0].isEmpty, "P0-13: Empty reset:true clear frame must be delivered, not dropped")
        XCTAssertEqual(String(data: received[1], encoding: .utf8), "FRESH")
    }

    // MARK: - P0-14: `reconnectTerminalSession` Adopts New `terminalId` & Migrates Queued Input

    @MainActor
    func testP0_14_reconnectTerminalSessionAdoptsNewHostTerminalId() async throws {
        let (client, bridge, _) = try await Self.makeClient(machines: [("env-1", "node-1", "Studio")])
        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "terminal_list":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminals": [[
                        "terminalId": "t1",
                        "threadId": "thr-1",
                        "cwd": "/repo",
                        "title": "zsh",
                        "cols": 80,
                        "rows": 24,
                        "live": true,
                    ]],
                ]), nil)
            case "terminal_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": "t1",
                        "threadId": "thr-1",
                        "cwd": "/repo",
                        "title": "zsh",
                        "cols": 80,
                        "rows": 24,
                        "live": true,
                    ],
                ]), nil)
            case "terminal_restart":
                XCTAssertEqual(params["terminalId"] as? String, "t1")
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": "t2",
                        "threadId": "thr-1",
                        "cwd": "/repo",
                        "title": "zsh",
                        "cols": 80,
                        "rows": 24,
                        "live": true,
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let vm = TerminalViewModel(threadID: "thr-1", client: client, environmentID: "env-1", target: .existing(terminalId: "t1"))
        await vm.loadRoute()
        XCTAssertEqual(vm.activeSession?.sessionID, "t1")

        // Trigger reconnect (`terminal_restart`): host allocates brand-new `t2`.
        await vm.reconnectActiveSession()
        XCTAssertEqual(vm.activeSession?.sessionID, "t2", "P0-14: TerminalViewModel must switch activeSession to restarted terminalId `t2`")
        XCTAssertFalse(vm.sessions.contains(where: { $0.sessionID == "t1" }), "P0-14: Dead terminal `t1` must be replaced by `t2`")

        // Subsequent input must go to `t2`, NEVER dead `t1`.
        _ = await vm.writeTerminal("pwd\r")
        let lastInput = try XCTUnwrap(bridge.rawFramesSent.last { $0.text.contains("pwd") })
        let lastInputObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(lastInput.text))
        XCTAssertEqual(lastInputObj["terminalId"] as? String, "t2")
    }

    // MARK: - P1-13: Live `terminal_resized`, `signaled`, `terminal_resume`, and WS Drop Cursor Resubscribe

    @MainActor
    func testP1_13_liveTerminalLifecycleResizedSignaledResumeAndWsDropCursorResubscribe() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient(machines: [("env-1", "node-1", "Studio")])
        let sock1 = try XCTUnwrap(socketsByEnv["env-1"])
        bridge.rpcResponder = { method, _ in
            switch method {
            case "terminal_list":
                return (true, #"{"terminals":[{"terminalId":"t1","threadId":"thr-1","cwd":"/repo","title":"zsh","cols":80,"rows":24,"live":true}]}"#, nil)
            case "terminal_open":
                return (true, #"{"terminal":{"terminalId":"t1","threadId":"thr-1","cwd":"/repo","title":"zsh","cols":80,"rows":24,"live":true}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let vm = TerminalViewModel(threadID: "thr-1", client: client, environmentID: "env-1", target: .existing(terminalId: "t1"))
        await vm.loadRoute()
        let sessionID = try XCTUnwrap(vm.activeSession?.sessionID)

        // Start live terminal subscription & lifecycle observation.
        let subscription = TerminalOutputSubscription()
        var receivedOutputs: [(Data, Bool)] = []
        subscription.startResilient(
            sessionID: sessionID,
            client: client,
            receive: { data, reset in
                receivedOutputs.append((data, reset))
            },
            onLifecycleEvent: { event in
                vm.applyLiveLifecycleEvent(event)
            },
            fail: { msg in vm.showOutputError(msg) }
        )

        await Self.waitUntil {
            bridge.rawFramesSent.contains { $0.text.contains("\"subscribe_terminal\"") }
        }
        let subFrame1 = try XCTUnwrap(bridge.rawFramesSent.last { $0.text.contains("\"subscribe_terminal\"") })
        let subID1 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(subFrame1.text)?["subId"] as? String)

        // 1. `terminal_resized` updates `vm.activeSession.dimensions` live.
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock1,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "terminal_resized",
                "subId": subID1,
                "terminalId": "t1",
                "cols": 132,
                "rows": 42,
                "leads": true,
            ])
        )
        await Self.waitUntil {
            vm.activeSession?.dimensions == TerminalDimensions(cols: 132, rows: 42)
        }
        XCTAssertEqual(vm.activeSession?.dimensions, TerminalDimensions(cols: 132, rows: 42), "P1-13: terminal_resized must update session dimensions live")

        // 2. Output advances cursor to epoch=3, position=512.
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock1,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "terminal_output",
                "subId": subID1,
                "terminalId": "t1",
                "cursor": ["epoch": 3, "position": 512],
                "data": "hello",
            ])
        )
        await Self.waitUntil { !receivedOutputs.isEmpty }

        // 3. `terminal_exited` with `reason: "signaled"` must NOT terminate stream or set `.exited`!
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock1,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "terminal_exited",
                "subId": subID1,
                "terminalId": "t1",
                "reason": "signaled",
                "signal": 9,
            ])
        )
        await Self.waitUntil { vm.activeSession?.status == .reconnecting }
        XCTAssertFalse(vm.exitRequested, "P1-13: signaled exit must NOT request exit")
        XCTAssertEqual(vm.activeSession?.status, .reconnecting, "P1-13: signaled exit must transition to .reconnecting while core restarts shell")

        // Follow-up `terminal_output` with `reset: true` on same subscription recovers to `.running`!
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock1,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "terminal_output",
                "subId": subID1,
                "terminalId": "t1",
                "cursor": ["epoch": 4, "position": 128],
                "data": "new-shell$ ",
                "reset": true,
            ])
        )
        await Self.waitUntil { vm.activeSession?.status == .running }
        XCTAssertEqual(vm.activeSession?.status, .running, "P1-13: reset:true replay after signaled must recover session to .running")
        XCTAssertTrue(receivedOutputs.contains(where: { String(data: $0.0, encoding: .utf8) == "new-shell$ " && $0.1 == true }))

        // 4. Simulate WS disconnect + reconnect -> subscription must resubscribe with `after: { epoch: 4, position: 128 }`!
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-1", socketID: sock1, state: "disconnected", detail: "eof")],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        await Self.waitUntil { vm.activeSession?.status == .reconnecting }

        // Reconnect socket & emit `phone_hello`.
        _ = try await client.reconnectMachine(id: "env-1")
        let sock2 = try XCTUnwrap(bridge.openedSockets.last { $0.nodeID == "node-1" }?.socketID)
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock2,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "environmentId": "env-1",
                "nodeId": "node-1",
                "label": "Studio",
                "scopes": ["terminal:read", "terminal:operate"],
            ])
        )

        await Self.waitUntil {
            bridge.rawFramesSent.filter { $0.text.contains("\"subscribe_terminal\"") }.count >= 2
        }
        let subFrames = bridge.rawFramesSent.filter { $0.text.contains("\"subscribe_terminal\"") }
        XCTAssertGreaterThanOrEqual(subFrames.count, 2, "P1-13: WS drop + reconnect must automatically resubscribe")
        let resubObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(subFrames.last!.text))
        let afterObj = try XCTUnwrap(resubObj["after"] as? [String: Any], "P1-13: Resubscribe after WS drop must send `after` cursor")
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(afterObj["epoch"]), 4)
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(afterObj["position"]), 128)
        let subID2 = try XCTUnwrap(resubObj["subId"] as? String)

        // 5. `terminal_resume` updates cursor & keeps session running; permanent `terminal_exited` triggers exitRequested.
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock2,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "terminal_resume",
                "subId": subID2,
                "terminalId": "t1",
                "cursor": ["epoch": 4, "position": 128],
                "resumed": true,
            ])
        )
        await Self.waitUntil {
            vm.activeSession?.cursor == TerminalCursor(epoch: 4, byteOffset: 128)
        }
        XCTAssertEqual(vm.activeSession?.cursor, TerminalCursor(epoch: 4, byteOffset: 128))
        XCTAssertEqual(vm.activeSession?.status, .running)

        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock2,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "terminal_exited",
                "subId": subID2,
                "terminalId": "t1",
                "reason": "exited",
                "exitCode": 0,
            ])
        )
        await Self.waitUntil { vm.exitRequested }
        XCTAssertTrue(vm.exitRequested, "P1-13: Permanent terminal_exited must request exit when no other live terminal exists")

        subscription.cancel()
    }

    // MARK: - P1-14: Fleet Remote `machine` Routing Across All Terminal RPCs & Launcher

    func testP1_14_fleetRemoteMachineRoutingAcrossAllTerminalRPCsAndLauncher() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient(machines: [("env-hub", "node-hub", "Hub Mac")])
        let hubSock = try XCTUnwrap(socketsByEnv["env-hub"])

        // Seed Fleet peer `cc-05` + relayed remote thread `goat2-remote:cc-05:thr-rem` on hub socket.
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: hubSock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet",
                "homeNodeId": "node-hub",
                "machines": [
                    ["status": ["machine": ["nodeId": "node-hub", "name": "Hub Mac"], "state": "online", "enabled": true]],
                    ["penNodeId": "cc-05", "status": ["machine": ["nodeId": "cc-05", "name": "Linux Worker"], "state": "online", "enabled": true]],
                ],
            ])
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: hubSock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-rem",
                    "kind": "thread",
                    "title": "Remote Linux Build",
                    "status": "idle",
                    "updatedAt": "2026-12-20T09:00:00Z",
                    "machine": ["nodeId": "cc-05", "name": "Linux Worker"],
                    "engine": ["providerInstanceId": "codex", "cwd": "/srv/app"],
                ],
            ])
        )

        // 1. Launcher snapshot must expose remote peer `cc-05` AND remote thread `remoteMachineNodeId == "cc-05"`.
        let launcher = try await client.loadTerminalLauncherSnapshot()
        let expectedRemoteKey = TerminalLauncherLogic.remoteMachineKey(environmentId: "env-hub", nodeId: "cc-05")
        XCTAssertTrue(
            launcher.machines.contains(where: { $0.id == expectedRemoteKey && $0.nodeId == "cc-05" && $0.transportEnvironmentId == "env-hub" && $0.isAwake }),
            "P1-14: loadTerminalLauncherSnapshot must include Fleet remote peer cc-05"
        )
        XCTAssertTrue(
            launcher.threads.contains(where: { $0.remoteMachineNodeId == "cc-05" && $0.environmentId == "env-hub" }),
            "P1-14: loadTerminalLauncherSnapshot must populate remoteMachineNodeId on relayed threads"
        )

        bridge.rpcResponder = { method, _ in
            switch method {
            case "terminal_list":
                return (true, #"{"terminals":[]}"#, nil)
            case "terminal_open":
                return (true, #"{"terminal":{"terminalId":"t-rem-1","threadId":"thr-rem","cwd":"/srv/app","title":"bash","cols":80,"rows":24,"live":true}}"#, nil)
            case "terminal_restart":
                return (true, #"{"terminal":{"terminalId":"t-rem-2","threadId":"thr-rem","cwd":"/srv/app","title":"bash","cols":80,"rows":24,"live":true}}"#, nil)
            case "terminal_clear", "terminal_close":
                return (true, #"{"accepted":true}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let remoteThread = "env-hub::goat2-remote:cc-05:thr-rem"

        // 2. `terminal_list`, `terminal_open`, `subscribe_terminal`, `terminal_input`, `terminal_resize`,
        //    `terminal_clear`, `terminal_restart`, `terminal_close` must ALL forward `machine` + stripped `threadId`!
        _ = try await client.loadTerminalSnapshot(threadID: remoteThread)
        let opened = try await client.openTerminal(
            environmentID: "env-hub",
            threadID: "goat2-remote:cc-05:thr-rem",
            terminalID: "term-1",
            cwd: "/srv/app",
            initialInput: nil
        )
        let remSessionID = try XCTUnwrap(opened.activeSessionID)

        let stream = try await client.subscribeTerminalOutput(sessionID: remSessionID)
        let subTask = Task { for try await _ in stream {} }
        await Task.yield()

        _ = try await client.sendTerminalInput(sessionID: remSessionID, input: "uname -a\r")
        _ = try await client.resizeTerminal(sessionID: remSessionID, cols: 120, rows: 35)
        _ = try await client.clearTerminalScrollback(sessionID: remSessionID)
        let restarted = try await client.reconnectTerminalSession(sessionID: remSessionID)
        _ = try await client.closeTerminalSession(sessionID: restarted.sessionID)

        subTask.cancel()
        _ = try? await subTask.value

        func assertRemoteMachineAndThread(_ dict: [String: Any], label: String) {
            let machine = dict["machine"] as? [String: Any]
            XCTAssertEqual(machine?["nodeId"] as? String, "cc-05", "\(label) missing machine.nodeId")
            XCTAssertEqual(dict["threadId"] as? String, "thr-rem", "\(label) must send stripped raw threadId")
        }

        for rpcName in ["terminal_list", "terminal_open", "terminal_clear", "terminal_restart", "terminal_close"] {
            let call = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == rpcName }, "Missing RPC \(rpcName)")
            XCTAssertEqual(call.environmentID, "env-hub")
            let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON))
            assertRemoteMachineAndThread(params, label: rpcName)
        }
        for rawType in ["subscribe_terminal", "terminal_input", "terminal_resize"] {
            let raw = try XCTUnwrap(bridge.rawFramesSent.last { $0.text.contains("\"\(rawType)\"") }, "Missing frame \(rawType)")
            let obj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(raw.text))
            assertRemoteMachineAndThread(obj, label: rawType)
        }
    }

    // MARK: - P1-23: Files Browser `createDirectory` Never Calls `create_directory` on Project Scope

    @MainActor
    func testP1_23_filesBrowserCreateDirectoryNeverSendsCreateDirectoryOnProjectScope() async throws {
        let (client, bridge, _) = try await Self.makeClient(machines: [("env-1", "node-1", "Studio")])
        bridge.rpcResponder = { method, _ in
            if method == "workspace_create_directory" {
                return (true, #"{"workspaceDirectoryCreated":{"relativePath":"src/new-dir"}}"#, nil)
            }
            return (false, nil, "protected_location")
        }

        // 1. Project-only scope (no threadId): `canWriteFiles` MUST be `false`, `createDirectory` MUST NOT send `create_directory`!
        let projectScope = FilesScope(environmentId: "env-1", threadId: nil, projectId: "proj-1", cwd: "/Users/jun/Developer/goat")
        let canWriteProject = try await client.canWriteFiles(scope: projectScope)
        XCTAssertFalse(canWriteProject, "P1-23: Project-only scope without threadId must not report canWriteFiles=true")

        let projectVM = FilesBrowserViewModel(scope: projectScope, client: client)
        await projectVM.loadWriteCapability()
        XCTAssertFalse(projectVM.canWriteFiles, "P1-23: FilesBrowserViewModel must keep canWriteFiles=false on project scopes")

        do {
            try await client.createDirectory(scope: projectScope, path: "docs/test")
            XCTFail("P1-23: createDirectory on project-only scope must refuse without calling create_directory")
        } catch let refusal as GoatFolderRefusal {
            XCTAssertFalse(refusal.reason.isEmpty)
        }
        XCTAssertFalse(
            bridge.recordedRPCs.contains(where: { $0.method == "create_directory" }),
            "P1-23: Files Browser createDirectory must NEVER send Add-Project `create_directory` RPC"
        )

        // 2. Thread scope: `canWriteFiles` is `true`, `createDirectory` sends `workspace_create_directory`.
        let threadScope = FilesScope(environmentId: "env-1", threadId: "env-1::thr-1", projectId: "proj-1", cwd: "/Users/jun/Developer/goat")
        let canWriteThread = try await client.canWriteFiles(scope: threadScope)
        XCTAssertTrue(canWriteThread)
        try await client.createDirectory(scope: threadScope, path: "src/new-dir")
        let createCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "workspace_create_directory" })
        let createParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(createCall.paramsJSON))
        XCTAssertEqual(createParams["threadId"] as? String, "thr-1")
        XCTAssertEqual(createParams["relativePath"] as? String, "src/new-dir")
    }

    // MARK: - P2-7 & P2-8: Staged Launch Host-Assigned ID Commit + Large Paste Chunking

    @MainActor
    func testP2_7_stagedLaunchCommitsOnOpenedWhenHostAssignsDifferentTerminalId() async throws {
        PendingTerminalLaunchStore.shared.reset()
        defer { PendingTerminalLaunchStore.shared.reset() }

        let (client, bridge, _) = try await Self.makeClient(machines: [("env-1", "node-1", "Studio")])
        bridge.rpcResponder = { method, _ in
            switch method {
            case "terminal_list":
                return (true, #"{"terminals":[]}"#, nil)
            case "terminal_open":
                // Host ignores client-staged "term-1-uuid" and returns host-assigned "t7"!
                return (true, #"{"terminal":{"terminalId":"t7","threadId":"thr-1","cwd":"/work/app","title":"zsh","cols":80,"rows":24,"live":true}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        var openedCount = 0
        PendingTerminalLaunchStore.shared.stage(
            environmentId: "env-1",
            threadId: "thr-1",
            terminalId: "term-1-uuid",
            launch: PendingTerminalLaunch(
                cwd: "/work/app",
                worktreePath: nil,
                initialInput: "cd ~\r",
                onOpened: { openedCount += 1 }
            )
        )

        let vm = TerminalViewModel(
            threadID: "thr-1",
            client: client,
            environmentID: "env-1",
            target: .existing(terminalId: "term-1-uuid")
        )
        await vm.loadRoute()
        XCTAssertEqual(vm.activeSession?.sessionID, "t7")
        XCTAssertEqual(openedCount, 1, "P2-7: Staged launch onOpened must commit even when host returns host-assigned terminalId `t7`")
    }

    func testP2_8_largeTerminalInputSplitsIntoBoundedUtf16Chunks() async throws {
        let (client, bridge, _) = try await Self.makeClient(machines: [("env-1", "node-1", "Studio")])
        bridge.rpcResponder = { method, _ in
            if method == "terminal_open" {
                return (true, #"{"terminal":{"terminalId":"t1","threadId":"thr-1","cwd":"/repo","title":"zsh","cols":80,"rows":24,"live":true}}"#, nil)
            }
            return (true, "{}", nil)
        }
        let opened = try await client.openTerminal(environmentID: "env-1", threadID: "thr-1", terminalID: "t1", cwd: "/repo", initialInput: nil)
        let sessionID = try XCTUnwrap(opened.activeSessionID)

        // 70,000 ASCII chars + surrogate-pair emoji boundary -> exceeds TERMINAL_INPUT_MAX_UTF16 (65,536).
        let huge = String(repeating: "a", count: 65_535) + "🚀" + String(repeating: "b", count: 5_000)
        _ = try await client.sendTerminalInput(sessionID: sessionID, input: huge)

        let inputFrames = bridge.rawFramesSent.compactMap { frame -> String? in
            guard let obj = LiveGoatCoreClientProjections.parseJSONObject(frame.text),
                  (obj["type"] as? String) == "terminal_input" else { return nil }
            return obj["data"] as? String
        }
        XCTAssertGreaterThanOrEqual(inputFrames.count, 2, "P2-8: >65,536 UTF-16 input must be split across frames")
        for chunk in inputFrames {
            XCTAssertLessThanOrEqual(chunk.utf16.count, 65_536)
            XCTAssertFalse(chunk.isEmpty)
        }
        XCTAssertEqual(inputFrames.joined(), huge, "P2-8: Chunks must reassemble losslessly without splitting surrogate pairs")
    }

    // MARK: - C-Gate R1 Regressions (Fresh-Attach Cursor, Exit/Restart Races, Malformed Host Frames)

    @MainActor
    func testCGateR1_freshReopenOmitsAfterCursorWhileTransportDropResubscribeSendsAfter() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient(machines: [("env-1", "node-1", "Studio")])
        let sock = try XCTUnwrap(socketsByEnv["env-1"])
        bridge.rpcResponder = { method, _ in
            if method == "terminal_open" {
                return (true, #"{"terminal":{"terminalId":"t1","threadId":"thr-1","cwd":"/repo","title":"zsh","cols":80,"rows":24,"live":true}}"#, nil)
            }
            return (true, "{}", nil)
        }
        let opened = try await client.openTerminal(environmentID: "env-1", threadID: "thr-1", terminalID: "t1", cwd: "/repo", initialInput: nil)
        let sessionID = try XCTUnwrap(opened.activeSessionID)

        // Mount #1: receive output advancing saved cursor to epoch=7, position=400, then unmount.
        let sub1 = TerminalOutputSubscription()
        var firstOutputs = 0
        sub1.startResilient(
            sessionID: sessionID,
            client: client,
            receive: { _, _ in firstOutputs += 1 },
            onLifecycleEvent: { _ in },
            fail: { _ in }
        )
        await Self.waitUntil { bridge.rawFramesSent.contains { $0.text.contains("\"subscribe_terminal\"") } }
        let frame1 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(bridge.rawFramesSent.last { $0.text.contains("\"subscribe_terminal\"") }!.text))
        XCTAssertNil(frame1["after"], "Initial mount must omit `after`")
        let subID1 = try XCTUnwrap(frame1["subId"] as? String)
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "terminal_output",
                "subId": subID1,
                "terminalId": "t1",
                "cursor": ["epoch": 7, "position": 400],
                "data": "history-line\r\n",
            ])
        )
        await Self.waitUntil { firstOutputs >= 1 }
        sub1.cancel()

        // Mount #2 (reopen / switch back into fresh empty surface): MUST omit `after` so host replays scrollback!
        let sub2 = TerminalOutputSubscription()
        sub2.startResilient(
            sessionID: sessionID,
            client: client,
            receive: { _, _ in },
            onLifecycleEvent: { _ in },
            fail: { _ in }
        )
        await Self.waitUntil { bridge.rawFramesSent.filter { $0.text.contains("\"subscribe_terminal\"") }.count >= 2 }
        let frame2 = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(bridge.rawFramesSent.last { $0.text.contains("\"subscribe_terminal\"") }!.text))
        XCTAssertNil(frame2["after"], "C-Gate P0: Fresh reopen/switch-back must omit `after` so host replays buffer into new view")
        sub2.cancel()
    }

    @MainActor
    func testCGateR1_realHostStatusExitedBeforeSignaledAndMultiTerminalExitAndRestartKilledRace() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient(machines: [("env-1", "node-1", "Studio")])
        let sock = try XCTUnwrap(socketsByEnv["env-1"])
        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "terminal_list":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminals": [
                        ["terminalId": "t1", "threadId": "thr-1", "cwd": "/repo", "title": "Term 1", "cols": 80, "rows": 24, "live": true],
                        ["terminalId": "t2", "threadId": "thr-1", "cwd": "/repo", "title": "Term 2", "cols": 80, "rows": 24, "live": true],
                    ],
                ]), nil)
            case "terminal_open":
                let tid = (params["threadId"] as? String) ?? "thr-1"
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": ["terminalId": "t1", "threadId": tid, "cwd": "/repo", "title": "Term 1", "cols": 80, "rows": 24, "live": true],
                ]), nil)
            case "terminal_restart":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": ["terminalId": "t3", "threadId": "thr-1", "cwd": "/repo", "title": "Term 1", "cols": 80, "rows": 24, "live": true],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let vm = TerminalViewModel(threadID: "thr-1", client: client, environmentID: "env-1", target: .existing(terminalId: "t2"))
        await vm.loadRoute()
        XCTAssertEqual(vm.activeSession?.sessionID, "t2")

        // 1. Real host `exit_with_status` sends `terminal_status(exited)` immediately BEFORE `terminal_exited(signaled)`.
        vm.applyLiveLifecycleEvent(.statusChanged(status: .exited, exitCode: nil), forSessionID: "t2")
        vm.applyLiveLifecycleEvent(.statusChanged(status: .reconnecting, exitCode: nil), forSessionID: "t2")
        await Task.yield()
        XCTAssertEqual(vm.activeSession?.sessionID, "t2", "terminal_status(exited) before signaled must NOT navigate away")
        XCTAssertFalse(vm.exitRequested)
        vm.applyLiveLifecycleEvent(.statusChanged(status: .running, exitCode: nil), forSessionID: "t2")
        XCTAssertEqual(vm.activeSession?.status, .running)

        // 2. Permanent exit of `t2` while `t1` is live switches to `t1`; a second/stale exit for `t2` MUST NOT exit `t1`!
        vm.applyLiveLifecycleEvent(.statusChanged(status: .exited, exitCode: 0), forSessionID: "t2")
        vm.applyLiveLifecycleEvent(.exited(reason: "exited", exitCode: 0), forSessionID: "t2")
        await Self.waitUntil { vm.activeSession?.sessionID == "t1" }
        XCTAssertEqual(vm.activeSession?.sessionID, "t1")
        XCTAssertFalse(vm.exitRequested)

        // Late/stale exit event for `t2` must be ignored now that `t1` is active.
        vm.applyLiveLifecycleEvent(.exited(reason: "exited", exitCode: 0), forSessionID: "t2")
        await Task.yield()
        XCTAssertEqual(vm.activeSession?.sessionID, "t1")
        XCTAssertFalse(vm.exitRequested)

        // 3. Stale `killed` delivered for old `t1` after `terminal_restart` moved to `t3` must NOT mark `t3` exited!
        await vm.reconnectActiveSession()
        XCTAssertEqual(vm.activeSession?.sessionID, "t3")
        vm.applyLiveLifecycleEvent(.exited(reason: "killed", exitCode: nil), forSessionID: "t1")
        await Task.yield()
        XCTAssertEqual(vm.activeSession?.sessionID, "t3")
        XCTAssertEqual(vm.activeSession?.status, .running)
        XCTAssertFalse(vm.exitRequested)
        _ = sock
    }

    @MainActor
    func testCGateR1_malformedEmptyTerminalIdThrowsInsteadOfCrashingAndErrorFrameFailsSubscription() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient(machines: [("env-1", "node-1", "Studio")])
        let sock = try XCTUnwrap(socketsByEnv["env-1"])

        // 1. Empty `terminalId` in `terminal_open` with empty fallback throws cleanly instead of crashing.
        bridge.rpcResponder = { method, _ in
            switch method {
            case "terminal_open":
                return (true, #"{"terminal":{"terminalId":""}}"#, nil)
            case "terminal_restart":
                return (true, #"{}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }
        do {
            _ = try await client.openTerminal(environmentID: "env-1", threadID: "thr-1", terminalID: "", cwd: "/repo", initialInput: nil)
            XCTFail("Expected rpcFailure on empty host terminalId")
        } catch let err as GoatCoreError {
            if case .rpcFailure = err { } else { XCTFail("Unexpected error: \(err)") }
        }

        // 2. Missing `terminal` in `terminal_restart` throws cleanly instead of keeping dead terminalId.
        do {
            _ = try await client.reconnectTerminalSession(sessionID: "t1")
            XCTFail("Expected rpcFailure when host omits restarted terminal summary")
        } catch let err as GoatCoreError {
            if case .rpcFailure = err { } else { XCTFail("Unexpected error: \(err)") }
        }

        // 3. Subscription-scoped `HostFrame::Error` fails the matching terminal stream cleanly.
        bridge.rpcResponder = { _, _ in
            (true, #"{"terminal":{"terminalId":"t9","threadId":"thr-1","cwd":"/repo","title":"zsh","cols":80,"rows":24,"live":true}}"#, nil)
        }
        let opened = try await client.openTerminal(environmentID: "env-1", threadID: "thr-1", terminalID: "t9", cwd: "/repo", initialInput: nil)
        let sessionID = try XCTUnwrap(opened.activeSessionID)
        let sub = TerminalOutputSubscription()
        var capturedError: String?
        sub.startResilient(
            sessionID: sessionID,
            client: client,
            receive: { _, _ in },
            onLifecycleEvent: { _ in },
            fail: { capturedError = $0 }
        )
        await Self.waitUntil { bridge.rawFramesSent.contains { $0.text.contains("\"subscribe_terminal\"") } }
        let subFrame = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(bridge.rawFramesSent.last { $0.text.contains("\"subscribe_terminal\"") }!.text))
        let subID = try XCTUnwrap(subFrame["subId"] as? String)
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "error",
                "subId": subID,
                "error": ["code": "unavailable", "reason": "core_disconnected", "message": "Terminal core permanently disconnected."],
            ])
        )
        await Self.waitUntil { capturedError != nil }
        XCTAssertEqual(capturedError, "Terminal core permanently disconnected.")
        sub.cancel()
    }
}
