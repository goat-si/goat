import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Build18WorktreeHtmlRenderTests: XCTestCase {
    private static let hostEnvID = "11111111-2222-3333-4444-555555555555"
    private static let penNodeID = "pennode26charbase32ident01"
    private static let peerEnvID = "66666666-7777-8888-9999-aaaaaaaaaaaa"

    private func makeConnectedClient(
        connected: Bool = true
    ) -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.b18.worktree.html.\(UUID().uuidString)"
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
        if connected {
            client.lock.withLock {
                client.socketIDByEnv[Self.hostEnvID] = "sock-1"
                client.connectionStatusByEnv[Self.hostEnvID] = .online
            }
            let helloPayload: [String: Any] = [
                "type": "phone_hello",
                "environmentId": Self.hostEnvID,
                "label": "Studio Mac",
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
                environmentID: Self.hostEnvID,
                socketID: "sock-1",
                rawJSON: LiveGoatCoreClientProjections.encodeJSON(helloPayload)
            )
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

    // MARK: - 1. Worktree Setup Snapshot Parsing, Retention & Visibility (B18-THR-01)

    func testWorktreeSetupSnapshotParsingAndSequenceRetention() throws {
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
        XCTAssertEqual(WorktreeSetupLogic.resolveSnapshot(threadID: "thr-wt-1", latest: older, held: parsed), parsed)
        XCTAssertEqual(WorktreeSetupLogic.resolveSnapshot(threadID: "thr-wt-1", latest: nil, held: parsed), parsed)
        XCTAssertEqual(WorktreeSetupLogic.resolveSnapshot(threadID: "thr-wt-1", latest: settled, held: parsed), settled)
        XCTAssertNil(WorktreeSetupLogic.resolveSnapshot(threadID: "thr-other", latest: nil, held: settled))
    }

    func testWorktreeSetupHandoffVisibilityAndDerivation() throws {
        let preparingRun = ThreadFeedRun(runID: "run-1", status: .preparing, startedAt: Date(timeIntervalSince1970: 1_700_000_000))
        let preparingDetail = ThreadDetailSnapshot(
            summary: makeSummary(id: "thr-prep"),
            messages: [],
            activeModelLabel: "Claude",
            feed: ThreadFeedSource(entries: [], latestRun: preparingRun),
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

        // Healthy done snapshot after agent started & turn handed off stays silent (`PHIL-02`).
        let healthyDone = WorktreeSetupSnapshot(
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
                WorktreeSetupStage(id: .agent, status: .done),
            ],
            error: nil,
            sequence: 3
        )
        XCTAssertTrue(WorktreeSetupLogic.agentStarted(healthyDone))
        XCTAssertTrue(WorktreeSetupLogic.handedOff(healthyDone, turnStarted: true))
        XCTAssertFalse(WorktreeSetupLogic.wentWrong(healthyDone))
        XCTAssertNil(WorktreeSetupLogic.resolveVisible(
            live: healthyDone,
            latestRun: ThreadFeedRun(runID: "run-1", status: .running, startedAt: Date()),
            followUpSent: false
        ))
    }

    // MARK: - 2. Worktree Setup Cancel RPC + bad_frame -> stop_thread Fallback (B18-THR-01)

    func testCancelWorktreeSetupClassifierMatchesBadFrameAndPreservesNonFallbackErrors() {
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

        // Auth, offline, cancellation, and permission errors must NOT silently fall back.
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
    func testLiveCancelWorktreeSetupFallsBackToStopThreadOnBadFrameForLocalAndRemote() async throws {
        // 1. Local thread: cancel_worktree_setup returns GOAT 2 `bad_frame` -> falls back to `stop_thread`.
        let (localClient, localBridge) = makeConnectedClient()
        localBridge.rpcStructuredResponder = { method, _ in
            switch method {
            case "cancel_worktree_setup":
                return (false, nil, "bad_frame", "not a valid cancel_worktree_setup frame")
            case "stop_thread":
                return (true, #"{"ok":true}"#, nil, nil)
            case "read_page":
                return (true, #"{"lines":[]}"#, nil, nil)
            default:
                return (true, "{}", nil, nil)
            }
        }
        let localScoped = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-wt-local")
        let localVM = ThreadDetailViewModel(threadID: localScoped, machineID: Self.hostEnvID, client: localClient)
        let controller = ThreadWorktreeSetupController()
        let preparingDetail = ThreadDetailSnapshot(
            summary: makeSummary(id: localScoped, machineID: Self.hostEnvID),
            messages: [],
            activeModelLabel: "Claude",
            feed: ThreadFeedSource(entries: [], latestRun: ThreadFeedRun(runID: "r1", status: .preparing, startedAt: Date()))
        )
        controller.sync(with: preparingDetail, threadID: localScoped)
        controller.isSheetPresented = true

        let cancelled = await controller.cancelSetup(viewModel: localVM)
        XCTAssertTrue(cancelled)
        XCTAssertEqual(controller.heldSnapshot?.phase, .cancelled)
        XCTAssertFalse(controller.isSheetPresented)
        XCTAssertNil(controller.cancelErrorMessage)

        let localMethods = localBridge.recordedRPCs.map(\.method)
        XCTAssertTrue(localMethods.contains("cancel_worktree_setup"))
        XCTAssertTrue(localMethods.contains("stop_thread"))

        // 2. Remote fleet-relayed thread (`goat2-remote:<peer>:<inner>`): forwards `machine` on BOTH RPCs.
        let (remoteClient, remoteBridge) = makeConnectedClient()
        remoteBridge.rpcStructuredResponder = { method, _ in
            switch method {
            case "cancel_worktree_setup":
                return (false, nil, "bad_frame", "not a valid cancel_worktree_setup frame")
            case "stop_thread":
                return (true, #"{"ok":true}"#, nil, nil)
            case "read_page":
                return (true, #"{"lines":[]}"#, nil, nil)
            default:
                return (true, "{}", nil, nil)
            }
        }
        let remoteThread = HostScopedThreadID.format(
            environmentID: Self.hostEnvID,
            threadID: "goat2-remote:\(Self.peerEnvID):thr-wt-remote"
        )
        try await remoteClient.cancelWorktreeSetup(threadID: remoteThread, machineID: Self.hostEnvID)

        let cancelRPC = try XCTUnwrap(remoteBridge.recordedRPCs.first(where: { $0.method == "cancel_worktree_setup" }))
        let cancelParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(cancelRPC.paramsJSON))
        XCTAssertEqual(cancelParams["threadId"] as? String, "thr-wt-remote")
        XCTAssertEqual((cancelParams["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerEnvID)

        let stopRPC = try XCTUnwrap(remoteBridge.recordedRPCs.first(where: { $0.method == "stop_thread" }))
        let stopParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(stopRPC.paramsJSON))
        XCTAssertEqual(stopParams["threadId"] as? String, "thr-wt-remote")
        XCTAssertEqual((stopParams["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerEnvID)

        // 3. Non-fallback error (`not_authorized`) must NOT fall back to `stop_thread` and surfaces error.
        let (deniedClient, deniedBridge) = makeConnectedClient()
        deniedBridge.rpcStructuredResponder = { method, _ in
            if method == "cancel_worktree_setup" {
                return (false, nil, "not_authorized", "missing orchestration:operate scope")
            }
            return (true, "{}", nil, nil)
        }
        let deniedVM = ThreadDetailViewModel(threadID: localScoped, machineID: Self.hostEnvID, client: deniedClient)
        let deniedController = ThreadWorktreeSetupController()
        deniedController.sync(with: preparingDetail, threadID: localScoped)
        let deniedResult = await deniedController.cancelSetup(viewModel: deniedVM)
        XCTAssertFalse(deniedResult)
        XCTAssertNotNil(deniedController.cancelErrorMessage)
        XCTAssertEqual(deniedController.heldSnapshot?.phase, .running)
        XCTAssertFalse(deniedBridge.recordedRPCs.contains(where: { $0.method == "stop_thread" }))
    }

    // MARK: - 3. threadFeedAttachmentURL Wiring for html.render Cards (Local + Remote)

    @MainActor
    func testThreadDetailViewInjectsThreadFeedAttachmentURLAndResolvesLocalAndRemoteHtmlRender() async throws {
        // Verify ThreadDetailView.swift wires the environment keys cleanly on feedBody.
        let detailSource = try String(
            contentsOf: URL(fileURLWithPath: #filePath)
                .deletingLastPathComponent()
                .deletingLastPathComponent()
                .deletingLastPathComponent()
                .appendingPathComponent("Sources/Features/Threads/Detail/ThreadDetailView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(detailSource.contains(#"\.threadFeedAttachmentURL"#))
        XCTAssertTrue(detailSource.contains(#"\.threadFeedAttachmentURLLoader"#))
        XCTAssertTrue(detailSource.contains("ThreadWorktreeSetupCardView"))
        XCTAssertTrue(detailSource.contains("ThreadWorktreeSetupSheetView"))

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
        let resolvedLocalURL = try await localAsyncLoader("att-html-local")
        XCTAssertTrue(LiveHtmlSecurityPolicy.isValidAssetSourceURL(resolvedLocalURL))
        XCTAssertEqual(resolvedLocalURL.host, "127.0.0.1")
        // Now the synchronous `threadFeedAttachmentURL` closure returns the exact authenticated loopback URL.
        XCTAssertEqual(localSyncResolver("att-html-local"), resolvedLocalURL)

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

        let resolvedRemoteURL = try await remoteAsyncLoader("att-html-remote")
        XCTAssertTrue(LiveHtmlSecurityPolicy.isValidAssetSourceURL(resolvedRemoteURL))
        XCTAssertEqual(remoteSyncResolver("att-html-remote"), resolvedRemoteURL)

        let remoteRPC = try XCTUnwrap(remoteBridge.recordedRPCs.first(where: { $0.method == "create_asset_url" }))
        let remoteParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(remoteRPC.paramsJSON))
        XCTAssertEqual(remoteParams["threadId"] as? String, "thr-html-remote")
        XCTAssertEqual(remoteParams["attachmentId"] as? String, "att-html-remote")
        XCTAssertEqual((remoteParams["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerEnvID)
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
            scopeKey: expVM.loadTaskKey,
            attachmentID: "att-exp",
            url: URL(string: "https://host.example/api/assets/old/old.html")!,
            expiresAt: Date().addingTimeInterval(-5)
        )
        XCTAssertNil(expVM.threadFeedAttachmentURLResolver(cache: expCache)("att-exp"))
        let expLoader = try XCTUnwrap(expVM.makeThreadFeedAttachmentURLLoader(cache: expCache))
        let refreshed = try await expLoader("att-exp")
        XCTAssertEqual(refreshed.absoluteString, "https://host.example/api/assets/tok/ok.html")
        XCTAssertEqual(expVM.threadFeedAttachmentURLResolver(cache: expCache)("att-exp"), refreshed)
    }
}
