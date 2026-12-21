import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Focused Build 21 (`iOS-21-21C`) verification suite covering:
/// - `U-P2-2` & `U-P0-4` (Browser): RemoteBrowser in-sheet `resume_computer_use`, EN/KO feedback,
///   no hardcoded `"Resume on desktop"` disclosure, and `live_view_close_tab`.
/// - `U-P1-3` & `U-P0-4` (Fork): `set_thread_parent`, `hold_queue`, `list_queued`, `history_backfill`,
///   and `pre_compact_fork` across `LiveGoatCoreClient`, `CutoverGatedGoatCoreClient`, and `ThreadQueueBackfillViewModel`.
/// - `U-P1-4`: `list_worktrees`, `get_thread_workspace_status`, `git_init`, `git_apply_patch`,
///   and `terminal_open_tui` across live clients and ViewModels with EN/KO copy.
final class Build21WorktreesQueueGitBrowserTests: XCTestCase {

    // MARK: - Test Client Fixture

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
            let sock = try XCTUnwrap(socketsByEnv[machine.envID])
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

    @MainActor
    func testRemoteBrowserStopDisclosureRemovesHardcodedResumeOnDesktopAndSupportsKorean() async throws {
        let service = PreviewRemoteBrowserService()
        let vm = RemoteBrowserViewModel(service: service, threadId: "thr-browser-1", surface: .desktop)
        await vm.load()
        await waitUntilPolled("first frame") { vm.frame != nil }

        let disclosure = try XCTUnwrap(vm.stopDisclosure)
        XCTAssertFalse(disclosure.contains("Resume on desktop"), "Hardcoded 'Resume on desktop' must be replaced")

        let koDisclosure = RemoteBrowserL10n.stopDisclosure(machine: "Mac Studio", locale: Locale(identifier: "ko_KR"))
        XCTAssertTrue(koDisclosure.contains("재개"), "Korean stop disclosure should mention in-sheet Resume")
        XCTAssertEqual(RemoteBrowserL10n.resumeButtonTitle(locale: Locale(identifier: "en_US")), "Resume")
        XCTAssertEqual(RemoteBrowserL10n.resumeButtonTitle(locale: Locale(identifier: "ko_KR")), "재개")
        vm.teardown()
    }

    @MainActor
    func testRemoteBrowserInSheetResumeRestoresLiveViewAndHandlesFailure() async throws {
        let service = PreviewRemoteBrowserService()
        let vm = RemoteBrowserViewModel(service: service, threadId: "thr-desktop-1", surface: .desktop)
        await vm.load()
        await waitUntilPolled("first frame") { vm.frame != nil }

        await vm.emergencyStop()
        XCTAssertEqual(vm.unavailableReason, .stopped)
        XCTAssertTrue(vm.showsResume)

        // Failure path surfaces error and stays stopped.
        await service.setFailsResume(true)
        let failed = await vm.resumeComputerUse()
        XCTAssertFalse(failed)
        XCTAssertNotNil(vm.errorMessage)
        XCTAssertEqual(vm.unavailableReason, .stopped)

        // Success path clears stopped state, calls service resume, and emits feedback.
        await service.setFailsResume(false)
        let resumed = await vm.resumeComputerUse()
        XCTAssertTrue(resumed)
        XCTAssertNil(vm.browserStoppedNotice)
        XCTAssertNil(vm.unavailableReason)
        XCTAssertNotNil(vm.resumeFeedbackMessage)
        let resumeCount = await service.resumeCallCount()
        XCTAssertEqual(resumeCount, 1)
        vm.teardown()
    }

    @MainActor
    func testRemoteBrowserCloseTabRemovesTabAndUpdatesSelection() async throws {
        let service = PreviewRemoteBrowserService()
        let vm = RemoteBrowserViewModel(service: service, threadId: "thr-browser-close", surface: .browser)
        await vm.load()
        await waitUntilPolled("tabs loaded") { vm.frame != nil && vm.tabs.count == 3 }
        let firstTab = try XCTUnwrap(vm.activeTabId)

        let closed = await vm.closeActiveTab()
        XCTAssertTrue(closed)
        let closedTabs = await service.closedTabIDs()
        XCTAssertEqual(closedTabs, [firstTab])
        XCTAssertFalse(vm.tabs.contains(where: { $0.id == firstTab }))
        XCTAssertNotEqual(vm.activeTabId, firstTab)
        vm.teardown()
    }

