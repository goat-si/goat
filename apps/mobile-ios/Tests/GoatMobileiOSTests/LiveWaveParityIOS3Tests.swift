import Foundation
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

private final class ParityTestEventBox<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: T?

    func set(_ v: T) { lock.withLock { value = v } }
    func get() -> T? { lock.withLock { value } }
}

final class LiveWaveParityIOS3Tests: XCTestCase {
    private static let hostEnvID = "11111111-2222-3333-4444-555555555555"
    private static let penNodeID = "pennode26charbase32ident01"

    private func makeConnectedClient(
        scopes: [String] = [
            "orchestration:read",
            "orchestration:operate",
            "settings:write",
            "filesystem:read",
            "filesystem:write",
            "source-control:write",
            "memory:read",
            "memory:write",
            "diagnostics:read",
        ]
    ) -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.parity3.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hostEnvID,
                nodeID: Self.penNodeID,
                displayName: "Studio Mac",
                remoteNoisePubB64: "bm9pc2VwdWI=",
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "studio.local",
                routeKindRaw: "penRelay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000,
            enableNetworkMonitor: false
        )
        client.lock.withLock {
            client.socketIDByEnv[Self.hostEnvID] = "sock-1"
            client.connectionStatusByEnv[Self.hostEnvID] = .online
        }
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "environmentId": Self.hostEnvID,
                "label": "Studio Mac",
                "trustLevel": "owner",
                "scopes": scopes,
            ])
        )
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "projects",
                "projects": [
                    [
                        "id": "proj-1",
                        "title": "goat",
                        "workspaceRoot": "/work/repo",
                        "isGitRepository": true,
                        "archived": false,
                    ],
                ],
            ])
        )
        return (client, bridge)
    }

    private func decodeJSON(_ text: String) throws -> [String: Any] {
        try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(text))
    }

    // MARK: - PAR-07: Thread Worktree, Goal & Queue Control RPCs

    func testPar07ThreadOpsClosedSchemasAndResponses() async throws {
        let (client, bridge) = makeConnectedClient()
        let scopedThread = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-1")
        let validDigest = String(repeating: "a", count: 64)

        bridge.rpcResponder = { method, _ in
            switch method {
            case "goal_control":
                return (true, #"{"goalControl":{"cleared":false,"goal":{"objective":"Ship PAR-07","status":"paused","tokensUsed":1200,"checks":3}}}"#, nil)
            case "persistence_control":
                return (true, #"{"threadId":"thr-1","runId":"run-1","accepted":true,"deduped":false}"#, nil)
            case "merge_back":
                return (true, #"{"threadId":"thr-1","runId":"run-2","accepted":true,"deduped":false}"#, nil)
            case "restore_thread_workspace":
                return (true, #"{"threadWorkspaceRestore":{"threadId":"thr-1","worktreePath":"/work/wt","branch":"feat/x","headSha":"abc123","restoredFrom":"restore","setupScript":"none"}}"#, nil)
            case "change_thread_workspace":
                return (true, #"{"threadId":"thr-1","accepted":true,"deduped":false}"#, nil)
            case "reorder_queued":
                return (true, #"{"queueState":{"threadId":"thr-1","queueRevision":4,"held":false,"queuedInputs":[{"inputId":"in-2","text":"second","mode":"followup"},{"inputId":"in-1","text":"first","mode":"followup"}]}}"#, nil)
            case "promote_to_steer":
                return (true, #"{"threadId":"thr-1","inputId":"in-2","accepted":true}"#, nil)
            case "stop_held_turn":
                return (true, #"{"stopHeldTurnOutcome":"stopped"}"#, nil)
            case "revert_checkpoint":
                return (true, #"{"checkpointRevert":{"threadId":"thr-1","revertedToTurn":2,"restoredFiles":true,"restoredCommit":"def456","undoAvailable":true}}"#, nil)
            case "approve_worktree_script":
                return (true, #"{"threadId":"thr-1","runId":"prep-1","accepted":true,"deduped":false}"#, nil)
            case "retry_thread":
                return (true, #"{"threadId":"thr-1","runId":"run-3","accepted":true,"deduped":false}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        // 1. goal_control
        let goal = try await client.controlThreadGoal(threadID: scopedThread, action: .pause)
        XCTAssertFalse(goal.cleared)
        XCTAssertEqual(goal.goal?.status, "paused")
        XCTAssertEqual(goal.goal?.tokensUsed, 1200)
        let goalRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "goal_control" }))
        let goalParams = try decodeJSON(goalRPC.paramsJSON)
        XCTAssertEqual(Set(goalParams.keys), ["threadId", "action"])
        XCTAssertEqual(goalParams["threadId"] as? String, "thr-1")
        XCTAssertEqual(goalParams["action"] as? String, "pause")
        XCTAssertNotNil(goalRPC.clientRequestID)

        // 2. persistence_control
        let persist = try await client.controlThreadPersistence(threadID: scopedThread, action: .pause, expectedRunID: "run-1")
        XCTAssertTrue(persist.accepted)
        let persistRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "persistence_control" }))
        let persistParams = try decodeJSON(persistRPC.paramsJSON)
        XCTAssertEqual(Set(persistParams.keys), ["threadId", "action", "expectedRunId"])
        XCTAssertEqual(persistParams["expectedRunId"] as? String, "run-1")

        // 3. merge_back + ThreadChromeSnapshot real target (no stub)
        let snap = ThreadChromeSnapshot(
            threadID: scopedThread,
            mergeBackTarget: ThreadMergeBackTarget(targetThreadID: "origin-1", runID: "run-2")
        )
        XCTAssertTrue(snap.mergeBackAvailable)
        let merged = try await client.mergeBackThread(threadID: scopedThread, targetThreadID: "origin-1", runID: "run-2")
        XCTAssertTrue(merged.accepted)
        XCTAssertEqual(merged.targetThreadID, "origin-1")
        let mergeParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "merge_back" })).paramsJSON)
        XCTAssertEqual(Set(mergeParams.keys), ["threadId", "targetThreadId", "runId"])
        XCTAssertEqual(mergeParams["targetThreadId"] as? String, "origin-1")

        // 4. restore_thread_workspace
        let restored = try await client.restoreThreadWorkspace(threadID: scopedThread, mode: .restore)
        XCTAssertEqual(restored.worktreePath, "/work/wt")
        XCTAssertEqual(restored.branch, "feat/x")
        let restoreParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "restore_thread_workspace" })).paramsJSON)
        XCTAssertEqual(Set(restoreParams.keys), ["threadId", "mode"])
        XCTAssertEqual(restoreParams["mode"] as? String, "restore")

        // 5. change_thread_workspace (verifies tri-state expectedBranch: null)
        let changed = try await client.changeThreadWorkspace(
            threadID: scopedThread,
            strategy: .root(),
            expectedWorktreePath: .omit,
            expectedBranch: .expectNull
        )
        XCTAssertTrue(changed.accepted)
        let changeParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread_workspace" })).paramsJSON)
        XCTAssertEqual(Set(changeParams.keys), ["threadId", "workspaceStrategy", "expectedBranch"])
        XCTAssertTrue(changeParams["expectedBranch"] is NSNull)
        XCTAssertEqual((changeParams["workspaceStrategy"] as? [String: Any])?["type"] as? String, "root")

        // 6. reorder_queued
        let queueSnap = try await client.reorderQueuedMessages(
            threadID: scopedThread,
            inputIDs: ["in-2", "in-1"],
            expectedQueueRevision: 3
        )
        XCTAssertEqual(queueSnap.queueRevision, 4)
        XCTAssertEqual(queueSnap.queuedInputs.map(\.inputID), ["in-2", "in-1"])
        let reorderParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "reorder_queued" })).paramsJSON)
        XCTAssertEqual(Set(reorderParams.keys), ["threadId", "inputIds", "expectedQueueRevision"])

        // 7. promote_to_steer
        let promoted = try await client.promoteQueuedToSteer(threadID: scopedThread, inputID: "in-2")
        XCTAssertTrue(promoted.accepted)
        XCTAssertEqual(promoted.inputID, "in-2")
        let promoteParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "promote_to_steer" })).paramsJSON)
        XCTAssertEqual(Set(promoteParams.keys), ["threadId", "inputId"])

        // 8. stop_held_turn
        let stopOutcome = try await client.stopHeldTurn(threadID: scopedThread, nativeTurnID: "turn-1")
        XCTAssertEqual(stopOutcome, .stopped)
        let stopParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "stop_held_turn" })).paramsJSON)
        XCTAssertEqual(Set(stopParams.keys), ["threadId", "nativeTurnId"])

        // 9. revert_checkpoint
        let reverted = try await client.revertThreadCheckpoint(threadID: scopedThread, turn: 2, restoreFiles: true, undo: false)
        XCTAssertEqual(reverted.revertedToTurn, 2)
        XCTAssertTrue(reverted.undoAvailable)
        let revertParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "revert_checkpoint" })).paramsJSON)
        XCTAssertEqual(Set(revertParams.keys), ["threadId", "turn", "restoreFiles", "undo"])

        // 10. approve_worktree_script
        let approved = try await client.approveWorktreeScript(threadID: scopedThread, expectedRunID: "prep-1", expectedDigest: validDigest)
        XCTAssertTrue(approved.accepted)
        let approveParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "approve_worktree_script" })).paramsJSON)
        XCTAssertEqual(Set(approveParams.keys), ["threadId", "expectedRunId", "expectedDigest"])

        // 11. resync_item (raw frame, NO reqId / NO clientRequestId)
        try await client.resyncThreadItem(environmentID: Self.hostEnvID, subID: "sub-1", itemID: "item-9")
        let resyncRaw = try XCTUnwrap(bridge.rawFramesSent.last?.text)
        let resyncObj = try decodeJSON(resyncRaw)
        XCTAssertEqual(Set(resyncObj.keys), ["type", "subId", "itemId"])
        XCTAssertEqual(resyncObj["type"] as? String, "resync_item")
        XCTAssertEqual(resyncObj["subId"] as? String, "sub-1")
        XCTAssertEqual(resyncObj["itemId"] as? String, "item-9")

        // 12. retry_thread
        let retried = try await client.retryThread(threadID: scopedThread, skipSetup: true, expectedRunID: "run-2")
        XCTAssertTrue(retried.accepted)
        let retryParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "retry_thread" })).paramsJSON)
        XCTAssertEqual(Set(retryParams.keys), ["threadId", "skipSetup", "expectedRunId"])
    }

    func testPar07ValidationRejectsInvalidWorktreeDigestAndConflictingRepoStrategy() async {
        let (client, _) = makeConnectedClient()
        let scopedThread = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-1")

        do {
            _ = try await client.approveWorktreeScript(threadID: scopedThread, expectedRunID: "prep-1", expectedDigest: "not-a-sha256")
            XCTFail("Expected invalid digest to be rejected")
        } catch {
            // Expected fail-closed validation.
        }

        do {
            _ = try await client.changeThreadWorkspace(
                threadID: scopedThread,
                strategy: .worktree(repoURL: "https://github.com/a/b.git", githubRepo: "a/b")
            )
            XCTFail("Expected mutually exclusive repoUrl + githubRepo to be rejected")
        } catch {
            // Expected fail-closed validation.
        }
    }

    // MARK: - PAR-10: Artifacts Live Invalidation, Create/Update/Promote & Multi-Format Export

    func testPar10ArtifactsCreateUpdatePromoteAndLiveInvalidation() async throws {
        let (client, bridge) = makeConnectedClient()
        let artifactJSON = """
        {"artifactId":"art_0123456789abcdef0123456789abcdef","title":"Plan","kind":"markdown","latestVersion":2,"latestVersionId":"artv_2","createdAtMs":1700000000000,"updatedAtMs":1700000005000,"starred":false}
        """
        let versionJSON = """
        {"artifactId":"art_0123456789abcdef0123456789abcdef","version":2,"versionId":"artv_2","contentSha256":"abc","rawBytes":12,"pinned":false,"change":"updated","createdAtMs":1700000005000}
        """
        let writeResponse = #"{"artifactWrite":{"artifact":\#(artifactJSON),"version":\#(versionJSON),"replayed":false}}"#

        bridge.rpcResponder = { _, _ in (true, writeResponse, nil) }

        let initialEpoch = client.artifactCacheEpoch(machineID: Self.hostEnvID)

        // 1. artifact_create (1-hop: strictly NO `machine`)
        let created = try await client.createArtifact(
            machineID: Self.hostEnvID,
            title: "Plan",
            kind: "markdown",
            text: "# Plan\n",
            projectID: "proj-1",
            threadID: HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-1")
        )
        XCTAssertEqual(created.artifact.artifactId, "art_0123456789abcdef0123456789abcdef")
        let createParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "artifact_create" })).paramsJSON)
        XCTAssertNil(createParams["machine"])
        XCTAssertEqual(Set(createParams.keys), ["title", "kind", "text", "projectId", "threadId"])
        XCTAssertEqual(createParams["threadId"] as? String, "thr-1")
        XCTAssertGreaterThan(client.artifactCacheEpoch(machineID: Self.hostEnvID), initialEpoch)

        // 2. artifact_update (expectedVersion, 1-hop: NO `machine`)
        let updated = try await client.updateArtifact(
            machineID: Self.hostEnvID,
            artifactID: "art_0123456789abcdef0123456789abcdef",
            expectedVersion: 1,
            text: "# Plan v2\n"
        )
        XCTAssertEqual(updated.version.version, 2)
        let updateParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "artifact_update" })).paramsJSON)
        XCTAssertNil(updateParams["machine"])
        XCTAssertEqual(Set(updateParams.keys), ["artifactId", "expectedVersion", "text"])
        XCTAssertEqual(updateParams["expectedVersion"] as? Int, 1)

        // 3. artifact_promote (1-hop: NO `machine`)
        let promoted = try await client.promoteArtifact(
            machineID: Self.hostEnvID,
            threadID: HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-1"),
            path: "/workspace/page.html",
            title: "Page",
            kind: "html"
        )
        XCTAssertEqual(promoted.artifact.title, "Plan")
        let promoteParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "artifact_promote" })).paramsJSON)
        XCTAssertNil(promoteParams["machine"])
        XCTAssertEqual(Set(promoteParams.keys), ["threadId", "path", "title", "kind"])

        // 4. Live `subscribe_artifacts` -> `artifact_updated` + `artifact_changed` -> `unsubscribe` on cancel
        let epochBeforeSub = client.artifactCacheEpoch(machineID: Self.hostEnvID)
        let stream = client.subscribeArtifactChanges(machineID: Self.hostEnvID)
        let subRaw = try XCTUnwrap(bridge.rawFramesSent.last?.text)
        let subObj = try decodeJSON(subRaw)
        XCTAssertEqual(subObj["type"] as? String, "subscribe_artifacts")
        let subID = try XCTUnwrap(subObj["subId"] as? String)
        XCTAssertNil(subObj["machine"])

        let received = XCTestExpectation(description: "artifact change event delivered")
        let captured = ParityTestEventBox<ArtifactChangeEvent>()
        let collector = Task {
            for await event in stream {
                captured.set(event)
                received.fulfill()
            }
        }
        await Task.yield()

        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"artifact_updated","subId":"\#(subID)","artifact":\#(artifactJSON),"deleted":false}"#
        )
        await fulfillment(of: [received], timeout: 2.0)
        let event = captured.get()
        XCTAssertEqual(event?.artifact.artifactId, "art_0123456789abcdef0123456789abcdef")
        XCTAssertEqual(event?.deleted, false)
        XCTAssertGreaterThan(event?.cacheEpoch ?? 0, epochBeforeSub)

        // Cancel the collecting task (matching SwiftUI `.task` cancellation on view disappear).
        collector.cancel()
        await collector.value

        // Verify `unsubscribe` frame was emitted for `subID`.
        let unsubFrame = bridge.rawFramesSent
            .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .last(where: { ($0["type"] as? String) == "unsubscribe" && ($0["subId"] as? String) == subID })
        XCTAssertNotNil(unsubFrame)
    }

    func testPar10MultiFormatExportHelperCoversAllSixCanonicalKinds() {
        let cases: [(kind: String, title: String, expectedExt: String, expectedMime: String, expectedType: UTType)] = [
            ("html", "Landing Page", "html", "text/html; charset=utf-8", .html),
            ("markdown", "Release Notes", "md", "text/markdown; charset=utf-8", UTType(filenameExtension: "md") ?? .plainText),
            ("svg", "System Diagram", "svg", "image/svg+xml", .svg),
            ("mermaid", "Flow Graph", "mmd", "text/plain; charset=utf-8", .plainText),
            ("chart_json", "Latency Chart", "json", "application/json; charset=utf-8", .json),
            ("code", "helper.swift", "txt", "text/plain; charset=utf-8", .plainText),
        ]
        for item in cases {
            let desc = ArtifactsModel.exportDescriptor(title: item.title, kind: item.kind, text: "payload-\(item.kind)")
            XCTAssertEqual(desc.fileExtension, item.expectedExt)
            XCTAssertEqual(desc.mimeType, item.expectedMime)
            XCTAssertEqual(desc.utType, item.expectedType)
            XCTAssertEqual(desc.data, Data("payload-\(item.kind)".utf8))
            if item.kind == "code" {
                XCTAssertEqual(desc.fileName, "helper.swift")
            } else {
                XCTAssertTrue(desc.fileName.hasSuffix(".\(item.expectedExt)"))
            }
        }
    }

    // MARK: - PAR-11: All 8 Live Subscriptions + Clean Unsubscribe Lifecycle

    func testPar11AllEightLiveSubscriptionsAndUnsubscribeOnCancel() async throws {
        let (client, bridge) = makeConnectedClient()
        let prTarget = GoatPullRequestTarget(
            environmentId: Self.hostEnvID,
            projectId: "proj-1",
            repository: "owner/repo",
            number: 42,
            host: "github.com",
            threadId: "thr-1"
        )

        func verifySubscribeAndUnsubscribe<Event: Sendable>(
            stream: AsyncStream<Event>,
            expectedSubscribeType: String,
            expectedKeys: Set<String>,
            inboundFrameForSubID: (String) -> String,
            assertEvent: (Event) -> Void
        ) async throws {
            let beforeCount = bridge.rawFramesSent.count
            let subRaw = try XCTUnwrap(bridge.rawFramesSent.last?.text)
            let subObj = try decodeJSON(subRaw)
            XCTAssertEqual(subObj["type"] as? String, expectedSubscribeType)
            for key in expectedKeys {
                XCTAssertNotNil(subObj[key], "Missing key \(key) in \(expectedSubscribeType)")
            }
            let subID = try XCTUnwrap(subObj["subId"] as? String)

            let box = ParityTestEventBox<Event>()
            let exp = XCTestExpectation(description: "event for \(expectedSubscribeType)")
            let task = Task {
                for await ev in stream {
                    box.set(ev)
                    exp.fulfill()
                }
            }
            await Task.yield()
            bridge.emitInboundFrame(
                environmentID: Self.hostEnvID,
                socketID: "sock-1",
                rawJSON: inboundFrameForSubID(subID)
            )
            await fulfillment(of: [exp], timeout: 2.0)
            let receivedEvent = try XCTUnwrap(box.get())
            assertEvent(receivedEvent)

            // Cancel the subscription task (view disappear) and assert exactly 1 `unsubscribe` frame.
            task.cancel()
            await task.value

            let unsubCount = bridge.rawFramesSent.dropFirst(beforeCount)
                .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
                .filter { ($0["type"] as? String) == "unsubscribe" && ($0["subId"] as? String) == subID }
                .count
            XCTAssertEqual(unsubCount, 1, "Expected exactly 1 unsubscribe frame for \(expectedSubscribeType)")
        }

        // 1. subscribe_pull_request
        try await verifySubscribeAndUnsubscribe(
            stream: client.subscribePullRequest(target: prTarget),
            expectedSubscribeType: "subscribe_pull_request",
            expectedKeys: ["type", "subId", "cwd", "pullRequest", "threadId"],
            inboundFrameForSubID: { subID in
                #"{"type":"pull_request_changed","subId":"\#(subID)","detail":{"summary":{"number":42,"state":"open","title":"Fix parity"}}}"#
            },
            assertEvent: { ev in
                XCTAssertEqual(ev.number, 42)
                XCTAssertEqual(ev.state, "open")
                XCTAssertEqual(ev.title, "Fix parity")
            }
        )

        // 2. subscribe_pull_request_refreshes
        try await verifySubscribeAndUnsubscribe(
            stream: client.subscribePullRequestRefreshes(environmentID: Self.hostEnvID),
            expectedSubscribeType: "subscribe_pull_request_refreshes",
            expectedKeys: ["type", "subId"],
            inboundFrameForSubID: { subID in
                #"{"type":"pull_request_refreshes","subId":"\#(subID)","epoch":7}"#
            },
            assertEvent: { ev in
                XCTAssertEqual(ev.epoch, 7)
            }
        )

        // 3. subscribe_vcs_branch
        try await verifySubscribeAndUnsubscribe(
            stream: client.subscribeVcsBranch(environmentID: Self.hostEnvID, cwd: "/work/repo", threadID: "thr-1"),
            expectedSubscribeType: "subscribe_vcs_branch",
            expectedKeys: ["type", "subId", "cwd", "threadId"],
            inboundFrameForSubID: { subID in
                #"{"type":"vcs_branch_changed","subId":"\#(subID)","cwd":"/work/repo","refName":"feat/live","isRepo":true}"#
            },
            assertEvent: { ev in
                XCTAssertEqual(ev.refName, "feat/live")
                XCTAssertTrue(ev.isRepo)
            }
        )

        // 4. subscribe_vcs_status
        try await verifySubscribeAndUnsubscribe(
            stream: client.subscribeVcsStatus(
                environmentID: Self.hostEnvID,
                cwd: "/work/repo",
                threadID: "thr-1",
                includePR: false,
                includeBranchChanges: true
            ),
            expectedSubscribeType: "subscribe_vcs_status",
            expectedKeys: ["type", "subId", "cwd", "threadId", "includePr", "includeBranchChanges"],
            inboundFrameForSubID: { subID in
                #"{"type":"vcs_status_changed","subId":"\#(subID)","cwd":"/work/repo","revision":11,"updateKind":"working_tree","status":{"isRepo":true}}"#
            },
            assertEvent: { ev in
                XCTAssertEqual(ev.revision, 11)
                XCTAssertEqual(ev.updateKind, "working_tree")
            }
        )

        // 5. subscribe_workspace
        try await verifySubscribeAndUnsubscribe(
            stream: client.subscribeWorkspace(
                environmentID: Self.hostEnvID,
                cwd: "/work/repo",
                directories: ["", "apps/mobile-ios"],
                threadID: "thr-1"
            ),
            expectedSubscribeType: "subscribe_workspace",
            expectedKeys: ["type", "subId", "cwd", "directories", "threadId"],
            inboundFrameForSubID: { subID in
                #"{"type":"workspace_changed","subId":"\#(subID)","directories":["apps/mobile-ios"],"overflow":false}"#
            },
            assertEvent: { ev in
                if case .changed(_, _, let dirs, let overflow) = ev {
                    XCTAssertEqual(dirs, ["apps/mobile-ios"])
                    XCTAssertFalse(overflow)
                } else {
                    XCTFail("Expected .changed workspace event")
                }
            }
        )

        // 6. subscribe_usage
        try await verifySubscribeAndUnsubscribe(
            stream: client.subscribeUsage(environmentID: Self.hostEnvID),
            expectedSubscribeType: "subscribe_usage",
            expectedKeys: ["type", "subId"],
            inboundFrameForSubID: { subID in
                #"{"type":"usage","subId":"\#(subID)","snapshot":{"totalTokens":9001}}"#
            },
            assertEvent: { ev in
                XCTAssertTrue(ev.rawSnapshotJSON.contains("9001"))
            }
        )

        // 7. subscribe_fleet_usage
        try await verifySubscribeAndUnsubscribe(
            stream: client.subscribeFleetUsage(environmentID: Self.hostEnvID),
            expectedSubscribeType: "subscribe_fleet_usage",
            expectedKeys: ["type", "subId"],
            inboundFrameForSubID: { subID in
                #"{"type":"fleet_usage_delta","subId":"\#(subID)","seq":5,"updated":[],"removed":["node-old"]}"#
            },
            assertEvent: { ev in
                if case .delta(_, _, let seq, _, let removed) = ev {
                    XCTAssertEqual(seq, 5)
                    XCTAssertEqual(removed, ["node-old"])
                } else {
                    XCTFail("Expected .delta fleet usage event")
                }
            }
        )

        // 8. subscribe_project_clones (canonical ProjectCloneSnapshot: phase, remoteUrl, destinationPath, stage)
        try await verifySubscribeAndUnsubscribe(
            stream: client.subscribeProjectClones(environmentID: Self.hostEnvID),
            expectedSubscribeType: "subscribe_project_clones",
            expectedKeys: ["type", "subId"],
            inboundFrameForSubID: { subID in
                #"{"type":"project_clones","subId":"\#(subID)","clones":[{"cloneId":"cl-1","phase":"completed","stage":"done","remoteUrl":"https://github.com/goat-si/goat.git","destinationPath":"/work/goat"}]}"#
            },
            assertEvent: { ev in
                XCTAssertEqual(ev.clones.count, 1)
                XCTAssertEqual(ev.clones.first?.id, "cl-1")
                XCTAssertEqual(ev.clones.first?.phase, "completed")
                XCTAssertEqual(ev.clones.first?.stage, "done")
                XCTAssertEqual(ev.clones.first?.remoteURL, "https://github.com/goat-si/goat.git")
                XCTAssertEqual(ev.clones.first?.destinationPath, "/work/goat")
            }
        )
    }

    // MARK: - PAR-12: Secondary Settings RPCs

    func testPar12SecondarySettingsRPCsClosedSchemasAndResponses() async throws {
        let (client, bridge) = makeConnectedClient()
        let scopedThread = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-1")
        let sampleTaskJSON = """
        {"scheduledTaskId":"sched_1","projectId":"proj-1","title":"Webhook job","prompt":"Run","schedule":{"type":"webhook"},"notificationPolicy":"always","enabled":true,"createdAt":"2026-12-20T00:00:00Z","updatedAt":"2026-12-20T00:00:00Z"}
        """

        bridge.rpcResponder = { method, _ in
            switch method {
            case "rotate_webhook_token":
                return (true, #"{"scheduledTask":\#(sampleTaskJSON)}"#, nil)
            case "list_webhook_deliveries":
                return (true, #"{"webhookDeliveries":[{"id":"whdel-1","taskId":"sched_1","receivedAt":"2026-12-20T10:00:00Z","method":"POST","bodyBytes":42,"outcome":"accepted","signatureVerified":true,"missingFields":[]}]}"#, nil)
            case "replay_webhook_delivery", "test_webhook_task":
                return (true, #"{"webhookDeliveryId":"whdel-2"}"#, nil)
            case "list_app_event_catalog":
                return (true, #"{"appEventCatalog":[{"provider":"github","connectionId":"conn-1","label":"GitHub","eventTypes":["push","pull_request"],"transport":"webhook","available":true}]}"#, nil)
            case "list_app_event_attempts":
                return (true, #"{"appEventAttempts":[{"id":"att-1","taskId":"sched_1","provider":"github","eventType":"push","receivedAt":"2026-12-20T10:00:00Z","outcome":"fired"}]}"#, nil)
            case "test_app_event_task":
                return (true, #"{"appEventAttempt":{"id":"att-2","taskId":"sched_1","provider":"github","eventType":"test","receivedAt":"2026-12-20T10:01:00Z","outcome":"fired","summary":"Build failed on main"}}"#, nil)
            case "list_computer_use_apps":
                return (true, #"{"computerUseApps":{"threadId":"thr-1","apps":[{"app":"Notes"},{"app":"Safari"}]}}"#, nil)
            case "resume_computer_use":
                return (true, #"{"computerUseState":{"emergencyStopped":true,"reason":"paused_by_user","stoppedAt":1700000123000}}"#, nil)
            case "revoke_computer_use_app":
                return (true, #"{"computerUseApps":{"threadId":"thr-1","apps":[{"app":"Safari"}]}}"#, nil)
            case "rescan_global_skills":
                return (true, #"{"globalSkills":{"globalSkillsDir":"/Users/dev/.goat/skills","skills":[{"name":"goat2","path":"/Users/dev/.goat/skills/goat2","scope":"global","enabled":true,"displayName":"GOAT 2"}]}}"#, nil)
            case "list_bot_notes", "write_bot_notes":
                return (true, #"{"notes":{"revision":"rev-2","notes":[{"index":1,"text":"hello"}],"truncated":false}}"#, nil)
            case "fleet_update_check":
                return (true, #"{"fleetUpdateCheck":{"checkedAt":"2026-12-20T12:00:00Z","checkingMore":false,"appAndServers":[{"host":"local","updateAvailable":true},{"host":"local","updateAvailable":false}],"runtimes":[{"host":"local","updateAvailable":false}],"timedOutHosts":[],"errors":[],"autoUpdate":[]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let rotated = try await client.rotateWebhookToken(environmentID: Self.hostEnvID, scheduledTaskID: "sched_1")
        XCTAssertEqual(rotated.task.id, "sched_1")
        XCTAssertEqual(try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "rotate_webhook_token" })).paramsJSON)["scheduledTaskId"] as? String, "sched_1")

        let deliveries = try await client.listWebhookDeliveries(environmentID: Self.hostEnvID, scheduledTaskID: "sched_1", deliveryID: "whdel-1")
        XCTAssertEqual(deliveries.map(\.id), ["whdel-1"])
        let listDelParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "list_webhook_deliveries" })).paramsJSON)
        XCTAssertEqual(Set(listDelParams.keys), ["scheduledTaskId", "deliveryId"])

        let replayed = try await client.replayWebhookDelivery(environmentID: Self.hostEnvID, scheduledTaskID: "sched_1", deliveryID: "whdel-1")
        XCTAssertEqual(replayed.deliveryID, "whdel-2")

        let testedWH = try await client.testWebhookTask(environmentID: Self.hostEnvID, scheduledTaskID: "sched_1", body: #"{"action":"opened"}"#)
        XCTAssertEqual(testedWH.deliveryID, "whdel-2")

        let catalog = try await client.listAppEventCatalog(environmentID: Self.hostEnvID)
        XCTAssertEqual(catalog.first?.provider, "github")

        let attempts = try await client.listAppEventAttempts(environmentID: Self.hostEnvID, scheduledTaskID: "sched_1")
        XCTAssertEqual(attempts.first?.id, "att-1")

        let testedAE = try await client.testAppEventTask(environmentID: Self.hostEnvID, scheduledTaskID: "sched_1", text: "Build failed on main")
        XCTAssertEqual(testedAE.id, "att-2")

        let cuaApps = try await client.listComputerUseApps(threadID: scopedThread)
        XCTAssertEqual(cuaApps.apps, ["Notes", "Safari"])
        XCTAssertNil(try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "list_computer_use_apps" })).paramsJSON)["machine"])

        let resumedCUA = try await client.resumeComputerUse(environmentID: Self.hostEnvID)
        XCTAssertTrue(resumedCUA.emergencyStopped)
        XCTAssertEqual(resumedCUA.reason, "paused_by_user")
        XCTAssertEqual(resumedCUA.stoppedAtMs, 1_700_000_123_000)

        let revokedCUA = try await client.revokeComputerUseApp(threadID: scopedThread, app: "Notes")
        XCTAssertEqual(revokedCUA.apps, ["Safari"])
        let revokeParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "revoke_computer_use_app" })).paramsJSON)
        XCTAssertEqual(Set(revokeParams.keys), ["threadId", "app"])

        let skills = try await client.rescanGlobalSkills(environmentID: Self.hostEnvID, includeBuiltIn: true)
        XCTAssertEqual(skills.skills.map(\.name), ["goat2"])

        let notes = try await client.listBotNotes(environmentID: Self.hostEnvID, botID: "bot-1")
        XCTAssertEqual(notes.revision, "rev-2")

        let writtenNotes = try await client.writeBotNotes(environmentID: Self.hostEnvID, botID: "bot-1", text: "hello", expectedRevision: "rev-1")
        XCTAssertEqual(writtenNotes.notes.first?.text, "hello")
        let writeNotesParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "write_bot_notes" })).paramsJSON)
        XCTAssertEqual(Set(writeNotesParams.keys), ["botId", "text", "expectedRevision"])

        // fleet_update_check defaults to hosts: ["local"] per phone_policy.rs:30
        let fleetCheck = try await client.fleetUpdateCheck(environmentID: Self.hostEnvID, includeRuntimes: true)
        XCTAssertEqual(fleetCheck.serverUpdateCount, 1)
        let fleetParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "fleet_update_check" })).paramsJSON)
        XCTAssertEqual(fleetParams["hosts"] as? [String], ["local"])
        XCTAssertEqual(fleetParams["includeRuntimes"] as? Bool, true)
    }

    // MARK: - PAR-13: Git & Workspace RPCs

    func testPar13GitAndWorkspaceRPCsClosedSchemasAndResponses() async throws {
        let (client, bridge) = makeConnectedClient()
        let scopedThread = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-1")
        let prTarget = GoatPullRequestTarget(
            environmentId: Self.hostEnvID,
            projectId: "proj-1",
            repository: "owner/repo",
            number: 42,
            host: "github.com",
            threadId: "thr-1"
        )

        bridge.rpcResponder = { method, _ in
            switch method {
            case "vcs_commits":
                return (true, #"{"threadId":"thr-1","list":{"commits":[{"sha":"deadbeef","subject":"Init","author":"Jun","committedAt":"2026-12-20T00:00:00Z","parents":[]}],"truncated":false}}"#, nil)
            case "workspace_write_file":
                return (true, #"{"workspaceFileWritten":{"relativePath":"src/main.rs","version":"v2:xyz"}}"#, nil)
            case "git_delete_branch":
                return (true, #"{"gitDeleteBranch":{"branch":"feat/old","forced":false,"deletedSha":"abc999"}}"#, nil)
            case "git_prepare_pull_request_thread":
                return (true, #"{"gitPreparePullRequestThread":{"pullRequest":{"number":7,"title":"Add feature","url":"https://github.com/owner/repo/pull/7","baseBranch":"main","headBranch":"feat/pr7","state":"open"},"branch":"feat/pr7","worktreePath":"/work/wt-pr7","isOnPullRequestHead":true}}"#, nil)
            case "pull_request_diff_file_contents":
                return (true, #"{"pullRequestDiffFileContents":{"oldContents":"old\n","newContents":"new\n"}}"#, nil)
            case "vcs_refresh_upstream":
                return (true, #"{"gitStatus":{"isRepo":true,"refName":"feat/x","hasWorkingTreeChanges":true,"aheadCount":2,"behindCount":0,"hasUpstream":true,"hasPrimaryRemote":true,"isDefaultRef":false,"sourceControlProvider":{"kind":"gitlab","name":"GitLab"},"workingTree":{"files":[]}}}"#, nil)
            case "workspace_git_status":
                return (true, #"{"workspaceGitStatus":{"entries":[{"path":"src/main.rs","status":"modified"}],"truncated":false}}"#, nil)
            case "workspace_search_contents":
                return (true, #"{"workspaceSearchContents":{"matches":[{"path":"src/main.rs","lineNumber":10,"lineContent":"fn main() {}","matchRanges":[{"start":0,"end":7}]}],"truncated":false}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        // 1. vcs_commits (must have clientRequestID == nil!)
        let commits = try await client.loadVcsCommits(threadID: scopedThread, runID: "run-1")
        XCTAssertEqual(commits.commits.first?.sha, "deadbeef")
        let commitsRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "vcs_commits" }))
        XCTAssertNil(commitsRPC.clientRequestID, "ClientFrame::VcsCommits must not send clientRequestId")
        let commitsParams = try decodeJSON(commitsRPC.paramsJSON)
        XCTAssertEqual(Set(commitsParams.keys), ["threadId", "runId"])

        // 2. workspace_write_file
        let written = try await client.writeWorkspaceFile(
            environmentID: Self.hostEnvID,
            cwd: "/work/repo",
            threadID: scopedThread,
            relativePath: "src/main.rs",
            contents: "fn main() {}\r\n",
            expectedVersion: "v1:abc",
            textFormat: WorkspaceFileTextFormat(encoding: "utf-8", bom: false, lineEnding: "crlf")
        )
        XCTAssertEqual(written.version, "v2:xyz")
        let writeParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "workspace_write_file" })).paramsJSON)
        XCTAssertEqual(Set(writeParams.keys), ["cwd", "threadId", "relativePath", "contents", "expectedVersion", "textFormat"])

        // 3. git_delete_branch
        let deletedBranch = try await client.deleteGitBranch(
            environmentID: Self.hostEnvID,
            cwd: "/work/repo",
            branch: "feat/old",
            force: false,
            threadID: "thr-1"
        )
        XCTAssertEqual(deletedBranch.deletedSHA, "abc999")
        let delParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "git_delete_branch" })).paramsJSON)
        XCTAssertEqual(Set(delParams.keys), ["cwd", "branch", "force", "threadId"])

        // 4. git_prepare_pull_request_thread
        let prepPR = try await client.preparePullRequestThread(
            environmentID: Self.hostEnvID,
            cwd: "/work/repo",
            reference: "7",
            mode: .worktree,
            threadID: "thr-1"
        )
        XCTAssertEqual(prepPR.pullRequest.number, 7)
        XCTAssertEqual(prepPR.worktreePath, "/work/wt-pr7")
        let prepParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "git_prepare_pull_request_thread" })).paramsJSON)
        XCTAssertEqual(Set(prepParams.keys), ["cwd", "reference", "mode", "threadId"])

        // 5. pull_request_diff_file_contents
        let diffContents = try await client.loadPullRequestDiffFileContents(
            target: prTarget,
            commit: nil,
            changeType: .change,
            oldPath: "a",
            newPath: "a"
        )
        XCTAssertEqual(diffContents.oldContents, "old\n")
        XCTAssertEqual(diffContents.newContents, "new\n")
        let prDiffParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "pull_request_diff_file_contents" })).paramsJSON)
        XCTAssertEqual(Set(prDiffParams.keys), ["cwd", "pullRequest", "changeType", "oldPath", "newPath", "threadId"])

        // 6. vcs_refresh_upstream (canonical GitStatusResult: top-level hasWorkingTreeChanges + sourceControlProvider.kind)
        let refreshedVcs = try await client.refreshVcsUpstream(
            environmentID: Self.hostEnvID,
            cwd: "/work/repo",
            threadID: "thr-1",
            includePR: false,
            includeBranchChanges: true
        )
        XCTAssertEqual(refreshedVcs.refName, "feat/x")
        XCTAssertEqual(refreshedVcs.aheadCount, 2)
        XCTAssertTrue(refreshedVcs.hasWorkingTreeChanges)
        XCTAssertEqual(refreshedVcs.terminology, .mergeRequest)
        XCTAssertTrue(refreshedVcs.canCreateChangeRequest)
        let refreshParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "vcs_refresh_upstream" })).paramsJSON)
        XCTAssertEqual(Set(refreshParams.keys), ["cwd", "threadId", "includePr", "includeBranchChanges"])

        // 7. workspace_git_status
        let wsStatus = try await client.loadWorkspaceGitStatus(environmentID: Self.hostEnvID, cwd: "/work/repo")
        XCTAssertEqual(wsStatus.entries.first?.path, "src/main.rs")
        XCTAssertEqual(wsStatus.entries.first?.status, "modified")

        // 8. workspace_search_contents (preserves significant whitespace in query)
        let searchRes = try await client.searchWorkspaceContents(
            environmentID: Self.hostEnvID,
            cwd: "/work/repo",
            query: " fn main ",
            limit: 100,
            caseSensitive: false,
            wholeWord: true,
            useRegex: false,
            threadID: "thr-1"
        )
        XCTAssertEqual(searchRes.matches.count, 1)
        XCTAssertEqual(searchRes.matches.first?.matchRanges.first, WorkspaceContentMatchRange(start: 0, end: 7))
        let searchParams = try decodeJSON(try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "workspace_search_contents" })).paramsJSON)
        let inputObj = try XCTUnwrap(searchParams["input"] as? [String: Any])
        XCTAssertEqual(Set(inputObj.keys), ["cwd", "query", "limit", "caseSensitive", "wholeWord", "useRegex"])
        XCTAssertEqual(inputObj["query"] as? String, " fn main ")
    }

    // MARK: - ViewModel Live Integration & Wrapper Forwarding

    @MainActor
    func testArtifactsBrowserAndViewerLiveInvalidationAndUpdateConflict() async throws {
        let (client, bridge) = makeConnectedClient()
        let artV1JSON = """
        {"artifactId":"art_11111111111111111111111111111111","title":"Doc","kind":"markdown","latestVersion":1,"latestVersionId":"artv_1","createdAtMs":1700000000000,"updatedAtMs":1700000001000,"starred":false}
        """
        let artV2JSON = """
        {"artifactId":"art_11111111111111111111111111111111","title":"Doc","kind":"markdown","latestVersion":2,"latestVersionId":"artv_2","createdAtMs":1700000000000,"updatedAtMs":1700000002000,"starred":false}
        """

        bridge.rpcResponder = { method, _ in
            switch method {
            case "artifact_list":
                return (true, #"{"artifactList":{"artifacts":[\#(artV1JSON)]}}"#, nil)
            case "artifact_update":
                return (false, nil, "version_conflict: artifact changed")
            default:
                return (true, "{}", nil)
            }
        }

        let browserModel = ArtifactsBrowserModel(client: client, machineID: Self.hostEnvID, machineLabel: "Studio Mac")
        await browserModel.loadList(connected: true)
        guard case .ready(let initialRecords, _) = browserModel.listState else {
            return XCTFail("Expected browser ready state")
        }
        XCTAssertEqual(initialRecords.first?.latestVersion, 1)

        let liveTask = Task { await browserModel.observeLiveChanges(connected: true) }
        await Task.yield()

        let subObj = bridge.rawFramesSent
            .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .last(where: { ($0["type"] as? String) == "subscribe_artifacts" })
        let subID = try XCTUnwrap(subObj?["subId"] as? String)
        let epochBefore = browserModel.cacheEpoch

        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"artifact_changed","subId":"\#(subID)","artifact":\#(artV2JSON),"deleted":false}"#
        )

        // Yield until the MainActor loop reconciles the live event.
        for _ in 0..<20 {
            if browserModel.cacheEpoch > epochBefore { break }
            await Task.yield()
        }
        XCTAssertGreaterThan(browserModel.cacheEpoch, epochBefore)
        if case .ready(let updatedRecords, _) = browserModel.listState {
            XCTAssertEqual(updatedRecords.first?.latestVersion, 2)
        } else {
            XCTFail("Expected updated ready state")
        }

        liveTask.cancel()
        await liveTask.value

        let unsubFrame = bridge.rawFramesSent
            .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .last(where: { ($0["type"] as? String) == "unsubscribe" && ($0["subId"] as? String) == subID })
        XCTAssertNotNil(unsubFrame, "Cancelling observeLiveChanges must emit unsubscribe")

        // Verify ArtifactViewerModel surfaces version_conflict cleanly on performUpdate.
        let record = ArtifactRecord(
            artifactId: "art_11111111111111111111111111111111",
            title: "Doc",
            kind: "markdown",
            latestVersion: 1,
            latestVersionId: "artv_1",
            updatedAt: Date(),
            createdAt: Date()
        )
        let viewer = ArtifactViewerModel(
            route: ArtifactViewerRoute(
                machineID: Self.hostEnvID,
                machineLabel: "Studio Mac",
                artifactID: record.artifactId,
                record: record
            ),
            client: client
        )
        await viewer.start(connected: false, connecting: false)
        let ok = await viewer.performUpdate(text: "stale edit")
        XCTAssertFalse(ok)
        XCTAssertEqual(viewer.actionError, "This artifact changed. Refresh and try again.")
    }

    @MainActor
    func testSettingsSecondaryOpsViewModelsAndCutoverForwarding() async throws {
        let (client, bridge) = makeConnectedClient()
        let protectedGate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: nil,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedGate
        )
        let migrator = LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedGate)
        let gate = BootstrapCutoverGate(migrator: migrator)
        _ = await gate.awaitMigration(waitForUnlock: false)
        let gated = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)

        bridge.rpcResponder = { method, _ in
            switch method {
            case "list_webhook_deliveries":
                return (true, #"{"webhookDeliveries":[{"id":"whdel-9","taskId":"sched_9","receivedAt":"2026-12-20T12:00:00Z","method":"POST","bodyBytes":10,"outcome":"accepted","signatureVerified":true,"missingFields":[]}]}"#, nil)
            case "list_computer_use_apps":
                return (true, #"{"computerUseApps":{"threadId":"thr-1","apps":[{"app":"Terminal"}]}}"#, nil)
            case "rescan_global_skills":
                return (true, #"{"globalSkills":{"globalSkillsDir":"/skills","skills":[{"name":"dev","path":"/skills/dev","scope":"global","enabled":true}]}}"#, nil)
            case "fleet_update_check":
                return (true, #"{"fleetUpdateCheck":{"checkedAt":"2026-12-20T12:00:00Z","checkingMore":false,"appAndServers":[],"runtimes":[],"timedOutHosts":[],"errors":[],"autoUpdate":[]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let whModel = SettingsWebhookAndAppEventsModel(
            environmentID: Self.hostEnvID,
            scheduledTaskID: "sched_9",
            client: gated
        )
        await whModel.loadWebhookDeliveries()
        XCTAssertEqual(whModel.deliveries.map { $0.id }, ["whdel-9"])

        let opsVM = SettingsSecondaryOpsViewModel(
            environmentID: Self.hostEnvID,
            threadID: HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-1"),
            client: gated
        )
        await opsVM.loadComputerUseApps()
        XCTAssertEqual(opsVM.computerUseApps, ["Terminal"])
        await opsVM.rescanGlobalSkills()
        XCTAssertEqual(opsVM.globalSkills.map { $0.name }, ["dev"])
        await opsVM.checkFleetUpdates()
        XCTAssertEqual(opsVM.fleetUpdateCheck?.checkingMore, false)
    }

    // MARK: - Review R1 P1 Regression Tests

    func testLiveSubscriptionHubDropsUnknownNonEmptySubIdWithoutLeaking() async throws {
        let (client, bridge) = makeConnectedClient()
        let stream = client.subscribeVcsBranch(environmentID: Self.hostEnvID, cwd: "/work/repo", threadID: "thr-1")
        let subObj = try decodeJSON(try XCTUnwrap(bridge.rawFramesSent.last?.text))
        let validSubID = try XCTUnwrap(subObj["subId"] as? String)

        let delivered = ParityTestEventBox<LiveVcsBranchSubscriptionEvent>()
        let exp = XCTestExpectation(description: "only valid subId delivered")
        let task = Task {
            for await ev in stream {
                delivered.set(ev)
                exp.fulfill()
            }
        }
        await Task.yield()

        // Emit frame with an unregistered/stale subId — must NOT leak to our active subscriber!
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"vcs_branch_changed","subId":"stale-other-sub","cwd":"/work/other","refName":"wrong-branch","isRepo":true}"#
        )
        await Task.yield()
        XCTAssertNil(delivered.get(), "Frame with unregistered non-empty subId must be dropped")

        // Now emit for our real subId and confirm delivery.
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"vcs_branch_changed","subId":"\#(validSubID)","cwd":"/work/repo","refName":"right-branch","isRepo":true}"#
        )
        await fulfillment(of: [exp], timeout: 2.0)
        XCTAssertEqual(delivered.get()?.refName, "right-branch")

        task.cancel()
        await task.value
    }

    @MainActor
    func testPullRequestsViewModelLiveRefreshBypasses20sCache() async throws {
        let (client, bridge) = makeConnectedClient()
        bridge.rpcResponder = { method, _ in
            if method == "pull_request_list" {
                return (true, #"{"pullRequestList":{"items":[],"totalCount":0,"hasMore":false}}"#, nil)
            }
            return (true, "{}", nil)
        }

        let coordinator = PullRequestCoordinatorStore(client: client)
        let vm = PullRequestsViewModel(coordinator: coordinator)
        await vm.load(refresh: false)
        let countAfterInitialLoad = bridge.recordedRPCs.filter { $0.method == "pull_request_list" }.count
        XCTAssertEqual(countAfterInitialLoad, 1)

        let subTask = Task { await vm.observeLiveRefreshes() }
        await Task.yield()
        let subObj = bridge.rawFramesSent
            .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .last(where: { ($0["type"] as? String) == "subscribe_pull_request_refreshes" })
        let subID = try XCTUnwrap(subObj?["subId"] as? String)

        // First epoch establishes baseline without redundant reload.
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"pull_request_refreshes","subId":"\#(subID)","epoch":1}"#
        )
        for _ in 0..<20 {
            if vm.lastRefreshEpoch == 1 { break }
            await Task.yield()
        }
        XCTAssertEqual(vm.lastRefreshEpoch, 1)
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "pull_request_list" }.count, 1)

        // Subsequent epoch bump MUST bypass 20s cache with `refresh: true`!
        bridge.emitInboundFrame(
            environmentID: Self.hostEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"pull_request_refreshes","subId":"\#(subID)","epoch":2}"#
        )
        for _ in 0..<40 {
            if bridge.recordedRPCs.filter({ $0.method == "pull_request_list" }).count >= 2 { break }
            await Task.yield()
        }
        let listRPCs = bridge.recordedRPCs.filter { $0.method == "pull_request_list" }
        XCTAssertEqual(listRPCs.count, 2, "Live epoch bump must bypass 20s cache and query host")
        let lastParams = try decodeJSON(try XCTUnwrap(listRPCs.last?.paramsJSON))
        XCTAssertEqual(lastParams["refresh"] as? Bool, true)

        subTask.cancel()
        await subTask.value
    }
}
