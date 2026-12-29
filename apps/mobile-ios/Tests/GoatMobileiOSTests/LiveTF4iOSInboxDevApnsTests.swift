import CryptoKit
import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Comprehensive regression suite for iOS TF4-B:
/// 1. Inbox P0s: secret/handoff handlers, signin/resend frame parsing, remote `machine` on `resolve_request`
/// 2. DevSurfaces & Files: canonical `CommandValue` unwrapping + tree-merging directory expand
/// 3. APNs Push + Presence + `notification_dismissed` + Live QR Approval + Relay-Free Pairing
/// 4. Threads server search (with local fallback), PR inline comment buttons, CutoverGatedGoatCoreClient single-wrap
final class LiveTF4iOSInboxDevApnsTests: XCTestCase {
    // MARK: - Helpers

    private final class PushRecordingBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        struct PushRegistration: Equatable {
            let baseUrl: String
            let accountId: String
            let platform: String
            let pushToken: String
            let environment: String
            let entitlement: String
        }

        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var recordedPush: [PushRegistration] = []

        var recordedPushRegistrations: [PushRegistration] {
            lock.withLock { recordedPush }
        }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try inner.openManagedSocket(environmentID: environmentID, request: request) }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
            try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
        }
        func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
            try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
        }
        var valid32ByteIdentity = false
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord {
            if valid32ByteIdentity {
                let b64 = QrApprovalCrypto.encodeBase64URL(Data(repeating: 0x42, count: 32))
                return PenPhoneIdentityRecord(noiseKeyB64: b64, noisePubB64: b64, signPubB64: b64)
            }
            return try inner.newPhoneIdentity()
        }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
            if valid32ByteIdentity {
                let b64 = QrApprovalCrypto.encodeBase64URL(Data(repeating: 0x42, count: 32))
                return PenPhoneIdentityRecord(noiseKeyB64: noiseKeyB64, noisePubB64: b64, signPubB64: b64)
            }
            return try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64)
        }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { try inner.queryShellCards(environmentID: environmentID, limit: limit) }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try inner.listActivityItems(environmentID: environmentID) }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID) }
        func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try inner.listOutbox(environmentID: environmentID, scopeID: scopeID) }
        func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
        func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
        func trimMemory() -> NativeTrimReport { inner.trimMemory() }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
        func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse { try await inner.penHttpRequest(request: request) }

        func registerPushDevice(
            noiseKeyB64: String,
            baseUrl: String,
            accountId: String,
            deviceId: String,
            platform: String,
            pushToken: String,
            environment: String,
            entitlement: String,
            timeoutMs: UInt64
        ) throws {
            lock.withLock {
                recordedPush.append(PushRegistration(
                    baseUrl: baseUrl,
                    accountId: accountId,
                    platform: platform,
                    pushToken: pushToken,
                    environment: environment,
                    entitlement: entitlement
                ))
            }
        }
    }

    private final class SendableBox<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var storage: T
        init(_ initial: T) { storage = initial }
        func withValue<R>(_ body: (inout T) -> R) -> R { lock.withLock { body(&storage) } }
        var value: T { lock.withLock { storage } }
    }

    private final class EphemeralSigner: QrApprovalSigningKeyProvider, @unchecked Sendable {
        let privateKey = Curve25519.Signing.PrivateKey()
        func publicKeyRaw32() throws -> Data { privateKey.publicKey.rawRepresentation }
        func signTranscript(_ transcript: Data) throws -> Data { try privateKey.signature(for: transcript) }
    }

    private func makeConnectedLiveClient(
        bridge: any NativeClientBridgeProtocol,
        fakeInner: FakeNativeClientBridge,
        envID: String = "env-hub",
        nodeID: String = "node-hub-123456789012345678",
        relays: [String] = ["wss://158-180-76-7.sslip.io"],
        direct: [String] = []
    ) async throws -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: nodeID,
                displayName: "Studio Hub",
                remoteNoisePubB64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                relays: relays,
                direct: direct,
                hostAddress: direct.first ?? relays.first ?? nodeID,
                routeKindRaw: direct.isEmpty ? ConnectionRouteKind.penRelay.rawValue : ConnectionRouteKind.directLAN.rawValue
            ),
        ])
        store.saveActiveMachineID(envID)
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(fakeInner.openedSockets.first?.socketID)
        fakeInner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: socketID, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        return client
    }

    private func parseJSON(_ raw: String?) -> [String: Any]? {
        guard let raw, let data = raw.data(using: .utf8) else { return nil }
        return try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    }

    // MARK: - 1. Inbox P0s

    @MainActor
    func testInboxRoutesWorkspaceDefaultWiresSecretAndHandoffHandlers() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        let routes = InboxRoutes.workspaceDefault(workspace)
        XCTAssertNotNil(routes.answerSecretRequest, "InboxRoutes.workspaceDefault must wire answerSecretRequest")
        XCTAssertNotNil(routes.respondHandoff, "InboxRoutes.workspaceDefault must wire respondHandoff")
    }

    func testInboxFramesKeepSigninAndResendKindsAndAnswerResend() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let client = try await makeConnectedLiveClient(bridge: bridge, fakeInner: bridge)
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        let inboxFrame = """
        {
          "type": "inbox",
          "items": [
            {
              "id": "pending:thr-1:req-signin-1",
              "source": "pending_request",
              "kind": "signin",
              "status": "open",
              "title": "Sign in to Codex",
              "context": "Complete provider sign-in on Mac Studio",
              "from": { "threadId": "thr-1", "threadTitle": "Auth thread" },
              "options": [
                { "id": "accept", "label": "Continue" },
                { "id": "cancel", "label": "Cancel" }
              ],
              "pending": { "threadId": "thr-1", "requestId": "req-signin-1", "questions": [] }
            },
            {
              "id": "pending:thr-2:resend:run-9",
              "source": "pending_request",
              "kind": "resend",
              "status": "open",
              "title": "Message delivery uncertain",
              "context": "Choose whether to resend or drop your last message",
              "from": { "threadId": "thr-2", "threadTitle": "Retry thread" },
              "options": [
                { "id": "resend", "label": "Resend" },
                { "id": "dropped", "label": "Drop" }
              ],
              "pending": { "threadId": "thr-2", "requestId": "resend:run-9", "questions": [] }
            }
          ]
        }
        """
        bridge.inboundFrameHandler?("env-hub", socketID, inboxFrame)
        let snapshot = try await client.loadWorkspaceSnapshot()
        let signin = try XCTUnwrap(snapshot.inboxItems.first(where: { $0.id == "pending:thr-1:req-signin-1" }))
        XCTAssertEqual(signin.kind, .approval)
        XCTAssertEqual(signin.approval?.options.map(\.decision), [.accept, .cancel])
        XCTAssertEqual(signin.approval?.appName, "Sign in")

        let resend = try XCTUnwrap(snapshot.inboxItems.first(where: { $0.id == "pending:thr-2:resend:run-9" }))
        XCTAssertEqual(resend.kind, .userInput)
        XCTAssertEqual(resend.questions.first?.id, "goat2:resend")
        XCTAssertEqual(resend.questions.first?.options.map(\.answerValue), ["resend", "dropped"])

        try await client.answerDecision(decisionID: resend.id, answers: ["goat2:resend": .text("resend")])
        let rpc = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let params = try XCTUnwrap(parseJSON(rpc.paramsJSON))
        XCTAssertEqual(params["outcome"] as? String, "resend")
        XCTAssertNil(params["machine"], "Local inbox items must not attach remote machine target")
    }

    func testRemoteInboxResolveSecretAndHandoffIncludeMachineWireTarget() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let client = try await makeConnectedLiveClient(bridge: bridge, fakeInner: bridge)
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        let inboxFrame = """
        {
          "type": "inbox",
          "items": [
            {
              "id": "pending:thr-remote:req-99",
              "source": "pending_request",
              "kind": "approval",
              "status": "open",
              "machine": { "nodeId": "node-peer-macmini", "name": "Mac Mini" },
              "title": "Run shell command",
              "context": "git status",
              "from": { "threadId": "thr-remote", "threadTitle": "Remote task" },
              "pending": { "threadId": "thr-remote", "requestId": "req-99", "questions": [] }
            },
            {
              "id": "pending:thr-remote:req-secret-1",
              "source": "pending_request",
              "kind": "secret",
              "status": "open",
              "machine": { "nodeId": "node-peer-macmini", "name": "Mac Mini" },
              "title": "NPM Token",
              "secret": { "kind": "login", "label": "Registry login", "reason": "Publish package" },
              "from": { "threadId": "thr-remote" },
              "pending": { "threadId": "thr-remote", "requestId": "req-secret-1", "questions": [] }
            },
            {
              "id": "pending:thr-remote:req-handoff-1",
              "source": "pending_request",
              "kind": "handoff",
              "status": "open",
              "machine": { "nodeId": "node-peer-macmini", "name": "Mac Mini" },
              "title": "Finish CAPTCHA",
              "handoff": { "target": "browser", "title": "Finish CAPTCHA", "reason": "Manual step" },
              "from": { "threadId": "thr-remote" },
              "pending": { "threadId": "thr-remote", "requestId": "req-handoff-1", "questions": [] }
            }
          ]
        }
        """
        bridge.inboundFrameHandler?("env-hub", socketID, inboxFrame)

        // 1. Remote resolve_request
        try await client.resolveDecision(decisionID: "pending:thr-remote:req-99", action: .approve)
        let resolveRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let resolveParams = try XCTUnwrap(parseJSON(resolveRPC.paramsJSON))
        let resolveMachine = resolveParams["machine"] as? [String: Any]
        XCTAssertEqual(resolveMachine?["nodeId"] as? String, "node-peer-macmini")
        XCTAssertEqual(resolveMachine?["name"] as? String, "Mac Mini")

        // 2. Remote answer_secret_request (save_login + decline). A list never says what a secret asks for, so its thread is read first.
        do {
            try await client.answerSecretRequest(decisionID: "pending:thr-remote:req-secret-1", submission: InboxSecretSubmission(declined: true))
            XCTFail("the request was not read from its thread")
        } catch {}
        client.frames.recordThreadRequestTarget(requestID: "req-secret-1", environmentID: "env-hub", threadID: "thr-remote")
        try await client.answerSecretRequest(
            decisionID: "req-secret-1",
            submission: InboxSecretSubmission(username: "alice", password: "s3cret-value", authenticatorKey: "JBSWY3DPEHPK3PXP")
        )
        let secretRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "answer_secret_request" }))
        let secretParams = try XCTUnwrap(parseJSON(secretRPC.paramsJSON))
        XCTAssertEqual((secretParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-peer-macmini")
        let answerObj = try XCTUnwrap(secretParams["answer"] as? [String: Any])
        XCTAssertEqual(answerObj["type"] as? String, "save_login")
        XCTAssertEqual(answerObj["username"] as? String, "alice")
        XCTAssertEqual(answerObj["authenticatorSetupKey"] as? String, "JBSWY3DPEHPK3PXP")

        try await client.answerSecretRequest(
            decisionID: "req-secret-1",
            submission: InboxSecretSubmission(declined: true)
        )
        let declinedSecretRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "answer_secret_request" }))
        let declinedAnswer = try XCTUnwrap(parseJSON(declinedSecretRPC.paramsJSON)?["answer"] as? [String: Any])
        XCTAssertEqual(declinedAnswer["type"] as? String, "decline")

        // 3. Remote handoff takeover + decline + cancel
        try await client.respondHandoff(decisionID: "pending:thr-remote:req-handoff-1", response: .review)
        let takeoverRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "handoff_take_over" }))
        let takeoverParams = try XCTUnwrap(parseJSON(takeoverRPC.paramsJSON))
        XCTAssertEqual(takeoverParams["requestId"] as? String, "req-handoff-1")
        XCTAssertEqual((takeoverParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-peer-macmini")

        try await client.respondHandoff(decisionID: "pending:thr-remote:req-handoff-1", response: .decline)
        let declineRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let declineParams = try XCTUnwrap(parseJSON(declineRPC.paramsJSON))
        XCTAssertEqual(declineParams["outcome"] as? String, "cancel", "Handoff decline must send canonical outcome=cancel")
        XCTAssertEqual((declineParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-peer-macmini")

        try await client.respondHandoff(decisionID: "pending:thr-remote:req-handoff-1", response: .cancel)
        let cancelRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let cancelParams = try XCTUnwrap(parseJSON(cancelRPC.paramsJSON))
        XCTAssertEqual(cancelParams["outcome"] as? String, "cancel")
        XCTAssertEqual((cancelParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-peer-macmini")
    }

    // MARK: - 2. DevSurfaces & Files Tree

    func testDevSurfacesUnwrapsCanonicalFilePreviewAndDiffShapes() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { method, _ in
            switch method {
            case "workspace_read_file":
                return (true, """
                {
                  "workspaceFile": {
                    "relativePath": "Sources/App.swift",
                    "contents": "line 1\\nline 2\\nline 3",
                    "byteLength": 20,
                    "truncated": false
                  }
                }
                """, nil)
            case "vcs_diff":
                return (true, """
                {
                  "type": "vcs_diff",
                  "threadId": "thr-1",
                  "diff": {
                    "scope": "uncommitted",
                    "state": "ready",
                    "from": "abc123",
                    "to": "WORKTREE",
                    "files": [
                      {
                        "path": "Sources/App.swift",
                        "previousPath": "Sources/OldApp.swift",
                        "changeType": "rename-changed",
                        "additions": 4,
                        "deletions": 1,
                        "binary": false
                      }
                    ],
                    "totals": { "count": 1, "additions": 4, "deletions": 1 },
                    "turns": []
                  }
                }
                """, nil)
            case "vcs_diff_file_contents":
                return (true, """
                {
                  "type": "vcs_diff_file_contents",
                  "threadId": "thr-1",
                  "contents": {
                    "oldContents": "let a = 1\\nlet b = 2\\n",
                    "newContents": "let a = 1\\nlet b = 3\\nlet c = 4\\n"
                  }
                }
                """, nil)
            default:
                return (true, "{}", nil)
            }
        }
        let client = try await makeConnectedLiveClient(bridge: bridge, fakeInner: bridge)

        // The host rejects relative workspace roots, so with no known project folder nothing is sent.
        do {
            _ = try await client.loadFilePreview(threadID: "env-hub::thr-1", path: "Sources/App.swift", startLine: 1, endLine: 10)
            XCTFail("A preview without an absolute workspace folder must be refused")
        } catch {
            XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "workspace_read_file" })
        }
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(environmentID: "env-hub", socketID: socketID,
            rawJSON: #"{"type":"projects","projects":[{"id":"p1","title":"App","workspaceRoot":"/repo/app"}]}"#)

        let preview = try await client.loadFilePreview(threadID: "env-hub::thr-1", path: "Sources/App.swift", startLine: 1, endLine: 10)
        let readRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "workspace_read_file" }))
        XCTAssertEqual(parseJSON(readRPC.paramsJSON)?["cwd"] as? String, "/repo/app")
        XCTAssertEqual(preview.slice?.lines.map(\.text), ["line 1", "line 2", "line 3"])
        XCTAssertEqual(preview.meta.totalBytes, 20)

        let diff = try await client.loadDiffSnapshot(threadID: "env-hub::thr-1", scope: .workingTree)
        XCTAssertEqual(diff.files.count, 1)
        XCTAssertEqual(diff.files.first?.path, "Sources/App.swift")
        XCTAssertEqual(diff.files.first?.oldPath, "Sources/OldApp.swift")
        XCTAssertEqual(diff.files.first?.status, .renamed)
        XCTAssertEqual(diff.totalAdditions, 4)

        let detail = try await client.loadDiffFile(threadID: "env-hub::thr-1", scope: .workingTree, path: "Sources/App.swift")
        XCTAssertFalse(detail.hunks.isEmpty, "loadDiffFile must derive hunks from canonical contents.oldContents/newContents")
        XCTAssertEqual(detail.summary.additions, 2)
        XCTAssertEqual(detail.summary.deletions, 1)
        let diffFileRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "vcs_diff_file_contents" }))
        let diffFileParams = try XCTUnwrap(parseJSON(diffFileRPC.paramsJSON))
        XCTAssertEqual(diffFileParams["changeType"] as? String, "rename-changed")
        XCTAssertEqual(diffFileParams["oldPath"] as? String, "Sources/OldApp.swift")
        XCTAssertEqual(diffFileParams["newPath"] as? String, "Sources/App.swift")
    }

    func testSetDirectoryExpandedMergesChildrenIntoParentTree() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { method, paramsJSON in
            guard method == "workspace_list_entries" else { return (true, "{}", nil) }
            let data = paramsJSON.data(using: .utf8) ?? Data()
            let obj = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
            let dir = (obj["directoryPath"] as? String) ?? ""
            if dir.isEmpty || dir == "." {
                return (true, """
                {
                  "workspaceListing": {
                    "entries": [
                      { "path": "Sources", "kind": "directory" },
                      { "path": "README.md", "kind": "file" }
                    ],
                    "truncated": false
                  }
                }
                """, nil)
            }
            if dir == "Sources" {
                return (true, """
                {
                  "workspaceListing": {
                    "entries": [
                      { "path": "Sources/Main.swift", "kind": "file" }
                    ],
                    "truncated": false
                  }
                }
                """, nil)
            }
            return (true, "{\"workspaceListing\":{\"entries\":[],\"truncated\":false}}", nil)
        }
        let client = try await makeConnectedLiveClient(bridge: bridge, fakeInner: bridge)
        let scope = FilesScope(environmentId: "env-hub", cwd: "/repo")

        let rootSnap = try await client.loadFilesSnapshot(scope: scope, dirPath: "")
        XCTAssertEqual(rootSnap.visibleEntries.map(\.path), ["Sources", "README.md"])

        let expandedSnap = try await client.setDirectoryExpanded(scope: scope, dirPath: "Sources", expanded: true)
        XCTAssertEqual(
            expandedSnap.visibleEntries.map(\.path),
            ["Sources", "Sources/Main.swift", "README.md"],
            "Expanding Sources must merge children under Sources without wiping README.md"
        )
        XCTAssertEqual(expandedSnap.visibleEntries.first(where: { $0.path == "Sources" })?.expanded, true)

        let collapsedSnap = try await client.setDirectoryExpanded(scope: scope, dirPath: "Sources", expanded: false)
        XCTAssertEqual(collapsedSnap.visibleEntries.map(\.path), ["Sources", "README.md"])
    }

    // MARK: - 3. APNs Push, Presence, Notification Dismiss, Live QR Approval, Relay-Free Pairing

    func testClientPresenceNotificationDismissAndApnsPushRegistration() async throws {
        let pushBridge = PushRecordingBridge()
        let client = try await makeConnectedLiveClient(bridge: pushBridge, fakeInner: pushBridge.inner)
        let socketID = try XCTUnwrap(pushBridge.inner.openedSockets.first?.socketID)

        // Initial connect must emit set_client_presence (seq=1) so host delivers notification_dismissed.
        let initialPresence = pushBridge.inner.rawFramesSent.compactMap { parseJSON($0.text) }
            .first(where: { ($0["type"] as? String) == "set_client_presence" })
        XCTAssertEqual(initialPresence?["deviceKind"] as? String, "mobile")
        XCTAssertEqual(initialPresence?["seq"] as? Int, 1)

        // Subsequent updateClientPresence increments seq monotonically and includes mode + activeThreadIds.
        client.updateClientPresence(ClientPresenceState(
            focused: true,
            visible: true,
            mode: "threads",
            activeThreadIDs: ["env-hub::thr-42"]
        ))
        let secondPresence = pushBridge.inner.rawFramesSent.compactMap { parseJSON($0.text) }
            .last(where: { ($0["type"] as? String) == "set_client_presence" })
        XCTAssertEqual(secondPresence?["seq"] as? Int, 2)
        XCTAssertEqual(secondPresence?["mode"] as? String, "threads")
        XCTAssertEqual(secondPresence?["activeThreadIds"] as? [String], ["thr-42"])

        // notification_dismissed frame posts HostNotificationDismissEvent and drops stale sequences.
        let received = SendableBox<[HostNotificationDismissEvent]>([])
        let token = NotificationCenter.default.addObserver(
            forName: .goatLiveNotificationDismissed,
            object: nil,
            queue: nil
        ) { note in
            if let event = note.userInfo?["event"] as? HostNotificationDismissEvent {
                received.withValue { $0.append(event) }
            }
        }
        defer { NotificationCenter.default.removeObserver(token) }

        pushBridge.inner.inboundFrameHandler?("env-hub", socketID, """
        {
          "type": "notification_dismissed",
          "sequence": 7,
          "threadId": "thr-42",
          "requestId": "req-9",
          "reason": "request_resolved",
          "threadOpenAsks": 0,
          "badgeCount": 2
        }
        """)
        pushBridge.inner.inboundFrameHandler?("env-hub", socketID, """
        {
          "type": "notification_dismissed",
          "sequence": 6,
          "threadId": "thr-42",
          "reason": "thread_read",
          "threadOpenAsks": 0
        }
        """)
        let captured = received.value
        XCTAssertEqual(captured.count, 1, "Stale notification_dismissed sequence must be ignored")
        XCTAssertEqual(captured.first?.requestID, "req-9")
        XCTAssertEqual(captured.first?.badgeCount, 2)

        // APNs device token + phone_hello push target registers once and deduplicates repeat token.
        pushBridge.inner.inboundFrameHandler?("env-hub", socketID, """
        {
          "type": "phone_hello",
          "environmentId": "env-hub",
          "label": "Studio Hub",
          "push": {
            "baseUrl": "https://push.trygoat.ai",
            "accountId": "acct-1",
            "entitlement": "ent-token-1"
          }
        }
        """)
        client.registerApnsDeviceTokenHex("aabbccdd00112233", environment: "sandbox")
        await client.waitForPushRegistrationIdle()
        client.registerApnsDeviceTokenHex("aabbccdd00112233", environment: "sandbox")
        await client.waitForPushRegistrationIdle()
        XCTAssertEqual(pushBridge.recordedPushRegistrations.count, 1)
        XCTAssertEqual(pushBridge.recordedPushRegistrations.first?.baseUrl, "https://push.trygoat.ai")
        XCTAssertEqual(pushBridge.recordedPushRegistrations.first?.environment, "sandbox")
        XCTAssertEqual(pushBridge.recordedPushRegistrations.first?.platform, "ios")
    }

    func testNotificationDeepLinkParserHandlesDoorbellsAndBlocksSilentOrExternalApprovals() {
        let threadLink = GoatDeepLink.fromNotificationUserInfo([
            "environmentId": "env-hub",
            "threadId": "thr-77",
            "kind": "turn_completed",
        ])
        XCTAssertEqual(
            threadLink,
            .detail(.thread(.existing(GoatThreadRef(environmentId: "env-hub", threadId: "env-hub::thr-77"))))
        )

        let decisionLink = GoatDeepLink.fromNotificationUserInfo(["kind": "needs_you", "requestId": "req-1"])
        XCTAssertEqual(decisionLink, .route(.decisions))
        let bareInboxLink = GoatDeepLink.fromNotificationUserInfo(["kind": "needs_you"])
        XCTAssertEqual(bareInboxLink, .tab(.inbox))

        let silentDismiss: [AnyHashable: Any] = ["type": "dismiss", "threadId": "thr-77", "requestId": "req-1", "badgeCount": 0]
        XCTAssertTrue(GoatDeepLink.isSilentNotificationDismiss(silentDismiss))
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo(silentDismiss))
        let ids = GoatDeepLink.notificationDismissIdentifiers(from: silentDismiss)
        XCTAssertEqual(ids.threadID, "thr-77")
        XCTAssertEqual(ids.requestID, "req-1")
        XCTAssertEqual(ids.badgeCount, 0)

        // Blocked external approval link must fail closed.
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo(["url": "goat2://approve/mesh?c=abc"]))
    }

    func testLiveQrApprovalClientInspectApproveAndBindSignKey() async throws {
        let newDeviceSign = Curve25519.Signing.PrivateKey().publicKey.rawRepresentation
        let newDeviceNoise = Data(repeating: 0x2A, count: 32)
        let expectedHash = try XCTUnwrap(QrApprovalCrypto.devicePubKeyHashBase64URL(signPub: newDeviceSign, noisePub: newDeviceNoise))
        let newSignB64 = QrApprovalCrypto.encodeBase64URL(newDeviceSign)
        let newNoiseB64 = QrApprovalCrypto.encodeBase64URL(newDeviceNoise)

        let signer = EphemeralSigner()
        let phoneNoisePub = Data(repeating: 0x11, count: 32)
        let recorded = SendableBox<(paths: [String], approveSig: String?, bindProof: String?)>(([], nil, nil))

        let liveQr = LiveQrApprovalClient(
            penTransport: { _, _, path, body in
                recorded.withValue { $0.paths.append(path) }
                switch path {
                case "/api/account/qr/mesh-join/inspect":
                    let resp = """
                    {
                      "requestId": "req_123456789012",
                      "meshId": "mesh-1",
                      "accountId": "acct-1",
                      "approverNodeId": "node-hub",
                      "deviceName": "MacBook Air",
                      "os": "macOS",
                      "observedIp": "203.0.113.5",
                      "region": "us-west",
                      "hostFingerprint": "fp-abc",
                      "devicePubKeyHash": "\(expectedHash)",
                      "newDeviceSignPub": "\(newSignB64)",
                      "newDeviceNoisePub": "\(newNoiseB64)",
                      "qrExpiresAtMs": 2000000000000
                    }
                    """
                    return (200, resp)
                case "/api/account/qr/mesh-join/approve":
                    let sig = body["signature"] as? String
                    recorded.withValue { $0.approveSig = sig }
                    return (200, "{\"state\":\"approved\",\"requestId\":\"req_123456789012\"}")
                case "/api/account/phone/bind-sign-key":
                    let proof = body["proof"] as? String
                    recorded.withValue { $0.bindProof = proof }
                    return (200, "{\"state\":\"pending_owner_confirmation\",\"bindId\":\"bind-1\"}")
                default:
                    return (404, "{\"error\":\"not_found\"}")
                }
            },
            phoneContext: { _ in (phoneID: "aaaaaaaaaaaaaaaaaaaaaaaaaa", targetNodeID: "node-hub", noisePubRaw32: phoneNoisePub, accountID: "acct-1", meshID: "mesh-1") },
            signer: signer,
            nowMs: { 1_900_000_000_000 }
        )

        let payload = QrMeshJoinQrPayload(
            joinChallenge: "challenge_123456789012",
            newDevicePubKeyHash: expectedHash,
            targetMeshId: "mesh-1",
            approverNodeId: "node-hub",
            requestId: "req_123456789012",
            expSec: 2_000_000_000,
            raw: "goat2-approve:mesh/v1"
        )
        let request = QrApprovalRequest(
            kind: .meshJoin,
            challengeID: payload.requestId,
            approverNodeID: payload.approverNodeId,
            payloadExpiresAtMs: payload.expSec * 1000,
            parsedPayload: .meshJoin(payload)
        )

        let details = try await liveQr.inspect(request, hostID: "node-hub")
        guard case .meshJoin(let meshDetails) = details else {
            XCTFail("Expected meshJoin details")
            return
        }
        XCTAssertEqual(meshDetails.deviceName, "MacBook Air")
        XCTAssertEqual(meshDetails.hostFingerprint, "fp-abc")

        try await liveQr.approve(request, hostID: "node-hub", verifyCode: "482 917")
        let sigBytes = try XCTUnwrap(recorded.value.approveSig.flatMap(QrApprovalCrypto.decodeBase64URL))
        let expectedTranscript = QrApprovalCrypto.meshJoinApproveV1Transcript(
            meshID: "mesh-1",
            accountID: "acct-1",
            approverNodeID: "node-hub",
            requestID: "req_123456789012",
            joinChallenge: "challenge_123456789012",
            qrExpiresAtMs: 2_000_000_000_000,
            newDeviceSignPub: newDeviceSign,
            newDeviceNoisePub: newDeviceNoise,
            hostFingerprint: "fp-abc",
            verifyCode: "482 917",
            approverPhoneID: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            approverSignPub: try signer.publicKeyRaw32(),
            approvedAtMs: 1_900_000_000_000
        )
        XCTAssertTrue(signer.privateKey.publicKey.isValidSignature(sigBytes, for: expectedTranscript))

        let bindResult = try await liveQr.requestKeyBinding(hostID: "node-hub", pairingGen: 3)
        XCTAssertEqual(bindResult, .pendingOwnerConfirmation)
        XCTAssertNotNil(recorded.value.bindProof)
        XCTAssertEqual(
            recorded.value.paths,
            ["/api/account/qr/mesh-join/inspect", "/api/account/qr/mesh-join/approve", "/api/account/phone/bind-sign-key"]
        )
    }

    func testLiveQrApprovalTempWebWireFormatAndLiveClientPhoneContext() async throws {
        // 1. TempWebGrantV1 wire format: "v": 1, "sig": ..., "sessionId": state.qrSessionID, "targetNodeId": machine.nodeID
        let webSign = Curve25519.Signing.PrivateKey().publicKey.rawRepresentation
        let webNoise = Data(repeating: 0x3C, count: 32)
        let webHash = try XCTUnwrap(QrApprovalCrypto.devicePubKeyHashBase64URL(signPub: webSign, noisePub: webNoise))
        let signer = EphemeralSigner()
        let approveGrantBox = SendableBox<[String: Any]?>(nil)

        let tempWebClient = LiveQrApprovalClient(
            penTransport: { _, _, _, _ in (404, "{}") },
            phoneContext: { _ in
                (
                    phoneID: "bbbbbbbbbbbbbbbbbbbbbbbbbb",
                    targetNodeID: "node-real-pen-id",
                    noisePubRaw32: Data(repeating: 0x22, count: 32),
                    accountID: "acct-tempweb-1",
                    meshID: "mesh-tempweb-1"
                )
            },
            signer: signer,
            externalTransport: { url, body in
                if url.path.hasSuffix("/v1/web/qr/inspect") {
                    return (200, """
                    {
                      "qrSessionId": "qrsess_1234567890",
                      "origin": "https://app.trygoat.ai",
                      "browserLabel": "Safari",
                      "ipRegion": "US",
                      "webSignPub": "\(QrApprovalCrypto.encodeBase64URL(webSign))",
                      "webNoisePub": "\(QrApprovalCrypto.encodeBase64URL(webNoise))",
                      "webPubKeyHash": "\(webHash)",
                      "expiresAtMs": 2000000000000
                    }
                    """)
                }
                if url.path.hasSuffix("/v1/web/qr/approve") {
                    approveGrantBox.withValue { $0 = body["grant"] as? [String: Any] }
                    return (200, "{\"ok\":true,\"grantId\":\"g1\",\"sessionId\":\"qrsess_1234567890\"}")
                }
                return (404, "{}")
            },
            nowMs: { 1_900_000_000_000 }
        )

        let webPayload = QrTempWebQrPayload(
            qrSessionId: "qrsess_1234567890",
            nonce: "nonce_1234567890123456",
            webPubKeyHash: webHash,
            origin: "https://app.trygoat.ai",
            expSec: 2_000_000_000,
            raw: "goat2-approve:web/v1"
        )
        let webReq = QrApprovalRequest(
            kind: .tempWeb,
            challengeID: webPayload.qrSessionId,
            approverNodeID: nil,
            payloadExpiresAtMs: webPayload.expSec * 1000,
            parsedPayload: .tempWeb(webPayload)
        )
        let inspected = try await tempWebClient.inspect(webReq, hostID: "env-hub")
        guard case .tempWeb(let webDetails) = inspected else {
            XCTFail("Expected tempWeb details")
            return
        }
        XCTAssertEqual(webDetails.origin, "https://app.trygoat.ai")

        try await tempWebClient.approve(webReq, hostID: "env-hub", verifyCode: "42")
        let grant = try XCTUnwrap(approveGrantBox.value)
        XCTAssertEqual(grant["v"] as? Int, 1)
        XCTAssertNil(grant["version"])
        XCTAssertEqual(grant["sessionId"] as? String, "qrsess_1234567890")
        XCTAssertEqual(grant["targetNodeId"] as? String, "node-real-pen-id")
        XCTAssertNil(grant["signature"])
        let sigB64 = try XCTUnwrap(grant["sig"] as? String)
        let sigBytes = try XCTUnwrap(QrApprovalCrypto.decodeBase64URL(sigB64))
        let transcript = QrApprovalCrypto.tempWebGrantV1Transcript(
            accountID: "acct-tempweb-1",
            meshID: "mesh-tempweb-1",
            targetNodeID: "node-real-pen-id",
            grantID: try XCTUnwrap(grant["grantId"] as? String),
            sessionID: "qrsess_1234567890",
            nonce: "nonce_1234567890123456",
            origin: "https://app.trygoat.ai",
            webSignPub: webSign,
            webNoisePub: webNoise,
            issuedAtMs: try XCTUnwrap(grant["issuedAtMs"] as? UInt64),
            expiresAtMs: try XCTUnwrap(grant["expiresAtMs"] as? UInt64),
            idleTimeoutMs: try XCTUnwrap(grant["idleTimeoutMs"] as? UInt64),
            approverPhoneID: "bbbbbbbbbbbbbbbbbbbbbbbbbb",
            approverSignPub: try signer.publicKeyRaw32()
        )
        XCTAssertTrue(signer.privateKey.publicKey.isValidSignature(sigBytes, for: transcript))

        // 2. KeychainQrApprovalSigningKeyProvider must fail closed when Keychain write fails.
        final class FailingKeychainBackend: KeychainStorageBackend, @unchecked Sendable {
            func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome { .notFound }
            func upsert(_ item: NativeKeychainWriteItem) -> OSStatus { errSecAuthFailed }
            func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus { errSecAuthFailed }
            func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus { errSecSuccess }
        }
        let failingProvider = KeychainQrApprovalSigningKeyProvider(backend: FailingKeychainBackend())
        XCTAssertThrowsError(try failingProvider.publicKeyRaw32()) { error in
            XCTAssertEqual((error as? QrApprovalServerError)?.code, "keychain_write_failed")
        }

        // 3. LiveGoatCoreClient.makeQrApprovalClient resolves real phoneId from phone_hello + accountId/meshId from /api/account/room-key.
        let bridge = PushRecordingBridge()
        bridge.valid32ByteIdentity = true
        let liveClient = try await makeConnectedLiveClient(bridge: bridge, fakeInner: bridge.inner)
        let socketID = try XCTUnwrap(bridge.inner.openedSockets.first?.socketID)
        bridge.inner.inboundFrameHandler?("env-hub", socketID, """
        {
          "type": "phone_hello",
          "environmentId": "env-hub",
          "label": "Studio Hub",
          "phoneId": "cccccccccccccccccccccccccc"
        }
        """)
        let capturedInspectAccount = SendableBox<String?>(nil)
        bridge.inner.penHttpRequestHandler = { req in
            if req.path == "/api/account/room-key" {
                return PenHttpUploadResponse(
                    status: 200,
                    contentType: "application/json",
                    body: "{\"accountId\":\"acct-live-9\",\"meshId\":\"mesh-live-9\",\"roomKey\":\"kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk\"}"
                )
            }
            if req.path == "/api/account/qr/mesh-join/inspect" {
                let obj = (try? JSONSerialization.jsonObject(with: Data((req.bodyText ?? "").utf8)) as? [String: Any])
                capturedInspectAccount.withValue { $0 = obj?["accountId"] as? String }
                return PenHttpUploadResponse(status: 404, contentType: "application/json", body: "{\"error\":\"qr_challenge_expired\"}")
            }
            return PenHttpUploadResponse(status: 404, contentType: "application/json", body: "{}")
        }
        let wiredQr = liveClient.makeQrApprovalClient()
        let probePayload = QrMeshJoinQrPayload(
            joinChallenge: "challenge_123456789012",
            newDevicePubKeyHash: webHash,
            targetMeshId: "mesh-live-9",
            approverNodeId: "node-hub-123456789012345678",
            requestId: "req_live_1234567890",
            expSec: 2_000_000_000,
            raw: "goat2-approve:mesh/v1"
        )
        let probeReq = QrApprovalRequest(
            kind: .meshJoin,
            challengeID: probePayload.requestId,
            approverNodeID: probePayload.approverNodeId,
            payloadExpiresAtMs: probePayload.expSec * 1000,
            parsedPayload: .meshJoin(probePayload)
        )
        do {
            _ = try await wiredQr.inspect(probeReq, hostID: "env-hub")
            XCTFail("Expected qr_challenge_expired")
        } catch let err as QrApprovalServerError {
            XCTAssertEqual(err.code, "qr_challenge_expired")
        }
        XCTAssertEqual(capturedInspectAccount.value, "acct-live-9")
    }

    func testRelayFreeDirectPairingDoesNotInjectFallbackPublicRelays() throws {
        let directMachine = PersistedPairedMachineRecord(
            environmentID: "env-lan",
            nodeID: "node-lan-123456789012345678",
            displayName: "LAN Studio",
            remoteNoisePubB64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            relays: [],
            direct: ["192.168.1.42:8443", "100.64.0.9:8443"],
            hostAddress: "192.168.1.42:8443",
            routeKindRaw: ConnectionRouteKind.directLAN.rawValue
        )
        let req = LiveGoatCoreClientPairing.openSocketRequest(
            for: directMachine,
            generation: 1,
            localNoiseKeyB64: "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=",
            compiledRelays: PairingLinkParser.defaultPenRelays
        )
        XCTAssertTrue(req.relays.isEmpty, "Relay-free direct pairing must keep relays empty")
        XCTAssertTrue(req.fallbackRelays.isEmpty, "Relay-free direct pairing must NOT inject fallback public relays")
        XCTAssertEqual(req.direct, ["192.168.1.42:8443", "100.64.0.9:8443"])

        // Pen QR dial for relay-free direct pairing must also keep dial relays empty.
        let bridge = FakeNativeClientBridge()
        bridge.pairHttpResponder = { method, path, _ in
            if method == "POST", path == "/api/pen/pair" {
                return PenPairingHttpResponse(
                    status: 200,
                    bodyText: "{\"environmentId\":\"env-lan\",\"label\":\"LAN Studio\",\"relays\":[],\"direct\":[\"192.168.1.42:8443\"]}"
                )
            }
            return PenPairingHttpResponse(status: 204, bodyText: "")
        }
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend())
        let qr = ParsedPenQrPayload(
            version: 2,
            nodeID: "node-lan-123456789012345678",
            serverNoisePubB64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            secretB64: "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC=",
            expiresAtUnixSeconds: UInt32(Date().timeIntervalSince1970) + 300,
            relays: [],
            direct: ["192.168.1.42:8443"]
        )
        let record = try LiveGoatCoreClientPairing.pairWithPenQR(qr: qr, bridge: bridge, store: store)
        XCTAssertTrue(record.relays.isEmpty)
        XCTAssertEqual(bridge.pairOpenRequests.first?.relays, [])
    }

    // MARK: - 4. Server Search, PR Inline Comment Actions, Single-Wrapped CutoverGatedGoatCoreClient

    func testSearchThreadsCallsCanonicalServerSearchRpcAndFallsBackLocally() async throws {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { method, _ in
            if method == "search_threads" {
                return (true, """
                {
                  "searchThreads": {
                    "matches": [
                      {
                        "threadId": "thr-server-1",
                        "projectId": "proj-1",
                        "title": "Server Indexed Match",
                        "status": "idle",
                        "updatedAt": "2026-12-20T08:00:00Z",
                        "archived": false,
                        "source": "assistant",
                        "snippet": "matched remote log text"
                      }
                    ],
                    "total": 1,
                    "hasMore": false,
                    "nextOffset": null,
                    "truncated": false,
                    "indexComplete": true
                  }
                }
                """, nil)
            }
            return (true, "{}", nil)
        }
        let client = try await makeConnectedLiveClient(bridge: bridge, fakeInner: bridge)
        let result = try await client.searchThreads(query: ThreadSearchQuery(query: "remote log", limit: 20))
        XCTAssertTrue(
            bridge.recordedRPCs.contains(where: { $0.method == "search_threads" }),
            "searchThreads must invoke canonical host search_threads RPC when connected"
        )
        XCTAssertEqual(result.items.count, 1)
        XCTAssertEqual(result.items.first?.title, "Server Indexed Match")
        XCTAssertEqual(result.items.first?.previewText, "matched remote log text")

        // When filtering by a single connected machine, federated remote peer hits must be excluded.
        bridge.rpcResponder = { method, _ in
            if method == "search_threads" {
                return (true, """
                {
                  "searchThreads": {
                    "matches": [
                      {
                        "threadId": "thr-local-hub",
                        "title": "Hub Local Match",
                        "status": "idle",
                        "updatedAt": "2026-12-20T08:00:00Z",
                        "archived": false,
                        "source": "title",
                        "snippet": "hub match"
                      },
                      {
                        "threadId": "thr-peer-1",
                        "title": "Peer Federated Match",
                        "status": "idle",
                        "updatedAt": "2026-12-20T08:00:00Z",
                        "archived": false,
                        "source": "title",
                        "snippet": "peer match",
                        "host": "node-peer-macmini",
                        "hostName": "Mac Mini"
                      }
                    ],
                    "total": 2,
                    "hasMore": false,
                    "nextOffset": null,
                    "truncated": false,
                    "indexComplete": true
                  }
                }
                """, nil)
            }
            return (true, "{}", nil)
        }
        let scopedResult = try await client.searchThreads(query: ThreadSearchQuery(query: "match", machineID: "env-hub", limit: 20))
        XCTAssertEqual(scopedResult.items.map(\.title), ["Hub Local Match"])
        XCTAssertEqual(scopedResult.totalCount, 1)

        // When server RPC fails, searchThreads falls back cleanly to local cached shell cards.
        bridge.rpcResponder = { _, _ in (false, nil, "not_available") }
        bridge.shellCards = [
            NativeShellCardRecord(
                environmentID: "env-hub",
                threadID: "thr-local-1",
                title: "Local Fallback Match",
                projectName: "goat",
                previewText: "cached local text",
                status: "ready",
                running: false,
                needsYou: false,
                archived: false,
                pinned: false,
                ownedAgent: false,
                unreadCount: 0,
                updatedAtMs: 1_700_000_000_000
            ),
        ]
        let fallback = try await client.searchThreads(query: ThreadSearchQuery(query: "fallback", limit: 20))
        XCTAssertEqual(fallback.items.map(\.title), ["Local Fallback Match"])
    }

    @MainActor
    func testPullRequestInlineCommentContentViewWiresActionCallbacks() {
        var didDelete = false
        var didSave = false
        let view = PullRequestInlineCommentContentView(
            number: 42,
            path: "Sources/File.swift",
            position: .added(newLine: 10),
            code: "let x = 1",
            bodyText: "Fix edge case",
            isEditing: true,
            isStale: false,
            isBusy: false,
            onDelete: { didDelete = true },
            onSave: { didSave = true }
        )
        view.onDelete?()
        view.onSave?()
        XCTAssertTrue(didDelete)
        XCTAssertTrue(didSave)
    }

    @MainActor
    func testWorkspaceViewModelDoesNotDoubleWrapCutoverGatedClientAndWiresQrClient() {
        let protectedGate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: nil,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedGate
        )
        let migrator = LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedGate)
        let gate = BootstrapCutoverGate(migrator: migrator)
        let bridge = FakeNativeClientBridge()
        let liveClient = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: NativePairedMachineStore(backend: InMemoryKeychainBackend()),
            enableNetworkMonitor: false
        )
        let alreadyGated = CutoverGatedGoatCoreClient(underlying: liveClient, cutoverGate: gate)
        let workspace = WorkspaceViewModel(client: alreadyGated, identity: .preview, cutoverGate: gate)
        guard let outer = workspace.client as? CutoverGatedGoatCoreClient else {
            XCTFail("Expected CutoverGatedGoatCoreClient")
            return
        }
        XCTAssertFalse(
            outer.underlying is CutoverGatedGoatCoreClient,
            "WorkspaceViewModel must never double-wrap CutoverGatedGoatCoreClient"
        )
        XCTAssertTrue(outer === alreadyGated, "Identical cutoverGate should reuse the existing wrapper")
        XCTAssertNotNil(workspace.qrApprovalClient, "WorkspaceViewModel must wire live qrApprovalClient")
    }
}
