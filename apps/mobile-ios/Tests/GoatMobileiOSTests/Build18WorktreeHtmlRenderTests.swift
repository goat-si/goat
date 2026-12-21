import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Build18WorktreeHtmlRenderTests: XCTestCase {
    private static let hostEnvID = "11111111-2222-3333-4444-555555555555"
    private static let secondHostEnvID = "22222222-3333-4444-5555-666666666666"
    private static let penNodeID = "pennode26charbase32ident01"
    private static let secondPenNodeID = "pennode26charbase32ident02"
    private static let peerEnvID = "66666666-7777-8888-9999-aaaaaaaaaaaa"

    private func makeConnectedClient(
        connected: Bool = true,
        includeSecondMachine: Bool = false
    ) -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.b18.worktree.html.\(UUID().uuidString)"
        )
        var machines = [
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
        ]
        if includeSecondMachine {
            machines.append(
                PersistedPairedMachineRecord(
                    environmentID: Self.secondHostEnvID,
                    nodeID: Self.secondPenNodeID,
                    displayName: "Mini Mac",
                    remoteNoisePubB64: "bm9pc2VwdWIy",
                    relays: ["https://relay.example"],
                    direct: [],
                    hostAddress: "mini.local",
                    routeKindRaw: "penRelay"
                )
            )
        }
        store.savePairedMachines(machines)
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000,
            enableNetworkMonitor: false
        )
        if connected {
            client.lock.withLock {
                client.socketIDByEnv[Self.hostEnvID] = "sock-1"
                client.connectionStatusByEnv[Self.hostEnvID] = .online
                if includeSecondMachine {
                    client.socketIDByEnv[Self.secondHostEnvID] = "sock-2"
                    client.connectionStatusByEnv[Self.secondHostEnvID] = .online
                }
            }
            for (envID, sockID, label) in [
                (Self.hostEnvID, "sock-1", "Studio Mac"),
            ] + (includeSecondMachine ? [(Self.secondHostEnvID, "sock-2", "Mini Mac")] : []) {
                let helloPayload: [String: Any] = [
                    "type": "phone_hello",
                    "environmentId": envID,
                    "label": label,
                    "trustLevel": "owner",
                    "scopes": [
                        "orchestration:read",
                        "orchestration:operate",
                        "settings:write",
                        "terminal:operate",
                        "source-control:write",
                    ],
                    "hello": ["capabilities": ["pool_brain"]],
                ]
                bridge.emitInboundFrame(
                    environmentID: envID,
                    socketID: sockID,
                    rawJSON: LiveGoatCoreClientProjections.encodeJSON(helloPayload)
                )
            }
        }
        return (client, bridge)
    }

    private func makeSummary(
        id: String = "thr-b18-1",
        machineID: String = hostEnvID
    ) -> ThreadSummary {
        ThreadSummary(
            id: id,
            title: "Build 18 Test Thread",
            projectName: "goat",
            machineName: "Studio Mac",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: false,
            machineID: machineID,
            projectID: "proj-1"
        )
    }

    // MARK: - 1. Worktree Setup Snapshot Parsing, Host-Scoped Matching & Visibility (B18-THR-01)

    func testWorktreeSetupSnapshotParsingHostScopedMatchingAndSequenceRetention() throws {
        let json: [String: Any] = [
            "threadId": "thr-wt-1",
            "phase": "running",
            "startedAt": "2026-12-21T10:00:00Z",
            "branch": "goat2_ios_b18",
            "baseRef": "origin/goat2",
            "worktreePath": "/Users/dev/worktrees/goat2_ios_b18",
            "setupScript": [
                "name": "pnpm install",
                "command": "pnpm install --frozen-lockfile",
                "terminalId": "term-setup-1",
            ],
            "stages": [
                ["id": "fetch", "status": "done", "startedAt": "2026-12-21T10:00:00Z", "endedAt": "2026-12-21T10:00:02Z"],
                ["id": "checkout", "status": "done", "startedAt": "2026-12-21T10:00:02Z", "endedAt": "2026-12-21T10:00:05Z", "percent": 100],
                ["id": "submodules", "status": "skipped", "detail": "none"],
                [
                    "id": "setup-script",
                    "status": "running",
                    "startedAt": "2026-12-21T10:00:05Z",
                    "tail": ["Resolving packages...", "Linking dependencies..."],
                ],
                ["id": "agent", "status": "pending"],
            ],
            "sequence": 4,
        ]
        let parsed = try XCTUnwrap(WorktreeSetupSnapshot.parse(from: json))
        XCTAssertEqual(parsed.threadID, "thr-wt-1")
        XCTAssertEqual(parsed.phase, .running)
        XCTAssertEqual(parsed.branch, "goat2_ios_b18")
        XCTAssertEqual(parsed.baseRef, "origin/goat2")
        XCTAssertEqual(parsed.setupScript?.name, "pnpm install")
        XCTAssertEqual(parsed.stages.count, 5)
        XCTAssertEqual(parsed.stages[3].tail, ["Resolving packages...", "Linking dependencies..."])
        XCTAssertEqual(parsed.sequence, 4)

        // P1-5: canonical raw wire threadId (`thr-wt-1`) must match host-scoped `env-1::thr-wt-1`,
        // while mismatched host-scoped environments (`env-1::thr-wt-1` vs `env-2::thr-wt-1`) must be rejected.
        let scopedThreadID = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-wt-1")
        let otherEnvScopedID = HostScopedThreadID.format(environmentID: Self.secondHostEnvID, threadID: "thr-wt-1")
        XCTAssertEqual(WorktreeSetupLogic.resolveSnapshot(threadID: scopedThreadID, latest: parsed, held: nil), parsed)
        XCTAssertFalse(WorktreeSetupLogic.threadIDsMatch(scopedThreadID, otherEnvScopedID))

        // Newer sequence replaces held; older sequence or nil preserves held; switching threads clears held.
        let older = WorktreeSetupSnapshot(
            threadID: "thr-wt-1", phase: .running, startedAt: parsed.startedAt, endedAt: nil,
            branch: nil, baseRef: nil, worktreePath: nil, setupScript: nil, stages: [], error: nil, sequence: 2
        )
        let settled = WorktreeSetupSnapshot(
            threadID: "thr-wt-1", phase: .done, startedAt: parsed.startedAt, endedAt: Date(),
            branch: parsed.branch, baseRef: parsed.baseRef, worktreePath: parsed.worktreePath,
            setupScript: parsed.setupScript, stages: parsed.stages, error: nil, sequence: 5
        )
        XCTAssertEqual(WorktreeSetupLogic.resolveSnapshot(threadID: scopedThreadID, latest: older, held: parsed), parsed)
        XCTAssertEqual(WorktreeSetupLogic.resolveSnapshot(threadID: scopedThreadID, latest: nil, held: parsed), parsed)
        XCTAssertEqual(WorktreeSetupLogic.resolveSnapshot(threadID: scopedThreadID, latest: settled, held: parsed), settled)
        XCTAssertNil(WorktreeSetupLogic.resolveSnapshot(threadID: "thr-other", latest: nil, held: settled))
    }

    func testWorktreeSetupHandoffVisibilityDerivationAndPriorRunIsolation() throws {
        // P3-4: stale failed embedded snapshot from prior run must NOT hijack a fresh `.preparing` run.
        let staleFailedJSON = #"{"threadId":"thr-prep","phase":"failed","stages":[{"id":"fetch","status":"failed"}],"error":"old fetch failed","sequence":2}"#
        let staleActivity = ThreadFeedActivity(
            id: "ws-old-fail",
            createdAt: Date(timeIntervalSince1970: 1_700_000_000),
            runID: "run-old",
            kind: .systemNotice,
            lifecycle: .failed,
            action: .other,
            label: "Workspace preparation failed",
            detail: staleFailedJSON,
            indicatesFailure: true,
            isProminentItem: true
        )
        let preparingRun = ThreadFeedRun(runID: "run-new", status: .preparing, startedAt: Date(timeIntervalSince1970: 1_700_000_100))
        let preparingDetail = ThreadDetailSnapshot(
            summary: makeSummary(id: "thr-prep"),
            messages: [],
            activeModelLabel: "Claude",
            feed: ThreadFeedSource(entries: [.activity(staleActivity)], latestRun: preparingRun),
            workspaceRoot: "/repo/wt"
        )
        let derivedRunning = try XCTUnwrap(WorktreeSetupLogic.deriveSnapshot(from: preparingDetail))
        XCTAssertEqual(derivedRunning.phase, .running)
        XCTAssertEqual(derivedRunning.worktreePath, "/repo/wt")
        XCTAssertEqual(derivedRunning.stages.map(\.id), [.fetch, .checkout, .submodules, .setupScript])

        // Workspace preparation failure item projected from `LiveGoatCoreClientFeedProjection+CompletedItems.swift:394`.
        let failureActivity = ThreadFeedActivity(
            id: "ws-prep-fail-1",
            createdAt: Date(timeIntervalSince1970: 1_700_000_010),
            runID: "run-1",
            kind: .systemNotice,
            lifecycle: .failed,
            action: .other,
            label: "Workspace preparation failed",
            detail: "git fetch origin failed: authentication required\nfatal: could not read Username",
            indicatesFailure: true,
            isProminentItem: true
        )
        let failedDetail = ThreadDetailSnapshot(
            summary: makeSummary(id: "thr-prep"),
            messages: [],
            activeModelLabel: "Claude",
            feed: ThreadFeedSource(
                entries: [.activity(failureActivity)],
                latestRun: ThreadFeedRun(runID: "run-1", status: .failed)
            )
        )
        let derivedFailed = try XCTUnwrap(WorktreeSetupLogic.deriveSnapshot(from: failedDetail))
        XCTAssertEqual(derivedFailed.phase, .failed)
        XCTAssertTrue(WorktreeSetupLogic.wentWrong(derivedFailed))
        XCTAssertNotNil(WorktreeSetupLogic.resolveVisible(live: derivedFailed, latestRun: failedDetail.feed?.latestRun, followUpSent: false))

        // Unrelated system notice error must NOT produce a bogus worktree setup card.
        let unrelatedNotice = ThreadFeedActivity(
            id: "notice-auth-1",
            createdAt: Date(timeIntervalSince1970: 1_700_000_020),
            runID: "run-2",
            kind: .systemNotice,
            lifecycle: .failed,
            action: .other,
            label: "Session expired",
            detail: "Please sign in again.",
            indicatesFailure: true,
            isProminentItem: true
        )
        let unrelatedDetail = ThreadDetailSnapshot(
            summary: makeSummary(id: "thr-unrelated"),
            messages: [],
            activeModelLabel: "Claude",
            feed: ThreadFeedSource(entries: [.activity(unrelatedNotice)], latestRun: ThreadFeedRun(runID: "run-2", status: .completed))
        )
        XCTAssertNil(WorktreeSetupLogic.deriveSnapshot(from: unrelatedDetail))

        // P2-4: Healthy `.done` snapshot stays silent once the turn has started, even without an explicit `.agent` stage.
        let healthyDoneNoAgentStage = WorktreeSetupSnapshot(
            threadID: "thr-prep",
            phase: .done,
            startedAt: Date(timeIntervalSince1970: 1_700_000_000),
            endedAt: Date(timeIntervalSince1970: 1_700_000_008),
            branch: "main",
            baseRef: "origin/main",
            worktreePath: "/repo/wt",
            setupScript: nil,
            stages: [
                WorktreeSetupStage(id: .fetch, status: .done),
                WorktreeSetupStage(id: .checkout, status: .done),
                WorktreeSetupStage(id: .submodules, status: .skipped),
                WorktreeSetupStage(id: .setupScript, status: .skipped),
            ],
            error: nil,
            sequence: 3
        )
        XCTAssertFalse(WorktreeSetupLogic.wentWrong(healthyDoneNoAgentStage))
        XCTAssertNil(WorktreeSetupLogic.resolveVisible(
            live: healthyDoneNoAgentStage,
            latestRun: ThreadFeedRun(runID: "run-1", status: .running, startedAt: Date()),
            followUpSent: false
        ))
    }

    // MARK: - 2. Cancel RPC Classifier, Multi-Machine Fallback & Thread-Switch Race Safety (B18-THR-01)

    func testCancelWorktreeSetupClassifierMatchesBadFrameAndTrustsExplicitReasons() {
        XCTAssertTrue(ThreadWorktreeSetupCancelClassifier.shouldFallbackToStopThread(
            error: LiveStructuredRPCError(reason: "bad_frame", message: "not a valid cancel_worktree_setup frame")
        ))
        XCTAssertTrue(ThreadWorktreeSetupCancelClassifier.shouldFallbackToStopThread(
            error: GoatCoreError.rpcFailure(message: "unknown frame type: cancel_worktree_setup")
        ))
        XCTAssertTrue(ThreadWorktreeSetupCancelClassifier.shouldFallbackToStopThread(
            reason: "unsupported",
            message: "method not implemented"
        ))

        // P3-3: explicit non-fallback structured reason (`not_found` with "unknown thread") must NOT fall back.
        XCTAssertFalse(ThreadWorktreeSetupCancelClassifier.shouldFallbackToStopThread(
            error: LiveStructuredRPCError(reason: "not_found", message: "unknown thread id")
        ))
        XCTAssertFalse(ThreadWorktreeSetupCancelClassifier.shouldFallbackToStopThread(
            error: GoatCoreError.rpcFailure(message: "unknown thread id")
        ))
        XCTAssertFalse(ThreadWorktreeSetupCancelClassifier.shouldFallbackToStopThread(
            error: LiveStructuredRPCError(reason: "not_authorized", message: "missing orchestration:operate scope")
        ))
        XCTAssertFalse(ThreadWorktreeSetupCancelClassifier.shouldFallbackToStopThread(
            error: GoatCoreError.environmentOffline(environmentID: Self.hostEnvID)
        ))
        XCTAssertFalse(ThreadWorktreeSetupCancelClassifier.shouldFallbackToStopThread(
            error: GoatCoreError.authExpired(environmentID: Self.hostEnvID)
        ))
    }

    @MainActor
    func testLiveCancelWorktreeSetupFallbackPreservesMachineIDRemoteTargetAndCutoverGating() async throws {
        // P1-4: Multi-machine setup where machine 1 is active/first, and an UNSCOPED thread lives on machine 2.
        // `bad_frame` fallback must dispatch `stop_thread` on machine 2 (sock-2), NEVER machine 1.
        let (multiClient, multiBridge) = makeConnectedClient(includeSecondMachine: true)
        multiBridge.rpcStructuredResponder = { method, _ in
            switch method {
            case "cancel_worktree_setup":
                return (false, nil, "bad_frame", "not a valid cancel_worktree_setup frame")
            case "stop_thread":
                return (true, #"{"ok":true}"#, nil, nil)
            default:
                return (true, "{}", nil, nil)
            }
        }
        try await multiClient.cancelWorktreeSetup(threadID: "thr-unscoped-m2", machineID: Self.secondHostEnvID)
        let m2Cancel = try XCTUnwrap(multiBridge.recordedRPCs.first(where: { $0.method == "cancel_worktree_setup" }))
        let m2Stop = try XCTUnwrap(multiBridge.recordedRPCs.first(where: { $0.method == "stop_thread" }))
        XCTAssertEqual(m2Cancel.environmentID, Self.secondHostEnvID)
        XCTAssertEqual(m2Stop.environmentID, Self.secondHostEnvID)

        // Remote fleet-relayed thread (`goat2-remote:<peer>:<inner>`): forwards `machine` on BOTH RPCs.
        let (remoteClient, remoteBridge) = makeConnectedClient()
        remoteBridge.rpcStructuredResponder = { method, _ in
            switch method {
            case "cancel_worktree_setup":
                return (false, nil, "bad_frame", "not a valid cancel_worktree_setup frame")
            case "stop_thread":
                return (true, #"{"ok":true}"#, nil, nil)
            default:
                return (true, "{}", nil, nil)
            }
        }
        let remoteThread = HostScopedThreadID.format(
            environmentID: Self.hostEnvID,
            threadID: "goat2-remote:\(Self.peerEnvID):thr-wt-remote"
        )
        let pdGate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let cutoverGate = BootstrapCutoverGate(
            migrator: LegacyExpoSecureStoreMigrator(
                reader: LegacyExpoSecureStoreReader(backend: InMemoryKeychainBackend(), protectedDataGate: pdGate),
                protectedDataGate: pdGate,
                localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/b18-wt.db")
            )
        )
        _ = await cutoverGate.awaitMigration(waitForUnlock: false)
        let gated = CutoverGatedGoatCoreClient(underlying: remoteClient, cutoverGate: cutoverGate)
        try await gated.cancelWorktreeSetup(threadID: remoteThread, machineID: Self.hostEnvID)

        let cancelRPC = try XCTUnwrap(remoteBridge.recordedRPCs.first(where: { $0.method == "cancel_worktree_setup" }))
        let cancelParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(cancelRPC.paramsJSON))
        XCTAssertEqual(cancelParams["threadId"] as? String, "thr-wt-remote")
        XCTAssertEqual((cancelParams["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerEnvID)

        let stopRPC = try XCTUnwrap(remoteBridge.recordedRPCs.first(where: { $0.method == "stop_thread" }))
        let stopParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(stopRPC.paramsJSON))
        XCTAssertEqual(stopParams["threadId"] as? String, "thr-wt-remote")
        XCTAssertEqual((stopParams["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerEnvID)

        // Non-fallback error (`not_authorized`) must NOT fall back to `stop_thread` and surfaces error.
        let (deniedClient, deniedBridge) = makeConnectedClient()
        deniedBridge.rpcStructuredResponder = { method, _ in
            if method == "cancel_worktree_setup" {
                return (false, nil, "not_authorized", "missing orchestration:operate scope")
            }
            return (true, "{}", nil, nil)
        }
        let localScoped = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-wt-denied")
        let deniedVM = ThreadDetailViewModel(threadID: localScoped, machineID: Self.hostEnvID, client: deniedClient)
        let deniedController = ThreadWorktreeSetupController()
        let preparingDetail = ThreadDetailSnapshot(
            summary: makeSummary(id: localScoped, machineID: Self.hostEnvID),
            messages: [],
            activeModelLabel: "Claude",
            feed: ThreadFeedSource(entries: [], latestRun: ThreadFeedRun(runID: "r1", status: .preparing, startedAt: Date()))
        )
        deniedController.sync(with: preparingDetail, threadID: localScoped)
        let deniedResult = await deniedController.cancelSetup(viewModel: deniedVM)
        XCTAssertFalse(deniedResult)
        XCTAssertNotNil(deniedController.cancelErrorMessage)
        XCTAssertEqual(deniedController.heldSnapshot?.phase, .running)
        XCTAssertFalse(deniedBridge.recordedRPCs.contains(where: { $0.method == "stop_thread" }))
    }

    @MainActor
    func testCancelSetupThreadSwitchDoesNotCorruptNextThreadState() async throws {
        // P1-3: Start cancel on Thread A while RPC is suspended; switch controller to Thread B before Thread A settles.
        let (client, bridge) = makeConnectedClient()
        // Leave responders nil so `req-1` stays pending until we explicitly emit its completion batch.
        bridge.rpcResponder = nil
        bridge.rpcStructuredResponder = nil

        let threadA = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-A")
        let threadB = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-B")
        let vmA = ThreadDetailViewModel(threadID: threadA, machineID: Self.hostEnvID, client: client)

        let detailA = ThreadDetailSnapshot(
            summary: makeSummary(id: threadA, machineID: Self.hostEnvID),
            messages: [],
            activeModelLabel: "Claude",
            feed: ThreadFeedSource(entries: [], latestRun: ThreadFeedRun(runID: "rA", status: .preparing, startedAt: Date()))
        )
        let detailB = ThreadDetailSnapshot(
            summary: makeSummary(id: threadB, machineID: Self.hostEnvID),
            messages: [],
            activeModelLabel: "Claude",
            feed: ThreadFeedSource(entries: [], latestRun: ThreadFeedRun(runID: "rB", status: .preparing, startedAt: Date()))
        )

        let controller = ThreadWorktreeSetupController()
        controller.sync(with: detailA, threadID: threadA)
        controller.isSheetPresented = true

        let cancelTask = Task { @MainActor in
            await controller.cancelSetup(viewModel: vmA)
        }
        // Bounded poll for the in-flight RPC to be recorded on the fake bridge.
        for _ in 0..<200 {
            if bridge.recordedRPCs.contains(where: { $0.method == "cancel_worktree_setup" }) { break }
            try await Task.sleep(for: .milliseconds(5)) // discipline-allow: test-fixed-sleep bounded poll interval for in-memory mock bridge
        }
        XCTAssertTrue(bridge.recordedRPCs.contains(where: { $0.method == "cancel_worktree_setup" }))
        XCTAssertTrue(controller.isCancelling)

        // Switch active thread to Thread B and open Thread B's sheet while Thread A's cancel is still in flight.
        controller.sync(with: detailB, threadID: threadB)
        controller.isSheetPresented = true
        XCTAssertEqual(controller.activeThreadID, threadB)
        XCTAssertFalse(controller.isCancelling)
        XCTAssertEqual(controller.heldSnapshot?.phase, .running)

        // Settle Thread A's suspended RPC with a non-fallback error and verify Thread B is completely untouched.
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.rpcResponseReceived(
                environmentID: Self.hostEnvID,
                requestID: "req-1",
                ok: false,
                resultJSON: nil,
                errorCode: "not_authorized",
                errorMessage: "Thread A cancel denied"
            )],
            hasMore: false
        ))
        let cancelOutcome = await cancelTask.value
        XCTAssertFalse(cancelOutcome)
        XCTAssertEqual(controller.activeThreadID, threadB)
        XCTAssertEqual(controller.heldSnapshot?.phase, .running)
        XCTAssertTrue(controller.isSheetPresented)
        XCTAssertNil(controller.cancelErrorMessage)
    }

    // MARK: - 3. threadFeedAttachmentURL Wiring, Cross-Machine Isolation & Card State Machine

    @MainActor
    func testHtmlRenderAttachmentURLResolvesLocalRemoteAndIsolatesAcrossMachinesWhenMachineIDNil() async throws {
        // 1. Local paired environment: create_asset_url -> Pen HTTP -> LiveLoopbackAssetServer -> non-nil sync resolver.
        let (localClient, localBridge) = makeConnectedClient()
        let localCache = ThreadFeedAttachmentURLCache()
        localBridge.rpcResponder = { method, _ in
            if method == "create_asset_url" {
                return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok-local/chart.html","expiresAt":4102444800000}}"#, nil)
            }
            return (true, "{}", nil)
        }
        localBridge.penHttpFetchHandler = { req, _ in
            XCTAssertEqual(req.path, "/api/assets/tok-local/chart.html")
            return PenHttpBinaryResponse(
                status: 200,
                contentType: "text/html; charset=utf-8",
                data: Data("<!doctype html><h1>Local Render</h1>".utf8)
            )
        }
        let localThread = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-html-local")
        let localVM = ThreadDetailViewModel(threadID: localThread, machineID: Self.hostEnvID, client: localClient)
        let localSyncResolver = localVM.threadFeedAttachmentURLResolver(cache: localCache)
        let localAsyncLoader = try XCTUnwrap(localVM.makeThreadFeedAttachmentURLLoader(cache: localCache))

        XCTAssertNil(localSyncResolver("att-html-local"))
        let resolvedLocalAsset = try await localAsyncLoader("att-html-local")
        XCTAssertTrue(LiveHtmlSecurityPolicy.isValidAssetSourceURL(resolvedLocalAsset.url))
        XCTAssertEqual(resolvedLocalAsset.url.host, "127.0.0.1")
        XCTAssertEqual(localSyncResolver("att-html-local"), resolvedLocalAsset.url)

        let localRPC = try XCTUnwrap(localBridge.recordedRPCs.first(where: { $0.method == "create_asset_url" }))
        let localParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(localRPC.paramsJSON))
        XCTAssertEqual(localParams["threadId"] as? String, "thr-html-local")
        XCTAssertEqual(localParams["attachmentId"] as? String, "att-html-local")
        XCTAssertNil(localParams["machine"])

        // Invalidator evicts the cached URL so Retry fetches fresh capability URLs.
        let invalidator = localVM.makeThreadFeedAttachmentURLInvalidator(cache: localCache)
        invalidator("att-html-local")
        XCTAssertNil(localSyncResolver("att-html-local"))

        // 2. Remote fleet-relayed environment (`goat2-remote:<peer>:<inner>`): routes via hub with `machine`.
        let (remoteClient, remoteBridge) = makeConnectedClient()
        let remoteCache = ThreadFeedAttachmentURLCache()
        remoteBridge.rpcResponder = { method, _ in
            if method == "create_asset_url" {
                return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok-remote/viz.html","expiresAt":4102444800000}}"#, nil)
            }
            return (true, "{}", nil)
        }
        remoteBridge.penHttpFetchHandler = { req, _ in
            XCTAssertEqual(req.path, "/api/assets/tok-remote/viz.html")
            return PenHttpBinaryResponse(
                status: 200,
                contentType: "text/html; charset=utf-8",
                data: Data("<!doctype html><h1>Remote Render</h1>".utf8)
            )
        }
        let remoteThread = HostScopedThreadID.format(
            environmentID: Self.hostEnvID,
            threadID: "goat2-remote:\(Self.peerEnvID):thr-html-remote"
        )
        let remoteVM = ThreadDetailViewModel(threadID: remoteThread, machineID: Self.hostEnvID, client: remoteClient)
        let remoteSyncResolver = remoteVM.threadFeedAttachmentURLResolver(cache: remoteCache)
        let remoteAsyncLoader = try XCTUnwrap(remoteVM.makeThreadFeedAttachmentURLLoader(cache: remoteCache))

        let resolvedRemoteAsset = try await remoteAsyncLoader("att-html-remote")
        XCTAssertTrue(LiveHtmlSecurityPolicy.isValidAssetSourceURL(resolvedRemoteAsset.url))
        XCTAssertEqual(remoteSyncResolver("att-html-remote"), resolvedRemoteAsset.url)

        let remoteRPC = try XCTUnwrap(remoteBridge.recordedRPCs.first(where: { $0.method == "create_asset_url" }))
        let remoteParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(remoteRPC.paramsJSON))
        XCTAssertEqual(remoteParams["threadId"] as? String, "thr-html-remote")
        XCTAssertEqual(remoteParams["attachmentId"] as? String, "att-html-remote")
        XCTAssertEqual((remoteParams["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerEnvID)

        // 3. P1-2: Cross-machine cache isolation when `machineID == nil` and two machines share raw `threadID`.
        let sharedCache = ThreadFeedAttachmentURLCache()
        let vmMachineA = ThreadDetailViewModel(threadID: "thr-shared", machineID: nil, client: localClient)
        vmMachineA.loadState = .loaded(ThreadDetailSnapshot(
            summary: makeSummary(id: "thr-shared", machineID: Self.hostEnvID),
            messages: [], activeModelLabel: "Claude"
        ))
        let vmMachineB = ThreadDetailViewModel(threadID: "thr-shared", machineID: nil, client: localClient)
        vmMachineB.loadState = .loaded(ThreadDetailSnapshot(
            summary: makeSummary(id: "thr-shared", machineID: Self.secondHostEnvID),
            messages: [], activeModelLabel: "Claude"
        ))
        let urlA = URL(string: "https://machine-a.example/api/assets/tok/a.html")!
        let urlB = URL(string: "https://machine-b.example/api/assets/tok/b.html")!
        sharedCache.store(scope: vmMachineA.resolvedAttachmentCacheScope, attachmentID: "att-1", url: urlA, expiresAt: Date().addingTimeInterval(300))
        sharedCache.store(scope: vmMachineB.resolvedAttachmentCacheScope, attachmentID: "att-1", url: urlB, expiresAt: Date().addingTimeInterval(300))
        XCTAssertEqual(vmMachineA.threadFeedAttachmentURLResolver(cache: sharedCache)("att-1"), urlA)
        XCTAssertEqual(vmMachineB.threadFeedAttachmentURLResolver(cache: sharedCache)("att-1"), urlB)
    }

    @MainActor
    func testHtmlRenderCardStateHandlesIdentitySwitchExpiryAndErrorReachability() throws {
        // P1-1: Verify `ThreadHtmlRenderCardState` never leaks a previous attachment/thread URL,
        // never returns an expired capability URL, and makes error/Retry UI reachable after prior success.
        let scopeA = ThreadFeedAttachmentCacheScope(environmentID: Self.hostEnvID, threadID: "thr-1")
        let scopeB = ThreadFeedAttachmentCacheScope(environmentID: Self.secondHostEnvID, threadID: "thr-1")
        let idA1 = ThreadHtmlRenderCardState.Identity(scope: scopeA, slotID: "slot-1", attachmentID: "att-1")
        let idA2 = ThreadHtmlRenderCardState.Identity(scope: scopeA, slotID: "slot-1", attachmentID: "att-2")
        let idB1 = ThreadHtmlRenderCardState.Identity(scope: scopeB, slotID: "slot-1", attachmentID: "att-1")

        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let url1 = URL(string: "http://127.0.0.1:41234/mcp-app/tok1/one.html")!
        var state = ThreadHtmlRenderCardState()
        state.recordSuccess(identity: idA1, asset: GoatMcpAppAssetURL(url: url1, expiresAt: now.addingTimeInterval(60)))
        XCTAssertEqual(state.effectiveURL(identity: idA1, syncURL: nil, now: now), url1)

        // Switching attachmentID on same slot must NOT leak url1, and subsequent failure must surface errorMessage.
        XCTAssertNil(state.effectiveURL(identity: idA2, syncURL: nil, now: now))
        state.syncIdentity(idA2, now: now)
        state.recordFailure(identity: idA2, message: "Network offline")
        XCTAssertNil(state.effectiveURL(identity: idA2, syncURL: nil, now: now))
        XCTAssertEqual(state.errorMessage(for: idA2), "Network offline")

        // Retry clears error cleanly.
        state.prepareRetry(identity: idA2)
        XCTAssertNil(state.errorMessage(for: idA2))

        // Switching scope (different machine with colliding slotID + attachmentID) must NOT leak url1.
        state.recordSuccess(identity: idA1, asset: GoatMcpAppAssetURL(url: url1, expiresAt: now.addingTimeInterval(60)))
        XCTAssertNil(state.effectiveURL(identity: idB1, syncURL: nil, now: now))

        // Expired capability URL must NOT be returned even when still stored in state.
        let expiredNow = now.addingTimeInterval(58) // within 5s safety margin of 60s expiry
        XCTAssertNil(state.effectiveURL(identity: idA1, syncURL: nil, now: expiredNow))
    }

    @MainActor
    func testHtmlRenderAttachmentURLRejectsUnsafeSchemesAndRefreshesExpiredCache() async throws {
        // 1. Direct non-loopback HTTP URL from host must be rejected fail-closed by LiveHtmlSecurityPolicy.
        let (unsafeClient, unsafeBridge) = makeConnectedClient()
        unsafeBridge.rpcResponder = { method, _ in
            if method == "create_asset_url" {
                return (true, #"{"assetUrl":{"relativeUrl":"http://evil.example/payload.html","expiresAt":4102444800000}}"#, nil)
            }
            return (true, "{}", nil)
        }
        let cache = ThreadFeedAttachmentURLCache()
        let unsafeThread = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-unsafe")
        let vm = ThreadDetailViewModel(threadID: unsafeThread, machineID: Self.hostEnvID, client: unsafeClient)
        let loader = try XCTUnwrap(vm.makeThreadFeedAttachmentURLLoader(cache: cache))

        do {
            _ = try await loader("att-bad")
            XCTFail("Expected non-loopback HTTP URL to be rejected by LiveHtmlSecurityPolicy")
        } catch {}
        XCTAssertNil(vm.threadFeedAttachmentURLResolver(cache: cache)("att-bad"))

        // 2. Expired cached URL must be ignored synchronously and refetched asynchronously.
        let (expClient, expBridge) = makeConnectedClient()
        expBridge.rpcResponder = { method, _ in
            if method == "create_asset_url" {
                return (true, #"{"assetUrl":{"relativeUrl":"https://host.example/api/assets/tok/ok.html","expiresAt":4102444800000}}"#, nil)
            }
            return (true, "{}", nil)
        }
        let expThread = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-exp")
        let expVM = ThreadDetailViewModel(threadID: expThread, machineID: Self.hostEnvID, client: expClient)
        let expCache = ThreadFeedAttachmentURLCache()
        expCache.store(
            scope: expVM.resolvedAttachmentCacheScope,
            attachmentID: "att-exp",
            url: URL(string: "https://host.example/api/assets/old/old.html")!,
            expiresAt: Date().addingTimeInterval(-5)
        )
        XCTAssertNil(expVM.threadFeedAttachmentURLResolver(cache: expCache)("att-exp"))
        let expLoader = try XCTUnwrap(expVM.makeThreadFeedAttachmentURLLoader(cache: expCache))
        let refreshed = try await expLoader("att-exp")
        XCTAssertEqual(refreshed.url.absoluteString, "https://host.example/api/assets/tok/ok.html")
        XCTAssertEqual(expVM.threadFeedAttachmentURLResolver(cache: expCache)("att-exp"), refreshed.url)
    }
}
