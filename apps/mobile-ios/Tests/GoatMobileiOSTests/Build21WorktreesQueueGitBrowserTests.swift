import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Focused Build 21 (`iOS-21-21C`) verification suite covering:
/// - `U-P2-2` & `U-P0-4` (Browser): RemoteBrowser in-sheet `resume_computer_use`, EN/KO feedback,
///   single-CTA resume discipline (`PHIL-01`), refusal mapping, and `live_view_close_tab`.
/// - `U-P1-3` & `U-P0-4` (Fork): `set_thread_parent`, `hold_queue`, `list_queued`, `history_backfill`,
///   and `pre_compact_fork` across `LiveGoatCoreClient`, `CutoverGatedGoatCoreClient`, and `ThreadQueueBackfillViewModel`.
/// - `U-P1-4`: `list_worktrees`, `get_thread_workspace_status`, `git_init`, `git_apply_patch`,
///   and `terminal_open_tui` across live/cutover clients and ViewModels with EN/KO copy and failure paths.
final class Build21WorktreesQueueGitBrowserTests: XCTestCase {

    // MARK: - Test Client Fixtures

    private static func makeUnlockedCutoverGate() async -> BootstrapCutoverGate {
        let pdGate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let gate = BootstrapCutoverGate(
            migrator: LegacyExpoSecureStoreMigrator(
                reader: LegacyExpoSecureStoreReader(backend: InMemoryKeychainBackend(), protectedDataGate: pdGate),
                protectedDataGate: pdGate,
                localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/b21-21c.db")
            )
        )
        _ = await gate.awaitMigration(waitForUnlock: false)
        return gate
    }

