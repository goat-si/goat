import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression suite for `iOS-Build18-Wire-Remote-Routing` covering all 5 verified
/// silent production wire bugs (`P0-1`, `P0-2`, `P1-2`, `P1-5`, `P1-6`).
final class Build18SilentWireBugsTests: XCTestCase {
    private static let hubEnvID = "11111111-2222-3333-4444-555555555555"
    private static let hubNodeID = "hubnode26charbase32ident01"
    private static let peerNodeID = "peernode26charbase32ident2"
    private static let peerName = "Remote Mac Studio"
    private static let remoteThreadID = "thr-relayed-42"
    private static let remoteProjectID = "proj-remote-1"
    private static let remoteWorktreePath = "/Users/remote/repo/.wt/feat-routing"
    private static let remoteRepoRoot = "/Users/remote/repo"

    private final class SendableBox<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var storage: T
        init(_ initial: T) { storage = initial }
        func withValue<R>(_ body: (inout T) -> R) -> R { lock.withLock { body(&storage) } }
        var value: T { lock.withLock { storage } }
    }

    @MainActor
    private final class StubTextCopier: SettingsTextCopying {
        func copy(_ value: String) { _ = value }
    }

    @MainActor
    private final class StubSettingsAccountService: SettingsAccountServing {
        var webSessionLoadCount = 0
        var webSessionsState = SettingsWebSessionsState()

        func loadStatus(machineID: String) async throws -> SettingsAccountStatus {
            SettingsAccountStatus(
                authenticated: true,
                account: SettingsAccountIdentity(
                    accountID: "acct-build18",
                    email: "dev@example.com",
                    displayName: "Dev User",
                    provider: "google"
                ),
                earlyAccessTier: "pro",
                meshBound: true,
                deletionPending: false,
                pendingDeletionEmail: nil,
                pendingDeletionAccountID: nil,
                deletionHold: false,
                activeRunsCount: 0
            )
        }

        func logout(machineID: String) async throws -> SettingsAccountStatus {
            try await loadStatus(machineID: machineID)
        }

        func unbind(machineID: String) async throws -> SettingsAccountStatus {
            try await loadStatus(machineID: machineID)
        }

        func deleteAccount(machineID: String, phrase: String, email: String?) async throws -> SettingsAccountDeleteOutcome {
            SettingsAccountDeleteOutcome(deleted: false, inFlight: false, message: nil, steps: [], partialWarnings: [], status: nil)
        }

        func loadWebSessions(machineID: String) async throws -> SettingsWebSessionsState {
            webSessionLoadCount += 1
            return webSessionsState
        }

        func revokeWebSession(machineID: String, sessionID: String) async throws -> SettingsWebSessionRevokeResult {
            SettingsWebSessionRevokeResult(pending: false)
        }

        func revokeAllWebSessions(machineID: String) async throws -> SettingsWebSessionRevokeResult {
            SettingsWebSessionRevokeResult(pending: false)
        }

        func loadMeshDevices(machineID: String) async throws -> [SettingsMeshDevice] { [] }
        func revokeMeshDevice(machineID: String, deviceID: String) async throws {}
    }

    private final class RecordingRemoteClientBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        struct RecordedRPC {
            let environmentID: String
            let method: String
            let params: [String: Any]
            let clientRequestID: String?
        }

        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var rpcs: [RecordedRPC] = []

        var recordedRPCs: [RecordedRPC] { lock.withLock { rpcs } }

        func clearRecordedRPCs() { lock.withLock { rpcs.removeAll() } }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
            try inner.openManagedSocket(environmentID: environmentID, request: request)
        }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(
            socketID: String,
            environmentID: String,
            method: String,
            paramsJSON: String,
            clientRequestID: String?,
            timeoutMs: UInt64?
        ) throws -> String {
            let parsed = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            lock.withLock {
                rpcs.append(RecordedRPC(
                    environmentID: environmentID,
                    method: method,
                    params: parsed,
                    clientRequestID: clientRequestID
                ))
            }
            return try inner.sendRpcRequest(
                socketID: socketID,
                environmentID: environmentID,
                method: method,
                paramsJSON: paramsJSON,
                clientRequestID: clientRequestID,
                timeoutMs: timeoutMs
            )
        }
        func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
            try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
            try inner.queryShellCards(environmentID: environmentID, limit: limit)
        }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
            try inner.listActivityItems(environmentID: environmentID)
        }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
            inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID)
        }
        func enqueueOutbox(
            entryID: String,
            clientRequestID: String,
            environmentID: String,
            scopeID: String,
            kind: NativeOutboxKind,
            payloadJSON: String,
            attachmentPaths: [String]
        ) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(
                entryID: entryID,
                clientRequestID: clientRequestID,
                environmentID: environmentID,
                scopeID: scopeID,
                kind: kind,
                payloadJSON: payloadJSON,
                attachmentPaths: attachmentPaths
            )
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
            try inner.listOutbox(environmentID: environmentID, scopeID: scopeID)
        }
        func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
            try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs)
        }
        func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
        func trimMemory() -> NativeTrimReport { inner.trimMemory() }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
            inner.setInboundFrameHandler(handler)
        }
        func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse {
            try await inner.penHttpRequest(request: request)
        }
    }

    private func makeHubWithRelayedFleetPeer() -> (client: LiveGoatCoreClient, bridge: RecordingRemoteClientBridge) {
        let bridge = RecordingRemoteClientBridge()
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.b18.wire.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.hubNodeID,
                displayName: "Hub Mac",
                remoteNoisePubB64: "bm9pc2VwdWI=",
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "hub.local",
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
            client.socketIDByEnv[Self.hubEnvID] = "sock-hub"
            client.connectionStatusByEnv[Self.hubEnvID] = .online
        }

        let emit: ([String: Any]) -> Void = { obj in
            bridge.inner.emitInboundFrame(
                environmentID: Self.hubEnvID,
                socketID: "sock-hub",
                rawJSON: LiveGoatCoreClientProjections.encodeJSON(obj)
            )
        }

        emit([
            "type": "phone_hello",
            "environmentId": Self.hubEnvID,
            "nodeId": Self.hubNodeID,
            "label": "Hub Mac",
            "trustLevel": "owner",
            "scopes": [
                "orchestration:read",
                "orchestration:operate",
                "filesystem:read",
                "filesystem:write",
                "source-control:write",
                "terminal:read",
                "terminal:operate",
            ],
        ])

        emit([
            "type": "fleet",
            "machines": [
                [
                    "penNodeId": Self.peerNodeID,
                    "status": [
                        "machine": [
                            "nodeId": Self.peerNodeID,
                            "name": Self.peerName,
                        ],
                        "state": "online",
                        "enabled": true,
                        "hidden": false,
                        "link": ["direct": false],
                    ],
                ],
            ],
        ])

        emit([
            "type": "projects",
            "machine": ["nodeId": Self.peerNodeID, "name": Self.peerName],
            "projects": [
                [
                    "id": Self.remoteProjectID,
                    "title": "remote-repo",
                    "workspaceRoot": Self.remoteRepoRoot,
                    "isGitRepository": true,
                    "scripts": [
                        ["id": "dev", "name": "Dev Server", "command": "pnpm dev"],
                    ],
                ],
            ],
        ])

        emit([
            "type": "card_changed",
            "card": [
                "id": Self.remoteThreadID,
                "title": "Relayed peer work",
                "projectId": Self.remoteProjectID,
                "appliedSeq": 12,
                "updatedAt": "2026-12-21T15:00:00Z",
                "machine": [
                    "nodeId": Self.peerNodeID,
                    "name": Self.peerName,
                ],
                "workspace": [
                    "root": Self.remoteRepoRoot,
                    "worktreePath": Self.remoteWorktreePath,
                    "branch": "feat/remote-routing",
                ],
            ],
        ])

        return (client, bridge)
    }

    // MARK: - P0-1: threadCardMetadata on Relayed Remote Fleet Peer Threads

    @MainActor
    func testP0_1_ThreadCardMetadataResolvesRelayedPeerAcrossFilesGitScriptsAndNewTerminalSheet() async throws {
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        let scopedPeerThread = HostScopedThreadID.format(environmentID: Self.peerNodeID, threadID: Self.remoteThreadID)

        // 1. Direct metadata lookups using transport bucket, logical peer key, and goat2-remote prefix
        let byLogical = client.frames.threadCardMetadata(environmentID: Self.peerNodeID, rawThreadID: Self.remoteThreadID)
        XCTAssertEqual(byLogical?.workspaceRoot, Self.remoteWorktreePath)
        XCTAssertEqual(byLogical?.projectID, Self.remoteProjectID)
        XCTAssertEqual(byLogical?.currentBranch, "feat/remote-routing")

        let byTransport = client.frames.threadCardMetadata(environmentID: Self.hubEnvID, rawThreadID: Self.remoteThreadID)
        XCTAssertEqual(byTransport?.workspaceRoot, Self.remoteWorktreePath)

        let byRemotePrefix = client.frames.threadCardMetadata(
            environmentID: Self.hubEnvID,
            rawThreadID: "goat2-remote:\(Self.peerNodeID):\(Self.remoteThreadID)"
        )
        XCTAssertEqual(byRemotePrefix?.workspaceRoot, Self.remoteWorktreePath)

        // Cross-peer isolation: explicitly targeting a DIFFERENT peer that has no card must NOT return peerNodeID's metadata
        let otherPeer = "otherpeer26charbase32id003"
        XCTAssertNil(
            client.frames.threadCardMetadata(
                environmentID: Self.hubEnvID,
                rawThreadID: Self.remoteThreadID,
                remoteMachineNodeID: otherPeer
            ),
            "Explicit remoteMachineNodeID with no card must not leak another peer's metadata"
        )
        XCTAssertNil(
            client.frames.threadCardMetadata(
                environmentID: Self.hubEnvID,
                rawThreadID: "goat2-remote:\(otherPeer):\(Self.remoteThreadID)"
            )
        )

        // Ambiguous fallback: if two distinct peers on the hub share a raw thread ID, bare (hub, raw) lookup must return nil
        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: "sock-hub",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-shared-raw",
                    "title": "Peer A",
                    "machine": ["nodeId": Self.peerNodeID, "name": Self.peerName],
                    "workspace": ["root": "/peer-a/repo"],
                ],
            ])
        )
        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: "sock-hub",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-shared-raw",
                    "title": "Peer B",
                    "machine": ["nodeId": otherPeer, "name": "Other Peer"],
                    "workspace": ["root": "/peer-b/repo"],
                ],
            ])
        )
        XCTAssertNil(
            client.frames.threadCardMetadata(environmentID: Self.hubEnvID, rawThreadID: "thr-shared-raw"),
            "Ambiguous multi-peer raw ID fallback must fail closed"
        )
        XCTAssertEqual(
            client.frames.threadCardMetadata(environmentID: Self.hubEnvID, rawThreadID: "thr-shared-raw", remoteMachineNodeID: otherPeer)?.workspaceRoot,
            "/peer-b/repo"
        )

        // 2. Files browser resolves real worktree path (never ".")
        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "workspace_list_entries":
                return (true, #"{"workspaceListing":{"entries":[],"revision":1}}"#, nil)
            case "git_status":
                return (true, #"{"gitStatus":{"isRepo":true,"refName":"feat/remote-routing","hasWorkingTreeChanges":false}}"#, nil)
            case "terminal_open":
                return (true, #"{"terminal":{"terminalId":"term-script-1","threadId":"thr-relayed-42","cwd":"/Users/remote/repo/.wt/feat-routing","title":"Dev Server","live":true}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        _ = try await client.loadFilesSnapshot(
            scope: FilesScope(environmentId: Self.peerNodeID, threadId: scopedPeerThread),
            dirPath: ""
        )
        let filesRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "workspace_list_entries" }))
        XCTAssertEqual(filesRPC.environmentID, Self.hubEnvID)
        XCTAssertEqual(filesRPC.params["cwd"] as? String, Self.remoteWorktreePath)
        XCTAssertEqual((filesRPC.params["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerNodeID)

        // 3. Git status resolves real worktree path (never ".")
        _ = try await client.loadThreadGitStatus(
            thread: GoatThreadRef(environmentId: Self.peerNodeID, threadId: scopedPeerThread)
        )
        let gitRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "git_status" }))
        XCTAssertEqual(gitRPC.environmentID, Self.hubEnvID)
        XCTAssertEqual(gitRPC.params["cwd"] as? String, Self.remoteWorktreePath)
        XCTAssertEqual((gitRPC.params["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerNodeID)

        // 4. Project scripts resolve script & cwd on relayed remote peer thread (and never fall back to hub scripts)
        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: "sock-hub",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "projects",
                "projects": [
                    [
                        "id": "proj-hub-only",
                        "title": "hub-repo",
                        "workspaceRoot": "/Users/hub/repo",
                        "scripts": [
                            ["id": "hub-only-script", "name": "Hub Script", "command": "echo hub-secret"],
                        ],
                    ],
                ],
            ])
        )
        do {
            _ = try await client.runTerminalProjectScript(threadID: scopedPeerThread, scriptID: "hub-only-script")
            XCTFail("Remote peer must never fall back to executing a hub project's shell script")
        } catch {
            // Expected failure
        }

        _ = try await client.runTerminalProjectScript(threadID: scopedPeerThread, scriptID: "dev")
        let scriptRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "terminal_open" }))
        XCTAssertEqual(scriptRPC.environmentID, Self.hubEnvID)
        XCTAssertEqual(scriptRPC.params["cwd"] as? String, Self.remoteWorktreePath)
        XCTAssertEqual(scriptRPC.params["shell"] as? [String], ["/bin/sh", "-lc", "pnpm dev"])
        XCTAssertEqual((scriptRPC.params["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerNodeID)

        // 5. NewTerminalSheet enables unpaired fleet peer instead of permanently disabling it (`needsChat = true`)
        let launcherSnap = try await client.loadTerminalLauncherSnapshot()
        let peerThreadInfo = try XCTUnwrap(launcherSnap.threads.first(where: { $0.remoteMachineNodeId == Self.peerNodeID }))
        XCTAssertEqual(peerThreadInfo.worktreePath, Self.remoteWorktreePath)

        let vm = NewTerminalSheetViewModel(client: client)
        vm.applySnapshotForTesting(launcherSnap)
        let remoteMachineKey = TerminalLauncherLogic.remoteMachineKey(
            environmentId: Self.hubEnvID,
            nodeId: Self.peerNodeID
        )
        vm.pickMachine(id: remoteMachineKey, label: Self.peerName)
        XCTAssertNil(vm.blockedReason, "Unpaired fleet peer with relayed thread must not be blocked as needsChat")
        XCTAssertTrue(vm.isSelectedMachineOnline)
    }

    // MARK: - P0-2: Remote Peer Wire Routing on DevSurfaces, Board, Kept Output, and Stop Agents

    func testP0_2_DevSurfacesRouteRelayedPeerOverHubWithMachineField() async throws {
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        let scopedPeerThread = HostScopedThreadID.format(environmentID: Self.peerNodeID, threadID: Self.remoteThreadID)
        client.rememberPullRequests([
            PrSummaryItem(
                prID: "goat-si/goat#77",
                repo: "goat-si/goat",
                number: 77,
                title: "Remote PR",
                author: "dev",
                state: .open,
                mergeable: .mergeable,
                headRef: "feat/remote-routing",
                baseRef: "goat2",
                headSHA: "deadbeef",
                checkRollup: PrCheckRollupItem(state: .empty, total: 0, passed: 0, failed: 0, pending: 0)
            ),
        ])

        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "vcs_diff":
                return (true, #"{"diff":{"from":"HEAD","to":"WORKTREE","files":[{"path":"README.md","additions":2,"deletions":1,"status":"modified"}]}}"#, nil)
            case "vcs_diff_file_contents":
                return (true, #"{"contents":{"oldContents":"a\n","newContents":"a\nb\n"}}"#, nil)
            case "pull_request_set_file_viewed":
                return (true, "{}", nil)
            case "workspace_read_file":
                return (true, #"{"workspaceFile":{"contents":"hello world\n"}}"#, nil)
            case "workspace_search_entries":
                return (true, #"{"workspaceSearchEntries":{"entries":[{"path":"README.md","name":"README.md","kind":"file","score":1}]}}"#, nil)
            case "watch_thread_pull_request":
                return (true, "{}", nil)
            case "pull_request_get":
                return (true, #"{"pullRequestDetail":{"summary":{"id":"goat-si/goat#77","repository":"goat-si/goat","number":77,"title":"Remote PR","state":"open"}}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        _ = try await client.loadDiffSnapshot(threadID: scopedPeerThread, scope: .workingTree)
        _ = try await client.loadDiffFile(threadID: scopedPeerThread, scope: .workingTree, path: "README.md")
        _ = try await client.toggleDiffFileReviewed(threadID: scopedPeerThread, scope: .workingTree, path: "README.md")
        _ = try await client.loadFilePreview(threadID: scopedPeerThread, path: "README.md", startLine: 1, endLine: 10)
        _ = try await client.searchFiles(threadID: scopedPeerThread, query: "README", limit: 10)

        client.lock.withLock { client.activeMachineID = Self.peerNodeID }
        _ = try await client.setPullRequestWatched(prID: "goat-si/goat#77", watched: true)

        for method in [
            "vcs_diff",
            "vcs_diff_file_contents",
            "pull_request_set_file_viewed",
            "workspace_read_file",
            "workspace_search_entries",
            "watch_thread_pull_request",
        ] {
            let rpc = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == method }), "Missing RPC \(method)")
            XCTAssertEqual(rpc.environmentID, Self.hubEnvID, "\(method) must route via paired hub transport")
            XCTAssertEqual(
                (rpc.params["machine"] as? [String: Any])?["nodeId"] as? String,
                Self.peerNodeID,
                "\(method) must include remote machine.nodeId"
            )
        }
    }

    func testP0_2_ThreadBoardServiceRoutesRelayedPeerOverHubWithMachineField() async throws {
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        let scopedPeerThread = HostScopedThreadID.format(environmentID: Self.peerNodeID, threadID: Self.remoteThreadID)
        let boardID = "brd_remote_42"

        bridge.inner.rpcResponder = { method, paramsJSON in
            let parsed = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            if method == "board_action", let actionObj = parsed["action"] as? [String: Any],
               let action = actionObj["action"] as? String {
                switch action {
                case "list_for_thread":
                    return (true, #"{"boardAction":{"result":{"boards":[{"summary":{"boardId":"brd_remote_42","title":"Remote Board","highWater":3}}]}}}"#, nil)
                case "members":
                    return (true, #"{"boardAction":{"result":{"members":[],"channels":[{"name":"main"}]}}}"#, nil)
                case "read":
                    return (true, #"{"boardAction":{"result":{"epoch":"ep-1","highWater":3,"events":[]}}}"#, nil)
                case "plan_read":
                    return (true, #"{"boardAction":{"result":{}}}"#, nil)
                case "post":
                    return (true, #"{"boardAction":{"result":{"event":{"eventId":"ev-9","seq":4,"authorMemberId":"owner","authorAlias":"You","kind":"progress","text":"Hi","channel":"main"}}}}"#, nil)
                case "ack":
                    return (true, #"{"boardAction":{"result":{"ok":true}}}"#, nil)
                default:
                    return (true, "{}", nil)
                }
            }
            if method == "subscribe_board" {
                return (true, #"{"boardSubscription":{"summary":{"boardId":"brd_remote_42","title":"Remote Board","highWater":3}}}"#, nil)
            }
            return (true, "{}", nil)
        }

        let service = LiveThreadBoardService(client: client)
        let snapshot = try await service.fetchBoard(threadID: scopedPeerThread)
        XCTAssertEqual(snapshot.boardID, boardID)

        _ = try await service.postMessage(
            boardID: boardID,
            draft: ThreadBoardPostDraft(body: "Hello remote", kind: .update, channel: "main"),
            clientRequestID: "req-post-1"
        )
        _ = try await service.resolvePost(boardID: boardID, postID: "ev-9")

        // Subscribe and break out of stream (dropping the only stream reference) so onLastSubscriberRemoved sends unsubscribe_board
        let consumeTask = Task {
            let stream = await service.subscribeUpdates(boardID: boardID)
            for await _ in stream { break }
        }
        await consumeTask.value
        for _ in 0..<20 {
            if bridge.recordedRPCs.contains(where: { $0.method == "unsubscribe_board" }) { break }
            try await Task.sleep(for: .milliseconds(25)) // discipline-allow: test-fixed-sleep bounded poll interval for in-memory mock RPC
        }

        let boardRPCs = bridge.recordedRPCs.filter {
            $0.method == "board_action" || $0.method == "subscribe_board" || $0.method == "unsubscribe_board"
        }
        XCTAssertTrue(boardRPCs.contains(where: { $0.method == "subscribe_board" }))
        XCTAssertTrue(boardRPCs.contains(where: { $0.method == "unsubscribe_board" }))
        XCTAssertGreaterThanOrEqual(boardRPCs.filter({ $0.method == "board_action" }).count, 6)
        for rpc in boardRPCs {
            XCTAssertEqual(rpc.environmentID, Self.hubEnvID, "\(rpc.method) must route via hub transport")
            XCTAssertEqual(
                (rpc.params["machine"] as? [String: Any])?["nodeId"] as? String,
                Self.peerNodeID,
                "\(rpc.method) must carry machine.nodeId"
            )
        }
    }

    func testP0_2_KeptOutputAndStopAgentsRouteRelayedPeerOverHubWithMachineField() async throws {
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        let scopedPeerThread = HostScopedThreadID.format(environmentID: Self.peerNodeID, threadID: Self.remoteThreadID)

        // Seed a running native subagent on the relayed peer thread
        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: "sock-hub",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "thread_reset",
                "threadId": Self.remoteThreadID,
                "machine": ["nodeId": Self.peerNodeID, "name": Self.peerName],
                "fold": [
                    "activeRunId": "run-remote-1",
                    "nativeAgents": [
                        [
                            "subagentId": "sub-remote-1",
                            "driver": "codex",
                            "runId": "run-remote-1",
                            "title": "Worker",
                            "status": "running",
                        ],
                    ],
                ],
                "lines": [],
            ])
        )

        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "get_turn_item":
                return (true, #"{"turnItem":{"body":{"output":"full kept output"}}}"#, nil)
            case "stop_agents":
                return (true, #"{"stopAgents":[]}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let output = try await client.loadKeptItemOutput(threadID: scopedPeerThread, itemID: "item-99")
        XCTAssertEqual(output, "full kept output")
        let keptRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "get_turn_item" }))
        XCTAssertEqual(keptRPC.environmentID, Self.hubEnvID)
        XCTAssertEqual(keptRPC.params["threadId"] as? String, Self.remoteThreadID)
        XCTAssertEqual((keptRPC.params["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerNodeID)

        let canStop = try await client.canStopThreadAgents(environmentID: Self.peerNodeID)
        XCTAssertTrue(canStop)

        try await client.stopThreadAgent(
            environmentID: Self.peerNodeID,
            target: .agent(threadID: scopedPeerThread, subagentID: "sub-remote-1")
        )
        let stopRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "stop_agents" }))
        XCTAssertEqual(stopRPC.environmentID, Self.hubEnvID)
        XCTAssertEqual(stopRPC.params["threadId"] as? String, Self.remoteThreadID)
        XCTAssertEqual((stopRPC.params["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerNodeID)
    }

    // MARK: - P1-2: Orphaned Notifications (.goatCloudAuthSessionDidUpdate & .goatLiveTemporaryWebSessionAlert)

    func testP1_2_CloudAuthSessionWriteAndDeletePostAuthUpdateNotification() throws {
        let backend = InMemoryKeychainBackend()
        let storage = MobileCloudKeychainStorage(group: nil, backend: backend)
        let posted = SendableBox<[(accountID: String?, entitlement: String?)]>([])

        let observer = NotificationCenter.default.addObserver(
            forName: .goatCloudAuthSessionDidUpdate,
            object: nil,
            queue: nil
        ) { note in
            posted.withValue {
                $0.append((
                    accountID: note.userInfo?["accountId"] as? String,
                    entitlement: note.userInfo?["entitlement"] as? String
                ))
            }
        }
        defer { NotificationCenter.default.removeObserver(observer) }

        try storage.setSecret(
            key: "signed-mobile-session",
            value: #"{"accountId":"acct-p1-2","entitlement":"ent-token-p1-2"}"#
        )
        try storage.deleteSecret(key: "signed-mobile-session")

        XCTAssertEqual(posted.value.count, 2, "Writing and deleting signed-mobile-session must post .goatCloudAuthSessionDidUpdate")
        XCTAssertEqual(posted.value.first?.accountID, "acct-p1-2")
        XCTAssertEqual(posted.value.first?.entitlement, "ent-token-p1-2")
        XCTAssertNil(posted.value.last?.accountID)
        XCTAssertNil(posted.value.last?.entitlement)
    }

    @MainActor
    func testP1_2_TemporaryWebSessionAlertNotificationUpdatesSettingsAccountViewModel() async throws {
        let service = StubSettingsAccountService()
        let machine = SettingsMachineRecord(id: Self.hubEnvID, label: "Hub Mac", status: .online)
        let vm = SettingsAccountViewModel(
            machine: machine,
            service: service,
            copier: StubTextCopier(),
            onOpen: { _ in }
        )
        await vm.load()
        XCTAssertEqual(service.webSessionLoadCount, 1)

        // Simulate host frame ingestion posting .goatLiveTemporaryWebSessionAlert
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        _ = client
        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: "sock-hub",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "temporary_web_session_alert",
                "sessionId": "websess-42",
                "origin": "https://web.trygoat.ai",
                "browserLabel": "Safari on macOS",
                "ipRegion": "Seoul, KR",
                "createdAt": "2026-12-21T15:00:00Z",
                "expiresAt": "2026-12-21T16:00:00Z",
            ])
        )
        for _ in 0..<40 {
            if service.webSessionLoadCount >= 2 { break }
            try await Task.sleep(for: .milliseconds(20)) // discipline-allow: test-fixed-sleep bounded poll interval for in-memory MainActor notification refresh
        }

        XCTAssertGreaterThanOrEqual(
            service.webSessionLoadCount,
            2,
            "Observing .goatLiveTemporaryWebSessionAlert must refresh active web sessions"
        )
        XCTAssertEqual(vm.webSessions?.liveAlert?.sessionID, "websess-42")
        XCTAssertEqual(vm.webSessions?.liveAlert?.origin, "https://web.trygoat.ai")
        XCTAssertEqual(vm.webSessions?.liveAlert?.detail, "Safari on macOS · Seoul, KR")
    }

    // MARK: - P1-5: ThreadReviewScreen / ViewModel Real Merge-Back State

    @MainActor
    func testP1_5_ThreadReviewPropagatesRealMergeBackAvailabilityInsteadOfHardcodedFalse() async throws {
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        let forkedRawID = "thr-forked-1"
        let scopedForked = HostScopedThreadID.format(environmentID: Self.hubEnvID, threadID: forkedRawID)

        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: "sock-hub",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": forkedRawID,
                    "title": "Forked worktree task",
                    "projectId": "proj-local",
                    "status": "idle",
                    "appliedSeq": 5,
                    "updatedAt": "2026-12-21T15:05:00Z",
                    "forkedFrom": ["type": "run", "threadId": "thr-origin-1", "runId": "run-origin-1"],
                    "workspace": [
                        "root": "/Users/hub/repo",
                        "worktreePath": "/Users/hub/repo/.wt/fork-1",
                        "branch": "feat/fork-1",
                    ],
                ],
            ])
        )

        let chrome = try await client.loadThreadChrome(threadID: scopedForked)
        XCTAssertTrue(chrome.mergeBackAvailable, "Forked idle local thread must report mergeBackAvailable == true")
        XCTAssertEqual(chrome.mergeBackTarget?.targetThreadID, "thr-origin-1")

        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "git_status":
                return (true, #"{"gitStatus":{"isRepo":false,"hasWorkingTreeChanges":false}}"#, nil)
            case "vcs_diff":
                return (true, #"{"diff":{"files":[]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let reviewVM = ThreadReviewViewModel(
            thread: GoatThreadRef(environmentId: Self.hubEnvID, threadId: scopedForked),
            client: client
        )
        await reviewVM.load()
        XCTAssertEqual(reviewVM.isGitRepo, false)
        XCTAssertTrue(reviewVM.mergeBackAvailable)
        XCTAssertTrue(reviewVM.canMergeBack)
        XCTAssertTrue(
            reviewVM.showsGitControlsMenu(
                canOpenPullRequest: false,
                canOpenGitConfirm: false,
                canOpenGitOverview: false
            ),
            "Git controls menu must remain actionable when merge-back is available even if isRepo is false"
        )

        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "merge_back":
                return (true, #"{"threadId":"thr-forked-1","accepted":true,"deduped":false}"#, nil)
            case "git_status":
                return (true, #"{"gitStatus":{"isRepo":false,"hasWorkingTreeChanges":false}}"#, nil)
            case "vcs_diff":
                return (true, #"{"diff":{"files":[]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }
        await reviewVM.runMergeBack()
        let mergeRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "merge_back" }))
        XCTAssertEqual(mergeRPC.params["threadId"] as? String, forkedRawID)
        XCTAssertEqual(mergeRPC.params["targetThreadId"] as? String, "thr-origin-1")
    }

    // MARK: - P1-6: Staged Attachment Rebasing Across Container Relocations (.cachesDirectory & tmp)

    func testP1_6_StagedAttachmentsInCachesAndTmpRebaseAcrossContainerRelocation() async throws {
        let oldContainer = "11111111-1111-1111-1111-111111111111"
        let newContainer = "22222222-2222-2222-2222-222222222222"
        let uuidFile = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa-photo.jpg"
        let reviewFile = "rev-1-screenshot.png"
        let durableRel = "composer-drafts/attachments/env1/att1/note.txt"

        let roots = ComposerDraftStore.ContainerRoots(
            documentsURI: "file:///var/mobile/Containers/Data/Application/\(newContainer)/Documents",
            cachesURI: "file:///var/mobile/Containers/Data/Application/\(newContainer)/Library/Caches",
            temporaryURI: "file:///var/mobile/Containers/Data/Application/\(newContainer)/tmp",
            applicationSupportURI: "file:///var/mobile/Containers/Data/Application/\(newContainer)/Library/Application%20Support"
        )

        let oldCachesURI = "file:///var/mobile/Containers/Data/Application/\(oldContainer)/Library/Caches/t3-composer-attachments/\(uuidFile)"
        XCTAssertEqual(
            ComposerDraftStore.rebaseAttachmentPath(oldCachesURI, roots: roots),
            "file:///var/mobile/Containers/Data/Application/\(newContainer)/Library/Caches/t3-composer-attachments/\(uuidFile)"
        )
        // Sibling derivation from Documents URI also rebases Caches & tmp paths
        XCTAssertEqual(
            ComposerDraftStore.rebaseAttachmentPath(
                oldCachesURI,
                currentDocumentsURI: "file:///var/mobile/Containers/Data/Application/\(newContainer)/Documents"
            ),
            "file:///var/mobile/Containers/Data/Application/\(newContainer)/Library/Caches/t3-composer-attachments/\(uuidFile)"
        )

        let oldTmpURI = "file:///var/mobile/Containers/Data/Application/\(oldContainer)/tmp/goat-review-attachments/\(reviewFile)"
        XCTAssertEqual(
            ComposerDraftStore.rebaseAttachmentPath(oldTmpURI, roots: roots),
            "file:///var/mobile/Containers/Data/Application/\(newContainer)/tmp/goat-review-attachments/\(reviewFile)"
        )

        let oldAppSupportURI = "file:///var/mobile/Containers/Data/Application/\(oldContainer)/Library/Application%20Support/\(durableRel)"
        XCTAssertEqual(
            ComposerDraftStore.rebaseAttachmentPath(oldAppSupportURI, roots: roots),
            "file:///var/mobile/Containers/Data/Application/\(newContainer)/Library/Application%20Support/\(durableRel)"
        )

        // Security negatives: traversal, percent-encoded traversal, non-owned paths, and mismatched prefixes must NOT rebase
        let traversalURI = "file:///var/mobile/Containers/Data/Application/\(oldContainer)/Library/Caches/t3-composer-attachments/../secret.txt"
        XCTAssertEqual(ComposerDraftStore.rebaseAttachmentPath(traversalURI, roots: roots), traversalURI)

        let encodedTraversalURI = "file:///var/mobile/Containers/Data/Application/\(oldContainer)/tmp/goat-review-attachments/%2e%2e/secret.txt"
        XCTAssertEqual(ComposerDraftStore.rebaseAttachmentPath(encodedTraversalURI, roots: roots), encodedTraversalURI)

        let unownedURI = "file:///var/mobile/Containers/Data/Application/\(oldContainer)/Library/Caches/other-folder/file.txt"
        XCTAssertEqual(ComposerDraftStore.rebaseAttachmentPath(unownedURI, roots: roots), unownedURI)

        let encodedNulURI = "file:///var/mobile/Containers/Data/Application/\(oldContainer)/Library/Caches/t3-composer-attachments/\(uuidFile)%00.jpg"
        XCTAssertEqual(ComposerDraftStore.rebaseAttachmentPath(encodedNulURI, roots: roots), encodedNulURI)

        let malformedPercentURI = "file:///var/mobile/Containers/Data/Application/\(oldContainer)/tmp/goat-review-attachments/bad%ZZ.png"
        XCTAssertEqual(ComposerDraftStore.rebaseAttachmentPath(malformedPercentURI, roots: roots), malformedPercentURI)

        let misconfiguredRoots = ComposerDraftStore.ContainerRoots(
            cachesURI: "file:///var/mobile/Containers/Data/Application/\(newContainer)/tmp"
        )
        XCTAssertEqual(
            ComposerDraftStore.rebaseAttachmentPath(oldCachesURI, roots: misconfiguredRoots),
            oldCachesURI,
            "Caches URI must not rebase into a mismatched container directory root"
        )

        // Draft store rebases persisted caches/tmp staged paths cleanly
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("b18-draft-rebase-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let draftsFile = tempDir.appendingPathComponent("drafts.json")

        let seedStore = ComposerDraftStore(fileURL: draftsFile, scheduler: { _, work in work() }, backgroundIO: false)
        let draftKey = ComposerDraftStore.key(environmentID: Self.hubEnvID, threadID: "thr-rebase-1")
        seedStore.setDraft(
            "Check screenshots",
            attachments: [
                ComposerAttachmentItem(id: "att-c", fileName: uuidFile, mimeType: "image/jpeg", sizeLabel: "10 KB", localURI: oldCachesURI),
                ComposerAttachmentItem(id: "att-t", fileName: reviewFile, mimeType: "image/png", sizeLabel: "12 KB", localURI: oldTmpURI),
            ],
            for: draftKey
        )
        let rebasedDraft = try XCTUnwrap(seedStore.rebaseDraftAttachments(for: draftKey, roots: roots))
        XCTAssertEqual(
            rebasedDraft.attachments.map(\.localURI),
            [
                "file:///var/mobile/Containers/Data/Application/\(newContainer)/Library/Caches/t3-composer-attachments/\(uuidFile)",
                "file:///var/mobile/Containers/Data/Application/\(newContainer)/tmp/goat-review-attachments/\(reviewFile)",
            ]
        )
    }
}
