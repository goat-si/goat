import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression suite for Build 18 P0 bugfix (`iOS-Build18-Terminal-Worktree-Cwd`):
/// Tapping Terminal inside a worktree/branch thread must resolve the thread's real worktree path
/// (or workspace root for non-worktree threads), preserve existing running session locations on attach,
/// preserve explicit staged launch `cwd` and project scripts, and include `threadId`, `terminalId`,
/// `cwd`, `worktreePath` (when non-empty), `cols`, `rows`, and `machine` (when remote) in `terminal_open`.
final class Build18TerminalWorktreeCwdTests: XCTestCase {

    override func tearDown() async throws {
        await MainActor.run { PendingTerminalLaunchStore.shared.reset() }
        try await super.tearDown()
    }

    // MARK: - Helpers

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
        machines: [(envID: String, nodeID: String, name: String)] = [("env-1", "node-1", "MacBook Pro")]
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

    private static func emitProject(
        bridge: FakeNativeClientBridge,
        envID: String,
        socketID: String,
        projectID: String,
        title: String,
        workspaceRoot: String,
        scripts: [[String: Any]] = []
    ) {
        var project: [String: Any] = [
            "id": projectID,
            "title": title,
            "workspaceRoot": workspaceRoot,
        ]
        if !scripts.isEmpty {
            project["scripts"] = scripts
        }
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "projects",
                "projects": [project],
            ])
        )
    }

    private static func emitCardsChanged(
        client: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        envID: String,
        socketID: String,
        cards: [[String: Any]]
    ) async {
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "cards_changed",
                "cards": cards,
            ])
        )
        let expectedRawIDs = Set(cards.compactMap { $0["id"] as? String })
        await waitUntilAsync {
            let liveRawIDs = Set(client.frames.liveThreads().map { HostScopedThreadID.rawThreadID(from: $0.id) })
            return expectedRawIDs.isSubset(of: liveRawIDs)
        }
    }

    private static func emitProjectAndWait(
        client: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        envID: String,
        socketID: String,
        projectID: String,
        title: String,
        workspaceRoot: String,
        scripts: [[String: Any]] = []
    ) async {
        emitProject(
            bridge: bridge,
            envID: envID,
            socketID: socketID,
            projectID: projectID,
            title: title,
            workspaceRoot: workspaceRoot,
            scripts: scripts
        )
        await waitUntilAsync {
            client.frames.catalog.liveProjects(environmentID: envID).contains(where: { $0.id == projectID })
        }
    }

    private static func worktreeCard(
        id: String,
        projectID: String = "proj-goat",
        root: String = "/Users/jun/Developer/goat",
        worktreePath: String = "/Users/jun/.goat2/worktrees/goat/b18-wt",
        branch: String = "goat2_ios_b18_terminal_worktree_cwd",
        remoteMachine: [String: Any]? = nil
    ) -> [String: Any] {
        var card: [String: Any] = [
            "id": id,
            "title": "Worktree thread",
            "projectId": projectID,
            "status": "idle",
            "workspace": [
                "mode": "worktree",
                "root": root,
                "worktreePath": worktreePath,
                "branch": branch,
                "baseRef": "goat2",
                "managed": true,
            ],
        ]
        if let remoteMachine {
            card["machine"] = remoteMachine
        }
        return card
    }

    private static func localCheckoutCard(
        id: String,
        projectID: String = "proj-goat",
        root: String = "/Users/jun/Developer/goat",
        branch: String = "goat2"
    ) -> [String: Any] {
        [
            "id": id,
            "title": "Main checkout thread",
            "projectId": projectID,
            "status": "idle",
            "workspace": [
                "mode": "local",
                "root": root,
                "worktreePath": NSNull(),
                "branch": branch,
                "baseRef": NSNull(),
                "managed": false,
            ],
        ]
    }

    // MARK: - 1. Worktree Thread Resolves `cwd = worktreePath`, `worktreePath`, and `terminalId`

    func testWorktreeThreadOpenTerminalSendsCwdWorktreePathAndTerminalId() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient()
        let sock = try XCTUnwrap(socketsByEnv["env-1"])
        await Self.emitProjectAndWait(client: client, bridge: bridge, envID: "env-1", socketID: sock, projectID: "proj-goat", title: "goat", workspaceRoot: "/Users/jun/Developer/goat")
        await Self.emitCardsChanged(client: client, bridge: bridge, envID: "env-1", socketID: sock, cards: [
            Self.worktreeCard(id: "thr-wt"),
            Self.worktreeCard(id: "thr-wt-create"),
            Self.worktreeCard(id: "thr-wt-direct"),
        ])

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "terminal_list":
                return (true, #"{"terminals":[]}"#, nil)
            case "terminal_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": (params["terminalId"] as? String) ?? "t1",
                        "threadId": (params["threadId"] as? String) ?? "thr-wt",
                        "cwd": (params["cwd"] as? String) ?? "/Users/jun",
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

        // 1a. `openTerminal(threadID:terminalID:)`
        let snap = try await client.openTerminal(threadID: "env-1::thr-wt", terminalID: "term-1")
        XCTAssertEqual(snap.sessions.first?.cwd, "/Users/jun/.goat2/worktrees/goat/b18-wt")
        let openCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let openParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(openCall.paramsJSON))
        XCTAssertEqual(openParams["threadId"] as? String, "thr-wt")
        XCTAssertEqual(openParams["terminalId"] as? String, "term-1")
        XCTAssertEqual(openParams["cwd"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")
        XCTAssertEqual(openParams["worktreePath"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")
        XCTAssertEqual(openParams["cols"] as? Int, 80)
        XCTAssertEqual(openParams["rows"] as? Int, 24)

        // 1b. `createTerminalSession(threadID:cwd:nil, title:)` on a fresh worktree thread (no prior session)
        let created = try await client.createTerminalSession(threadID: "env-1::thr-wt-create", cwd: nil, title: nil)
        XCTAssertEqual(created.cwd, "/Users/jun/.goat2/worktrees/goat/b18-wt")
        let createCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let createParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(createCall.paramsJSON))
        XCTAssertEqual(createParams["threadId"] as? String, "thr-wt-create")
        XCTAssertFalse(((createParams["terminalId"] as? String) ?? "").isEmpty, "terminal_open must include non-empty terminalId")
        XCTAssertEqual(createParams["cwd"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")
        XCTAssertEqual(createParams["worktreePath"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")

        // 1c. `openTerminal(environmentID:threadID:terminalID:cwd:nil, initialInput:nil)` on a fresh worktree thread
        _ = try await client.openTerminal(
            environmentID: "env-1",
            threadID: "thr-wt-direct",
            terminalID: "term-3",
            cwd: nil,
            initialInput: nil
        )
        let directCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let directParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(directCall.paramsJSON))
        XCTAssertEqual(directParams["threadId"] as? String, "thr-wt-direct")
        XCTAssertEqual(directParams["terminalId"] as? String, "term-3")
        XCTAssertEqual(directParams["cwd"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")
        XCTAssertEqual(directParams["worktreePath"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")
    }

    // MARK: - 2. Non-Worktree Thread Falls Back to `workspaceRoot` with `worktreePath` Omitted

    func testNonWorktreeThreadFallsBackToWorkspaceRootWithoutWorktreePath() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient()
        let sock = try XCTUnwrap(socketsByEnv["env-1"])
        await Self.emitProjectAndWait(client: client, bridge: bridge, envID: "env-1", socketID: sock, projectID: "proj-goat", title: "goat", workspaceRoot: "/Users/jun/Developer/goat")
        await Self.emitCardsChanged(client: client, bridge: bridge, envID: "env-1", socketID: sock, cards: [Self.localCheckoutCard(id: "thr-main")])

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "terminal_list":
                return (true, #"{"terminals":[]}"#, nil)
            case "terminal_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": (params["terminalId"] as? String) ?? "t1",
                        "threadId": "thr-main",
                        "cwd": (params["cwd"] as? String) ?? "/Users/jun",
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

        let snap = try await client.openTerminal(threadID: "env-1::thr-main", terminalID: "term-1")
        XCTAssertEqual(snap.sessions.first?.cwd, "/Users/jun/Developer/goat")
        let openCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(openCall.paramsJSON))
        XCTAssertEqual(params["threadId"] as? String, "thr-main")
        XCTAssertEqual(params["terminalId"] as? String, "term-1")
        XCTAssertEqual(params["cwd"] as? String, "/Users/jun/Developer/goat")
        XCTAssertNil(params["worktreePath"], "Non-worktree thread must omit worktreePath")
    }

    // MARK: - 3. Existing Running Session Location Preserved on Attach & New Shell

    @MainActor
    func testExistingRunningSessionPreservesCwdAndWorktreePathOnAttach() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient()
        let sock = try XCTUnwrap(socketsByEnv["env-1"])
        await Self.emitProjectAndWait(client: client, bridge: bridge, envID: "env-1", socketID: sock, projectID: "proj-goat", title: "goat", workspaceRoot: "/Users/jun/Developer/goat")
        await Self.emitCardsChanged(client: client, bridge: bridge, envID: "env-1", socketID: sock, cards: [Self.worktreeCard(id: "thr-wt")])

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "terminal_list":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminals": [
                        [
                            "terminalId": "t-running-1",
                            "threadId": "thr-wt",
                            "cwd": "/Users/jun/.goat2/worktrees/goat/b18-wt/apps/mobile-ios",
                            "worktreePath": "/Users/jun/.goat2/worktrees/goat/b18-wt",
                            "title": "zsh",
                            "cols": 80,
                            "rows": 24,
                            "live": true,
                        ],
                    ],
                ]), nil)
            case "terminal_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": (params["terminalId"] as? String) ?? "term-2",
                        "threadId": "thr-wt",
                        "cwd": (params["cwd"] as? String) ?? "/Users/jun",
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

        // Opening `.new` route on a thread with an existing running terminal must re-attach without `terminal_open`.
        let vm = TerminalViewModel(
            threadID: "thr-wt",
            client: client,
            environmentID: "env-1",
            target: .new
        )
        await vm.loadRoute()
        XCTAssertEqual(vm.activeSession?.sessionID, "t-running-1")
        XCTAssertEqual(vm.activeSession?.cwd, "/Users/jun/.goat2/worktrees/goat/b18-wt/apps/mobile-ios")
        XCTAssertTrue(
            bridge.recordedRPCs.filter { $0.method == "terminal_open" }.isEmpty,
            "Tapping Terminal on a thread with an existing running session must re-attach without calling terminal_open"
        )

        // Opening a second terminal (`term-2`) inherits the active running session's `cwd` and `worktreePath`.
        await vm.openSession("term-2")
        let openCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(openCall.paramsJSON))
        XCTAssertEqual(params["terminalId"] as? String, "term-2")
        XCTAssertEqual(params["cwd"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt/apps/mobile-ios")
        XCTAssertEqual(params["worktreePath"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")
    }

    // MARK: - 4. Explicit Staged Launch `cwd` & Project Script Preserved

    @MainActor
    func testExplicitStagedLaunchCwdAndProjectScriptPreserved() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient()
        let sock = try XCTUnwrap(socketsByEnv["env-1"])
        await Self.emitProjectAndWait(
            client: client,
            bridge: bridge,
            envID: "env-1",
            socketID: sock,
            projectID: "proj-goat",
            title: "goat",
            workspaceRoot: "/Users/jun/Developer/goat",
            scripts: [
                ["id": "dev", "name": "Dev", "command": "pnpm dev"],
            ]
        )
        await Self.emitCardsChanged(client: client, bridge: bridge, envID: "env-1", socketID: sock, cards: [Self.worktreeCard(id: "thr-wt")])

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "terminal_list":
                return (true, #"{"terminals":[]}"#, nil)
            case "terminal_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": (params["terminalId"] as? String) ?? "t-staged",
                        "threadId": "thr-wt",
                        "cwd": (params["cwd"] as? String) ?? "/Users/jun",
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

        // 4a. Staged launch from NewTerminalSheet preserves explicit `cwd` while also sending `worktreePath` & `terminalId`.
        PendingTerminalLaunchStore.shared.stage(
            environmentId: "env-1",
            threadId: "thr-wt",
            terminalId: "term-1-staged",
            launch: PendingTerminalLaunch(
                cwd: "/Users/jun/custom-staged-dir",
                worktreePath: nil,
                initialInput: "echo hi\r"
            )
        )
        let vm = TerminalViewModel(
            threadID: "thr-wt",
            client: client,
            environmentID: "env-1",
            target: .existing(terminalId: "term-1-staged")
        )
        await vm.loadRoute()

        let stagedCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let stagedParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(stagedCall.paramsJSON))
        XCTAssertEqual(stagedParams["threadId"] as? String, "thr-wt")
        XCTAssertEqual(stagedParams["terminalId"] as? String, "term-1-staged")
        XCTAssertEqual(stagedParams["cwd"] as? String, "/Users/jun/custom-staged-dir")
        XCTAssertEqual(stagedParams["worktreePath"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")

        // 4b. Project script on a worktree thread runs in the worktree directory with `worktreePath` & `terminalId`.
        _ = try await client.runTerminalProjectScript(threadID: "env-1::thr-wt", scriptID: "dev")
        let scriptCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let scriptParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(scriptCall.paramsJSON))
        XCTAssertEqual(scriptParams["threadId"] as? String, "thr-wt")
        XCTAssertFalse(((scriptParams["terminalId"] as? String) ?? "").isEmpty)
        XCTAssertEqual(scriptParams["cwd"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")
        XCTAssertEqual(scriptParams["worktreePath"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")
        XCTAssertEqual(scriptParams["shell"] as? [String], ["/bin/sh", "-lc", "pnpm dev"])
    }

    // MARK: - 5. Fleet Remote Worktree Thread Sends `machine`, `cwd`, `worktreePath`, `terminalId`

    func testRemoteWorktreeThreadSendsMachineCwdWorktreePathAndTerminalId() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient(machines: [("env-hub", "node-hub", "Hub")])
        let sock = try XCTUnwrap(socketsByEnv["env-hub"])
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet",
                "homeNodeId": "node-hub",
                "machines": [
                    ["status": ["machine": ["nodeId": "node-hub", "name": "Hub"], "state": "online", "enabled": true]],
                    ["penNodeId": "node-remote", "status": ["machine": ["nodeId": "node-remote", "name": "Remote Studio"], "state": "online", "enabled": true]],
                ],
            ])
        )
        await Self.waitUntilAsync {
            client.frames.catalog.fleetPeer(nodeID: "node-remote", connectedTransports: ["env-hub"]) != nil
        }
        await Self.emitCardsChanged(client: client, bridge: bridge, envID: "env-hub", socketID: sock, cards: [
            Self.worktreeCard(
                id: "thr-rem",
                root: "/srv/goat",
                worktreePath: "/srv/worktrees/feat-remote",
                branch: "feat/remote-wt",
                remoteMachine: ["nodeId": "node-remote", "name": "Remote Studio"]
            ),
        ])

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "terminal_list":
                return (true, #"{"terminals":[]}"#, nil)
            case "terminal_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": (params["terminalId"] as? String) ?? "t-rem-1",
                        "threadId": "thr-rem",
                        "cwd": (params["cwd"] as? String) ?? "/srv",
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

        _ = try await client.openTerminal(threadID: "goat2-remote:node-remote:thr-rem", terminalID: "term-1")
        let openCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        XCTAssertEqual(openCall.environmentID, "env-hub")
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(openCall.paramsJSON))
        XCTAssertEqual(params["threadId"] as? String, "thr-rem")
        XCTAssertEqual(params["terminalId"] as? String, "term-1")
        XCTAssertEqual(params["cwd"] as? String, "/srv/worktrees/feat-remote")
        XCTAssertEqual(params["worktreePath"] as? String, "/srv/worktrees/feat-remote")
        let machine = try XCTUnwrap(params["machine"] as? [String: Any])
        XCTAssertEqual(machine["nodeId"] as? String, "node-remote")
    }

    // MARK: - 6. Overflowed Raw-Card Baseline Still Resolves Worktree vs Project Root

    func testWorktreeResolvesWhenRawCardBaselineOverflows() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient()
        let sock = try XCTUnwrap(socketsByEnv["env-1"])
        await Self.emitProjectAndWait(client: client, bridge: bridge, envID: "env-1", socketID: sock, projectID: "proj-goat", title: "goat", workspaceRoot: "/Users/jun/Developer/goat")
        await Self.emitCardsChanged(client: client, bridge: bridge, envID: "env-1", socketID: sock, cards: [
            Self.worktreeCard(id: "thr-wt-overflow"),
            Self.localCheckoutCard(id: "thr-main-overflow"),
        ])
        // Simulate > 512 KiB host baseline overflow: drop raw card JSON so resolution uses CardEntry metadata + project root.
        client.frames.lock.withLock {
            client.frames.baselineRawCardJSONByEnv.removeAll()
            client.frames.baselineOverflowedEnvs.insert("env-1")
        }

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "terminal_list":
                return (true, #"{"terminals":[]}"#, nil)
            case "terminal_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": (params["terminalId"] as? String) ?? "term-1",
                        "threadId": (params["threadId"] as? String) ?? "",
                        "cwd": (params["cwd"] as? String) ?? "/Users/jun",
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

        let wtSnap = try await client.openTerminal(threadID: "env-1::thr-wt-overflow", terminalID: "term-1")
        XCTAssertEqual(wtSnap.sessions.first?.worktreePath, "/Users/jun/.goat2/worktrees/goat/b18-wt")
        let wtCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let wtParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(wtCall.paramsJSON))
        XCTAssertEqual(wtParams["cwd"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")
        XCTAssertEqual(wtParams["worktreePath"] as? String, "/Users/jun/.goat2/worktrees/goat/b18-wt")

        let mainSnap = try await client.openTerminal(threadID: "env-1::thr-main-overflow", terminalID: "term-1")
        XCTAssertNil(mainSnap.sessions.first?.worktreePath)
        let mainCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let mainParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(mainCall.paramsJSON))
        XCTAssertEqual(mainParams["cwd"] as? String, "/Users/jun/Developer/goat")
        XCTAssertNil(mainParams["worktreePath"])
    }

    // MARK: - 7. Existing Project-Checkout Session Keeps `worktreePath` Omitted

    func testExistingProjectCheckoutSessionPreservesNilWorktreePath() async throws {
        let (client, bridge, socketsByEnv) = try await Self.makeClient()
        let sock = try XCTUnwrap(socketsByEnv["env-1"])
        await Self.emitProjectAndWait(client: client, bridge: bridge, envID: "env-1", socketID: sock, projectID: "proj-goat", title: "goat", workspaceRoot: "/Users/jun/Developer/goat")
        await Self.emitCardsChanged(client: client, bridge: bridge, envID: "env-1", socketID: sock, cards: [Self.worktreeCard(id: "thr-wt")])

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "terminal_list":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminals": [
                        [
                            "terminalId": "t-main-shell",
                            "threadId": "thr-wt",
                            "cwd": "/Users/jun/Developer/goat",
                            "title": "zsh",
                            "cols": 80,
                            "rows": 24,
                            "live": true,
                        ],
                    ],
                ]), nil)
            case "terminal_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": (params["terminalId"] as? String) ?? "term-2",
                        "threadId": "thr-wt",
                        "cwd": (params["cwd"] as? String) ?? "/Users/jun",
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

        // Opening a second shell while an active running shell is explicitly in the project checkout
        // keeps cwd paired with nil worktreePath (matching RN `terminalLaunchContext.ts:84`).
        _ = try await client.openTerminal(threadID: "env-1::thr-wt", terminalID: "term-2")
        let openCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(openCall.paramsJSON))
        XCTAssertEqual(params["cwd"] as? String, "/Users/jun/Developer/goat")
        XCTAssertNil(params["worktreePath"])
    }

    // MARK: - 8. Pure `resolveTerminalOpenLocation`, Header Context & Scoped `nextOpenTerminalId`

    @MainActor
    func testTerminalHeaderShowsBranchAndWorktreeAndScopedIdsIncrement() async throws {
        // Pure RN `resolveTerminalOpenLocation` parity.
        let detailWins = LiveGoatCoreClient.resolveTerminalOpenLocation(
            terminalLocation: nil,
            activeSessionLocation: nil,
            workspaceRoot: "/repo",
            threadShellWorktreePath: "/wt/shell",
            threadDetailWorktreePath: "/wt/detail"
        )
        XCTAssertEqual(detailWins.cwd, "/wt/detail")
        XCTAssertEqual(detailWins.worktreePath, "/wt/detail")

        let shellFallback = LiveGoatCoreClient.resolveTerminalOpenLocation(
            terminalLocation: nil,
            activeSessionLocation: nil,
            workspaceRoot: "/repo",
            threadShellWorktreePath: "/wt/shell",
            threadDetailWorktreePath: nil
        )
        XCTAssertEqual(shellFallback.cwd, "/wt/shell")
        XCTAssertEqual(shellFallback.worktreePath, "/wt/shell")

        // Header subtitle shows project/worktree folder + branch clearly without breaking 2-arg callers.
        XCTAssertEqual(
            terminalHeaderSubtitle(
                projectTitle: "goat",
                cwd: "/Users/jun/.goat2/worktrees/goat/b18-wt",
                branch: "feat/b18-cwd",
                worktreePath: "/Users/jun/.goat2/worktrees/goat/b18-wt"
            ),
            "goat · feat/b18-cwd"
        )
        XCTAssertEqual(
            terminalHeaderSubtitle(
                projectTitle: nil,
                cwd: "/Users/jun/.goat2/worktrees/goat/b18-wt",
                branch: "feat/b18-cwd",
                worktreePath: "/Users/jun/.goat2/worktrees/goat/b18-wt"
            ),
            "b18-wt · feat/b18-cwd"
        )
        XCTAssertEqual(
            terminalHeaderSubtitle(
                projectTitle: "goat",
                cwd: "/Users/jun/.goat2/worktrees/goat/b18-wt",
                branch: nil,
                worktreePath: "/Users/jun/.goat2/worktrees/goat/b18-wt"
            ),
            "goat · b18-wt"
        )

        // Scoped session IDs increment cleanly instead of colliding on `term-1`.
        let scopedTerm1 = LiveTerminalSessionID.encode(environmentID: "env-1", remoteNodeID: nil, rawTerminalID: "term-1")
        XCTAssertEqual(nextOpenTerminalId(listed: [scopedTerm1], active: scopedTerm1), "term-2")

        // `TerminalViewModel` populates thread header context from `LiveGoatCoreClient`.
        let (client, bridge, socketsByEnv) = try await Self.makeClient()
        let sock = try XCTUnwrap(socketsByEnv["env-1"])
        await Self.emitProjectAndWait(client: client, bridge: bridge, envID: "env-1", socketID: sock, projectID: "proj-goat", title: "goat", workspaceRoot: "/Users/jun/Developer/goat")
        await Self.emitCardsChanged(client: client, bridge: bridge, envID: "env-1", socketID: sock, cards: [Self.worktreeCard(id: "thr-wt")])
        bridge.rpcResponder = { method, _ in
            if method == "terminal_list" {
                return (true, #"{"terminals":[]}"#, nil)
            }
            if method == "terminal_open" {
                return (true, #"{"terminal":{"terminalId":"term-1","threadId":"thr-wt","cwd":"/Users/jun/.goat2/worktrees/goat/b18-wt","title":"zsh","cols":80,"rows":24,"live":true}}"#, nil)
            }
            return (true, "{}", nil)
        }
        let vm = TerminalViewModel(threadID: "thr-wt", client: client, environmentID: "env-1", target: .new)
        await vm.loadRoute()
        XCTAssertEqual(vm.threadProjectTitle, "goat")
        XCTAssertEqual(vm.threadBranch, "goat2_ios_b18_terminal_worktree_cwd")
        XCTAssertEqual(vm.threadWorktreePath, "/Users/jun/.goat2/worktrees/goat/b18-wt")
        XCTAssertEqual(vm.activeSession?.worktreePath, "/Users/jun/.goat2/worktrees/goat/b18-wt")
    }

    // MARK: - 9. C-Gate P2 Edge Cases: Path Matching, Staged Worktree, Deterministic Active Session & Replace Preservation

    @MainActor
    func testCGateP2EdgeCasesPathMatchingStagedWorktreeAndDeterministicActiveSession() async throws {
        // 9a. `terminalPath(_:isSameOrInside:)` trailing slashes, Windows paths, and prefix collision safety.
        XCTAssertTrue(LiveGoatCoreClient.terminalPath("/wt/", isSameOrInside: "/wt"))
        XCTAssertTrue(LiveGoatCoreClient.terminalPath("/wt/sub/dir", isSameOrInside: "/wt"))
        XCTAssertFalse(LiveGoatCoreClient.terminalPath("/wt-2/sub", isSameOrInside: "/wt"))
        XCTAssertTrue(LiveGoatCoreClient.terminalPath("C:\\wt\\sub\\", isSameOrInside: "C:\\wt"))
        XCTAssertFalse(LiveGoatCoreClient.terminalPath("C:\\wt-other\\sub", isSameOrInside: "C:\\wt"))
        XCTAssertNil(terminalPathBasename("."))
        XCTAssertEqual(terminalPathBasename(".") ?? terminalPathBasename("/Users/jun/.goat2/worktrees/goat/b18-wt"), "b18-wt")

        // 9b. Staged launch with explicit non-nil `worktreePath` forwards it through `LiveGoatCoreClient`
        //     AND `resizeTerminal` preserves `worktreePath` across store dimension updates.
        let (client, bridge, socketsByEnv) = try await Self.makeClient()
        let sock = try XCTUnwrap(socketsByEnv["env-1"])
        await Self.emitProjectAndWait(client: client, bridge: bridge, envID: "env-1", socketID: sock, projectID: "proj-goat", title: "goat", workspaceRoot: "/Users/jun/Developer/goat")
        await Self.emitCardsChanged(client: client, bridge: bridge, envID: "env-1", socketID: sock, cards: [Self.localCheckoutCard(id: "thr-staged-wt")])
        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            if method == "terminal_list" {
                return (true, #"{"terminals":[]}"#, nil)
            }
            if method == "terminal_open" {
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": [
                        "terminalId": (params["terminalId"] as? String) ?? "term-1-explicit",
                        "threadId": "thr-staged-wt",
                        "cwd": (params["cwd"] as? String) ?? "/Users/jun",
                        "title": "zsh",
                        "cols": 80,
                        "rows": 24,
                        "live": true,
                    ],
                ]), nil)
            }
            return (true, "{}", nil)
        }
        PendingTerminalLaunchStore.shared.stage(
            environmentId: "env-1",
            threadId: "thr-staged-wt",
            terminalId: "term-1-explicit",
            launch: PendingTerminalLaunch(
                cwd: "/Users/jun/custom-outside",
                worktreePath: "/Users/jun/.goat2/worktrees/goat/explicit-wt"
            )
        )
        let vm = TerminalViewModel(
            threadID: "thr-staged-wt",
            client: client,
            environmentID: "env-1",
            target: .existing(terminalId: "term-1-explicit")
        )
        await vm.loadRoute()
        let openCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let openParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(openCall.paramsJSON))
        XCTAssertEqual(openParams["cwd"] as? String, "/Users/jun/custom-outside")
        XCTAssertEqual(openParams["worktreePath"] as? String, "/Users/jun/.goat2/worktrees/goat/explicit-wt")
        XCTAssertEqual(vm.activeSession?.worktreePath, "/Users/jun/.goat2/worktrees/goat/explicit-wt")

        await vm.fitTerminal(cols: 100, rows: 30)
        XCTAssertEqual(vm.activeSession?.worktreePath, "/Users/jun/.goat2/worktrees/goat/explicit-wt")

        // 9c. Deterministic `activeSessionLocation` prefers `term-1` over `term-2` regardless of dictionary order.
        let target = LiveGoatCoreClient.LiveTerminalRouteTarget(
            transportEnvironmentID: "env-1",
            wireThreadID: "thr-det",
            fullThreadID: "thr-det",
            remoteMachine: nil
        )
        for (id, cwd, wt) in [
            ("term-2", "/wt/second", "/wt/second"),
            ("term-1", "/wt/first", "/wt/first"),
            ("term-3", "/wt/third", "/wt/third"),
        ] {
            client.frames.botSettings.terminalSessions.upsert(LiveStoredTerminalSession(
                transportEnvironmentID: "env-1",
                remoteMachine: nil,
                wireThreadID: "thr-det",
                fullThreadID: "thr-det",
                rawTerminalID: id,
                item: TerminalSessionItem(
                    sessionID: id,
                    environmentID: "env-1",
                    threadID: "thr-det",
                    cwd: cwd,
                    worktreePath: wt,
                    status: .running,
                    metadata: TerminalMetadata(title: id, scrollbackLines: 0)
                )
            ))
        }
        let resolved = client.resolveThreadTerminalOpenLocation(for: target, requestedTerminalID: "term-4", explicitCwd: nil)
        XCTAssertEqual(resolved.cwd, "/wt/first")
        XCTAssertEqual(resolved.worktreePath, "/wt/first")
    }
}