    func testLiveRemoteBrowserServiceDispatchesResumeComputerUseAndCloseTabRPCs() async throws {
        let (client, bridge, _) = try await Self.makeClient()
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
        let service = LiveRemoteBrowserService(client: client, environmentID: "env-1")
        try await service.resumeBrowserControl(surface: .desktop, threadId: "thr-live-1")
        try await service.closeTab(threadId: "thr-live-1", tabId: "tab-7")

        let resumeCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "resume_computer_use" })
        XCTAssertEqual(resumeCall.environmentID, "env-1")
        XCTAssertNotNil(resumeCall.clientRequestID)

        let closeCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "live_view_close_tab" })
        let closeParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(closeCall.paramsJSON))
        XCTAssertEqual(closeParams["threadId"] as? String, "thr-live-1")
        XCTAssertEqual(closeParams["tabId"] as? String, "tab-7")
        XCTAssertNotNil(closeCall.clientRequestID)
    }

    // MARK: - U-P1-3 & U-P0-4 (Queue Hold/List, Thread Reparenting, History Backfill, Pre-Compact Fork)

    func testSetThreadParentSendsExplicitNullOnDetachAndParentIDOnAttach() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        bridge.rpcResponder = { method, _ in
            if method == "set_thread_parent" {
                return (true, #"{"threadId":"thr-child","accepted":true,"deduped":false}"#, nil)
            }
            return (true, "{}", nil)
        }

        let attach = try await client.setThreadParent(threadID: "env-1::thr-child", parentThreadID: "env-1::thr-parent")
        XCTAssertEqual(attach.threadID, "thr-child")
        XCTAssertEqual(attach.parentThreadID, "thr-parent")
        XCTAssertTrue(attach.accepted)
        let attachCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "set_thread_parent" })
        let attachParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(attachCall.paramsJSON))
        XCTAssertEqual(attachParams["threadId"] as? String, "thr-child")
        XCTAssertEqual(attachParams["parentThreadId"] as? String, "thr-parent")

        let detach = try await client.setThreadParent(threadID: "env-1::thr-child", parentThreadID: nil)
        XCTAssertNil(detach.parentThreadID)
        let detachCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "set_thread_parent" })
        XCTAssertTrue(
            detachCall.paramsJSON.contains("\"parentThreadId\":null") || detachCall.paramsJSON.contains("\"parentThreadId\" : null"),
            "set_thread_parent must serialize explicit parentThreadId: null when detaching"
        )
    }

    func testHoldQueueAndListQueuedRoundTripWireState() async throws {
        let (client, bridge, _) = try await Self.makeClient()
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

        let listed = try await client.listThreadQueuedInputs(threadID: "env-1::thr-q")
        XCTAssertEqual(listed.queueRevision, 4)
        XCTAssertFalse(listed.held)
        XCTAssertEqual(listed.queuedInputs.map(\.inputID), ["in_1"])

        let held = try await client.holdThreadQueue(threadID: "env-1::thr-q", held: true, expectedQueueRevision: 4)
        XCTAssertEqual(held.queueRevision, 5)
        XCTAssertTrue(held.held)
        let holdCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "hold_queue" })
        let holdParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(holdCall.paramsJSON))
        XCTAssertEqual(holdParams["held"] as? Bool, true)
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(holdParams["expectedQueueRevision"]), 4)
    }

    func testFetchThreadHistoryBackfillSendsBoundedRangeWithoutClientRequestID() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        bridge.rpcResponder = { method, _ in
            if method == "history_backfill" {
                return (true, #"{"type":"history_backfill","threadId":"thr-bf","lines":[{"seq":8,"kind":"user","text":"older"}],"hasMore":true,"nextBeforeSeq":8}"#, nil)
            }
            return (true, "{}", nil)
        }

        let slice = try await client.fetchThreadHistoryBackfill(
            threadID: "env-1::thr-bf",
            machineID: "env-1",
            fromSeq: 5,
            beforeSeq: 12,
            limit: 50,
            maxBytes: 65_536
        )
        XCTAssertEqual(slice.threadID, "thr-bf")
        XCTAssertEqual(slice.loadedLineCount, 1)
        XCTAssertTrue(slice.hasMore)
        XCTAssertEqual(slice.nextBeforeSeq, 8)

        let bfCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "history_backfill" })
        XCTAssertNil(bfCall.clientRequestID, "history_backfill schema forbids clientRequestId")
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(bfCall.paramsJSON))
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(params["fromSeq"]), 5)
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(params["beforeSeq"]), 12)
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(params["limit"]), 50)
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(params["maxBytes"]), 65_536)
    }

    func testPreCompactForkThreadParsesCheckpointSummary() async throws {
        let (client, bridge, _) = try await Self.makeClient()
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

        let forked = try await client.preCompactForkThread(threadID: "env-1::thr-src-1", title: "Forked checkpoint", force: true)
        XCTAssertEqual(forked.threadID, "thr-forked-2")
        XCTAssertEqual(forked.sourceThreadID, "thr-src-1")
        XCTAssertEqual(forked.usedTokens, 130_000)
        XCTAssertEqual(forked.maxTokens, 200_000)
        XCTAssertEqual(forked.checkpointSummary.primaryRequestAndIntent, "Ship Build 21")
        XCTAssertEqual(forked.checkpointSummary.optionalNextStep, "Push branch")
        XCTAssertEqual(forked.renderedMarkdown, "# Checkpoint")

        let call = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "pre_compact_fork" })
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON))
        XCTAssertEqual(params["threadId"] as? String, "thr-src-1")
        XCTAssertEqual(params["title"] as? String, "Forked checkpoint")
        XCTAssertEqual(params["force"] as? Bool, true)
    }

    // MARK: - U-P1-4 (Worktrees, Thread Workspace Status, Git Init/Patch, Terminal TUI)

    func testListWorktreesAndGetThreadWorkspaceStatusParseFullContract() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        bridge.rpcResponder = { method, _ in
            switch method {
            case "list_worktrees":
                return (true, """
                {
                  "worktreeInventory": {
                    "worktrees": [
                      {
                        "path": "/work/wt-1",
                        "repository": "/work/repo",
                        "branch": "feat/build21",
                        "main": false,
                        "missing": false,
                        "managed": true,
                        "threads": [{"threadId": "thr-1", "title": "Build 21", "status": "idle", "archived": false, "busy": false}],
                        "dirtyCount": 2,
                        "aheadCount": 1,
                        "projectId": "proj-1",
                        "sizeBytes": 4096,
                        "lastUsedAt": "2026-12-22T00:00:00Z",
                        "cleanup": {"planned": true, "reason": "settled"},
                        "buildArtifacts": {"folders": ["target"], "bytes": 1024, "dsymCount": 0}
                      }
                    ],
                    "snapshots": [
                      {
                        "threadId": "thr-old",
                        "worktreePath": "/work/wt-old",
                        "branch": "old/branch",
                        "baseRef": "main",
                        "headSha": "deadbeef",
                        "snapshotSha": "cafebabe",
                        "snapshotRef": "refs/goat/snapshots/thr-old",
                        "createdAt": "2026-12-20T00:00:00Z",
                        "reason": "auto-cleanup",
                        "restoredAt": null
                      }
                    ],
                    "truncated": false
                  }
                }
                """, nil)
            case "get_thread_workspace_status":
                return (true, """
                {
                  "threadWorkspaceStatus": {
                    "threadId": "thr-1",
                    "state": "cleaned",
                    "worktreePath": "/work/wt-1",
                    "branch": "feat/build21",
                    "snapshot": null,
                    "setupIncomplete": false,
                    "recreatable": true
                  }
                }
                """, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let inv = try await client.listWorktrees(environmentID: "env-1", repo: "/work/repo")
        XCTAssertEqual(inv.worktrees.count, 1)
        XCTAssertEqual(inv.worktrees[0].branch, "feat/build21")
        XCTAssertEqual(inv.worktrees[0].dirtyCount, 2)
        XCTAssertEqual(inv.worktrees[0].buildArtifacts?.folders, ["target"])
        XCTAssertEqual(inv.worktrees[0].cleanup?.planned, true)
        XCTAssertEqual(inv.snapshots.count, 1)
        XCTAssertEqual(inv.snapshots[0].snapshotSHA, "cafebabe")

        let wtCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "list_worktrees" })
        let wtParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(wtCall.paramsJSON))
        XCTAssertEqual(wtParams["repo"] as? String, "/work/repo")

        let status = try await client.getThreadWorkspaceStatus(threadID: "env-1::thr-1")
        XCTAssertEqual(status.state, .cleaned)
        XCTAssertEqual(status.worktreePath, "/work/wt-1")
        XCTAssertEqual(status.recreatable, true)
    }

    func testGitInitAndGitApplyPatchValidateInputsAndDispatchRPCs() async throws {
        let (client, bridge, _) = try await Self.makeClient()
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

        let initOutcome = try await client.gitInit(environmentID: "env-1", cwd: "/work/new-repo", threadID: "thr-1")
        XCTAssertEqual(initOutcome.cwd, "/work/new-repo")

        let patch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,1 @@\n-old\n+new\n"
        let patchOutcome = try await client.gitApplyPatch(
            environmentID: "env-1",
            cwd: "/work/new-repo",
            threadID: "thr-1",
            patch: patch,
            action: .stage
        )
        XCTAssertEqual(patchOutcome.action, .stage)
        XCTAssertEqual(patchOutcome.files, ["a.txt"])

        let patchCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "git_apply_patch" })
        let patchParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(patchCall.paramsJSON))
        XCTAssertEqual(patchParams["action"] as? String, "stage")
        XCTAssertEqual(patchParams["cwd"] as? String, "/work/new-repo")

        // Oversized patch (> 1 MiB) must be rejected before hitting the wire.
        let oversized = String(repeating: "a", count: 1_048_577)
        do {
            _ = try await client.gitApplyPatch(
                environmentID: "env-1",
                cwd: "/work/new-repo",
                threadID: "thr-1",
                patch: oversized,
                action: .stage
            )
            XCTFail("Expected oversized patch to throw")
        } catch {
            // Expected validation failure.
        }
    }

    @MainActor
    func testTerminalOpenTuiDispatchesRPCAndActivatesSession() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        bridge.rpcResponder = { method, _ in
            if method == "terminal_open_tui" {
                return (true, """
                {
                  "terminal": {
                    "terminalId": "tui-1",
                    "threadId": "thr-tui",
                    "cwd": "/work/repo",
                    "status": "running",
                    "cols": 120,
                    "rows": 30,
                    "title": "TUI"
                  }
                }
                """, nil)
            }
            return (true, "{}", nil)
        }

        let snap = try await client.openTerminalTui(environmentID: "env-1", threadID: "thr-tui", cols: 120, rows: 30)
        XCTAssertEqual(snap.sessions.count, 1)
        XCTAssertEqual(snap.activeSessionID, snap.sessions.first?.sessionID)

        let call = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open_tui" })
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON))
        XCTAssertEqual(params["threadId"] as? String, "thr-tui")
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(params["cols"]), 120)
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(params["rows"]), 30)
    }

    @MainActor
    func testWorktreeInventoryAndQueueBackfillViewModelsExposeENKOCopy() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        bridge.rpcResponder = { method, _ in
            switch method {
            case "list_worktrees":
                return (true, #"{"worktreeInventory":{"worktrees":[],"snapshots":[],"truncated":false}}"#, nil)
            case "get_thread_workspace_status":
                return (true, #"{"threadWorkspaceStatus":{"threadId":"thr-1","state":"present","worktreePath":"/work/wt","branch":"main","snapshot":null}}"#, nil)
            case "list_queued":
                return (true, #"{"queueState":{"threadId":"thr-1","queueRevision":1,"held":false,"queuedInputs":[]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let wtVM = WorktreeInventoryViewModel(client: client, environmentID: "env-1", threadID: "env-1::thr-1")
        await wtVM.load()
        XCTAssertEqual(wtVM.workspaceStatus?.state, .present)
        XCTAssertEqual(WorktreeInventoryL10n.title(locale: Locale(identifier: "en_US")), "Worktrees")
        XCTAssertEqual(WorktreeInventoryL10n.title(locale: Locale(identifier: "ko_KR")), "워크트리")

        let qVM = ThreadQueueBackfillViewModel(client: client, threadID: "env-1::thr-1", machineID: "env-1")
        await qVM.refreshQueue()
        XCTAssertEqual(qVM.queueState?.queueRevision, 1)
        XCTAssertEqual(ThreadQueueBackfillL10n.holdQueueButton(held: false, locale: Locale(identifier: "ko_KR")), "대기열 일시 중지")
        XCTAssertEqual(GitInitPatchL10n.initTitle(locale: Locale(identifier: "ko_KR")), "Git 저장소 초기화")
    }
}