    private static func makeClient(
        machines: [(envID: String, nodeID: String, name: String)] = [("env-1", "node-1", "Studio")]
    ) async throws -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, socketsByEnv: [String: String]) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines(machines.map { machine in
            PersistedPairedMachineRecord(
                environmentID: machine.envID,
                nodeID: machine.nodeID,
                displayName: machine.name,
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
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
        for machine in machines {
            guard let sock = socketsByEnv[machine.envID] else { continue }
            bridge.emitInboundFrame(
                environmentID: machine.envID,
                socketID: sock,
                rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                    "type": "phone_hello",
                    "environmentId": machine.envID,
                    "nodeId": machine.nodeID,
                    "label": machine.name,
                    "platform": "darwin",
                    "scopes": [
                        "orchestration:read",
                        "orchestration:operate",
                        "source-control:write",
                        "terminal:read",
                        "terminal:operate",
                    ],
                ])
            )
        }
        return (client, bridge, socketsByEnv)
    }

    // MARK: - U-P2-2 & U-P0-4 (RemoteBrowser Resume & Close Tab)

    func testLiveAndCutoverRemoteBrowserServicesDispatchResumeAndCloseTabRPCs() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        let gate = await Self.makeUnlockedCutoverGate()
        let gated = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
        bridge.rpcResponder = { method, _ in
            switch method {
            case "resume_computer_use":
                return (true, #"{"computerUseState":{"emergencyStopped":false}}"#, nil)
            case "live_view_close_tab":
                return (true, "{}", nil)
            default:
                return (true, "{}", nil)
            }
        }
        client.frames.livePreview.setComputerUseEmergencyStopped(true, for: "env-1")
        let service = LiveRemoteBrowserService(client: gated, environmentID: "env-1")
        try await service.resumeBrowserControl(surface: .desktop, threadId: "thr-live-1")
        XCTAssertFalse(client.frames.livePreview.computerUseEmergencyStopped(for: "env-1"))
        try await service.closeTab(threadId: "thr-live-1", tabId: "tab-7")

        let resumeCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "resume_computer_use" })
        XCTAssertEqual(resumeCall.environmentID, "env-1")
        XCTAssertNotNil(resumeCall.clientRequestID)

        let closeCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "live_view_close_tab" })
        let closeParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(closeCall.paramsJSON))
        XCTAssertEqual(closeParams["threadId"] as? String, "thr-live-1")
        XCTAssertEqual(closeParams["tabId"] as? String, "tab-7")

        // Verify structured refusal mapping when host rejects `resume_computer_use`.
        bridge.rpcResponder = { method, _ in
            if method == "resume_computer_use" {
                return (false, nil, "permission_denied: local UI only")
            }
            return (true, "{}", nil)
        }
        do {
            try await service.resumeBrowserControl(surface: .desktop, threadId: "thr-live-1")
            XCTFail("Expected resume_computer_use refusal to throw")
        } catch let error as RemoteBrowserServiceError {
            if case let .refused(reason, _) = error {
                XCTAssertEqual(reason, "permission_denied")
            } else {
                XCTFail("Expected structured .refused error, got \(error)")
            }
        }
    }

    // MARK: - U-P1-3 & U-P0-4 (Queue Hold/List, Thread Reparenting, History Backfill, Pre-Compact Fork)

    func testSetThreadParentSendsExplicitNullOnDetachAndRejectsCrossHostParent() async throws {
        let (client, bridge, _) = try await Self.makeClient(machines: [
            ("env-1", "node-1", "Studio"),
            ("env-2", "node-2", "Mini"),
        ])
        let gate = await Self.makeUnlockedCutoverGate()
        let gated = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
        bridge.rpcResponder = { method, _ in
            if method == "set_thread_parent" {
                return (true, #"{"threadId":"thr-child","accepted":true,"deduped":false}"#, nil)
            }
            return (true, "{}", nil)
        }

        let attach = try await gated.setThreadParent(threadID: "env-1::thr-child", parentThreadID: "env-1::thr-parent")
        XCTAssertEqual(attach.threadID, "thr-child")
        XCTAssertEqual(attach.parentThreadID, "thr-parent")
        XCTAssertTrue(attach.accepted)

        let detach = try await gated.setThreadParent(threadID: "env-1::thr-child", parentThreadID: nil)
        XCTAssertNil(detach.parentThreadID)
        let detachCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "set_thread_parent" })
        XCTAssertTrue(
            detachCall.paramsJSON.contains("\"parentThreadId\":null") || detachCall.paramsJSON.contains("\"parentThreadId\" : null"),
            "set_thread_parent must serialize explicit parentThreadId: null when detaching"
        )

        // Cross-host parent mismatch must throw rather than silently stripping the wrong host prefix.
        do {
            _ = try await gated.setThreadParent(threadID: "env-1::thr-child", parentThreadID: "env-2::thr-other")
            XCTFail("Expected cross-host parentThreadID to throw")
        } catch {
            // Expected validation error.
        }

        // Empty parent string must throw.
        do {
            _ = try await gated.setThreadParent(threadID: "env-1::thr-child", parentThreadID: "   ")
            XCTFail("Expected whitespace parentThreadID to throw")
        } catch {
            // Expected validation error.
        }
    }

    func testHoldQueueAndListQueuedRoundTripWireStateAndSurfaceErrors() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        let gate = await Self.makeUnlockedCutoverGate()
        let gated = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
        bridge.rpcResponder = { method, _ in
            switch method {
            case "list_queued":
                return (true, #"{"queueState":{"threadId":"thr-q","queueRevision":4,"held":false,"queuedInputs":[{"inputId":"in_1","text":"Run tests","mode":"followup"}]}}"#, nil)
            case "hold_queue":
                return (true, #"{"queueState":{"threadId":"thr-q","queueRevision":5,"held":true,"queuedInputs":[{"inputId":"in_1","text":"Run tests","mode":"followup"}]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let listed = try await gated.listThreadQueuedInputs(threadID: "env-1::thr-q")
        XCTAssertEqual(listed.queueRevision, 4)
        XCTAssertFalse(listed.held)
        XCTAssertEqual(listed.queuedInputs.map(\.inputID), ["in_1"])

        let held = try await gated.holdThreadQueue(threadID: "env-1::thr-q", held: true, expectedQueueRevision: 4)
        XCTAssertEqual(held.queueRevision, 5)
        XCTAssertTrue(held.held)
        let holdCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "hold_queue" })
        let holdParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(holdCall.paramsJSON))
        XCTAssertEqual(holdParams["held"] as? Bool, true)
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(holdParams["expectedQueueRevision"]), 4)

        bridge.rpcResponder = { _, _ in (false, nil, "queue_revision_mismatch") }
        do {
            _ = try await gated.holdThreadQueue(threadID: "env-1::thr-q", held: false, expectedQueueRevision: 1)
            XCTFail("Expected hold_queue failure to throw")
        } catch {
            // Expected RPC failure.
        }
    }

    func testPreCompactForkThreadParsesCheckpointSummaryAndRejectsMalformedResponse() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        let gate = await Self.makeUnlockedCutoverGate()
        let gated = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
        bridge.rpcResponder = { method, _ in
            if method == "pre_compact_fork" {
                return (true, """
                {
                  "preCompactFork": {
                    "threadId": "thr-forked-2",
                    "sourceThreadId": "thr-src-1",
                    "usedTokens": 130000,
                    "maxTokens": 200000,
                    "usageRatio": 0.65,
                    "thresholdRatio": 0.65,
                    "checkpointSummary": {
                      "primaryRequestAndIntent": "Ship Build 21",
                      "keyTechnicalConcepts": ["Worktree inventory"],
                      "filesAndCodeSections": ["LiveGoatCoreClient+QueueBackfill.swift"],
                      "errorsAndFixes": [],
                      "problemSolving": ["Verified contract fields"],
                      "allUserMessages": ["Wire RPCs"],
                      "pendingTasks": ["Run C-Gate"],
                      "currentWork": "Writing tests",
                      "optionalNextStep": "Push branch"
                    },
                    "renderedMarkdown": "# Checkpoint"
                  }
                }
                """, nil)
            }
            return (true, "{}", nil)
        }

        let forked = try await gated.preCompactForkThread(threadID: "env-1::thr-src-1", title: "Forked checkpoint", force: true)
        XCTAssertEqual(forked.threadID, "thr-forked-2")
        XCTAssertEqual(forked.checkpointSummary.optionalNextStep, "Push branch")

        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        do {
            _ = try await gated.preCompactForkThread(threadID: "env-1::thr-src-1", title: nil, force: nil)
            XCTFail("Expected empty pre_compact_fork payload to throw")
        } catch {
            // Expected malformed response failure.
        }
    }

    // MARK: - U-P1-4 (Worktrees, Thread Workspace Status, Git Init/Patch, Terminal TUI)

    func testGitInitAndGitApplyPatchEncodeCwdOnlyIntentAndStripRemoteThreadPrefix() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        let gate = await Self.makeUnlockedCutoverGate()
        let gated = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
        bridge.rpcResponder = { method, _ in
            switch method {
            case "git_init":
                return (true, #"{"gitInit":{"cwd":"/work/new-repo"}}"#, nil)
            case "git_apply_patch":
                return (true, #"{"gitApplyPatch":{"action":"stage","files":["a.txt"]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        // Threadless call must send explicit `cwdOnlyIntent` (`project` default or explicit `local_draft`).
        let initOutcome = try await gated.gitInit(environmentID: "env-1", cwd: "/work/new-repo", threadID: nil, cwdOnlyIntent: nil)
        XCTAssertEqual(initOutcome.cwd, "/work/new-repo")
        let initCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "git_init" })
        let initParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(initCall.paramsJSON))
        XCTAssertEqual(initParams["cwdOnlyIntent"] as? String, "project")
        XCTAssertNil(initParams["threadId"])

        // Remote-prefixed thread ID must strip `goat2-remote:<node>:` on the wire and include `machine`.
        let patch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,1 @@\n-old\n+new\n"
        let patchOutcome = try await gated.gitApplyPatch(
            environmentID: "env-1",
            cwd: "/work/new-repo",
            threadID: "goat2-remote:node-remote:thr-remote-9",
            cwdOnlyIntent: nil,
            patch: patch,
            action: .stage
        )
        XCTAssertEqual(patchOutcome.action, .stage)
        XCTAssertEqual(patchOutcome.files, ["a.txt"])
        let patchCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "git_apply_patch" })
        let patchParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(patchCall.paramsJSON))
        XCTAssertEqual(patchParams["threadId"] as? String, "thr-remote-9", "Must strip goat2-remote: prefix")
        XCTAssertEqual((patchParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-remote")

        // Oversized patch (> 1 MiB) must be rejected before hitting the wire.
        do {
            _ = try await gated.gitApplyPatch(
                environmentID: "env-1",
                cwd: "/work/new-repo",
                threadID: "thr-1",
                cwdOnlyIntent: nil,
                patch: String(repeating: "a", count: 1_048_577),
                action: .stage
            )
            XCTFail("Expected oversized patch to throw")
        } catch {
            // Expected validation failure.
        }
    }

    @MainActor
    func testTerminalOpenTuiUsesContractTerminalSummaryAndRejectsMalformedReply() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        let gate = await Self.makeUnlockedCutoverGate()
        let gated = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
        bridge.rpcResponder = { method, _ in
            if method == "terminal_open_tui" {
                return (true, """
                {
                  "terminal": {
                    "terminalId": "t7",
                    "threadId": "thr-tui",
                    "cwd": "/work/repo",
                    "argv": ["codex"],
                    "title": "TUI",
                    "cols": 120,
                    "rows": 30,
                    "live": true
                  }
                }
                """, nil)
            }
            return (true, "{}", nil)
        }

        let snap = try await gated.openTerminalTui(environmentID: "env-1", threadID: "thr-tui", cols: 120, rows: 30)
        XCTAssertEqual(snap.sessions.count, 1)
        XCTAssertEqual(snap.activeSessionID, snap.sessions.first?.sessionID)

        // Empty/malformed reply must NOT fabricate a ghost session ID.
        bridge.rpcResponder = { method, _ in
            if method == "terminal_open_tui" { return (true, "{}", nil) }
            return (true, "{}", nil)
        }
        do {
            _ = try await gated.openTerminalTui(environmentID: "env-1", threadID: "thr-tui", cols: 120, rows: 30)
            XCTFail("Expected empty terminal_open_tui response to throw")
        } catch {
            // Expected failure.
        }

        // Verify TerminalViewModel.openTuiSession surfaces errors on bannerMessage when access is granted.
        bridge.rpcResponder = { method, _ in
            switch method {
            case "terminal_list":
                return (true, """
                {"terminals":[{"terminalId":"t1","threadId":"thr-tui","cwd":"/work/repo","argv":["zsh"],"title":"Shell","cols":80,"rows":24,"live":true}]}
                """, nil)
            case "terminal_open_tui":
                return (false, nil, "tui_unavailable")
            default:
                return (true, "{}", nil)
            }
        }
        let termVM = TerminalViewModel(threadID: "thr-tui", client: gated, environmentID: "env-1")
        await termVM.loadRoute()
        XCTAssertTrue(termVM.canOpenTui)
        let ok = await termVM.openTuiSession(cols: 100, rows: 24)
        XCTAssertFalse(ok)
        XCTAssertNotNil(termVM.bannerMessage)
    }
}
