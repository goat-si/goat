import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression suite for Build 19 P0 Lane iOS-19B:
/// - `iOS P0-9`: Remote subthread real title, machine name, provider/model, reasoning levels,
///   inline request target scoping, and `subscribe_providers { machine }`.
/// - `iOS P0-1`: Central remote fleet peer routing + `"machine"` injection in `performCanonicalRPCInternal`.
/// - `iOS P0-4`: Live wiring of `frames.onTemporaryWebSessionAlert` and `presenceAndPush.setCloudEntitlementReader`.
final class Build19RemoteSubthreadAndRPCsTests: XCTestCase {
    private static let hubEnvID = "env-hub-mbp"
    private static let hubNodeID = "hubnode26charbase32ident01"
    private static let hubDisplayName = "jun's MacBook Pro"
    private static let lidgeNodeID = "lidge"
    private static let mbp2NodeID = "macbookpro2"

    private final class SendableBox<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var storage: T
        init(_ initial: T) { storage = initial }
        func withValue<R>(_ body: (inout T) -> R) -> R { lock.withLock { body(&storage) } }
        var value: T { lock.withLock { storage } }
    }

    private final class RecordingBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        struct RecordedRPC {
            let socketID: String
            let environmentID: String
            let method: String
            let params: [String: Any]
            let clientRequestID: String?
        }

        struct RecordedSubscription {
            let socketID: String
            let environmentID: String
            let topic: String
            let params: [String: Any]?
            let cursor: String?
        }

        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var rpcs: [RecordedRPC] = []
        private var subs: [RecordedSubscription] = []

        var recordedRPCs: [RecordedRPC] { lock.withLock { rpcs } }
        var recordedSubscriptions: [RecordedSubscription] { lock.withLock { subs } }

        func clearRecords() {
            lock.withLock {
                rpcs.removeAll()
                subs.removeAll()
            }
        }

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
                    socketID: socketID,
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
        func subscribeTopic(
            socketID: String,
            environmentID: String,
            topic: String,
            paramsJSON: String?,
            cursor: String?
        ) throws {
            let parsed = paramsJSON.flatMap { LiveGoatCoreClientProjections.parseJSONObject($0) }
            lock.withLock {
                subs.append(RecordedSubscription(
                    socketID: socketID,
                    environmentID: environmentID,
                    topic: topic,
                    params: parsed,
                    cursor: cursor
                ))
            }
            try inner.subscribeTopic(
                socketID: socketID,
                environmentID: environmentID,
                topic: topic,
                paramsJSON: paramsJSON,
                cursor: cursor
            )
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
            try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64)
        }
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

    private func makeConnectedHubClient(
        remoteSettings: Bool = true,
        keychainBackend: InMemoryKeychainForRealHub = InMemoryKeychainForRealHub()
    ) async throws -> (LiveGoatCoreClient, RecordingBridge, String, InMemoryKeychainForRealHub) {
        let bridge = RecordingBridge()
        let store = NativePairedMachineStore(backend: keychainBackend)
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.hubNodeID,
                displayName: Self.hubDisplayName,
                remoteNoisePubB64: Data(repeating: 0x19, count: 32).base64EncodedString(),
                relays: [],
                direct: ["127.0.0.1:4190"],
                hostAddress: "127.0.0.1:4190",
                routeKindRaw: "direct_lan"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        client.workspaceBurstCoalesceNanoseconds = 0
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(bridge.inner.openedSockets.first?.socketID)

        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "environmentId": Self.hubEnvID,
                "label": Self.hubDisplayName,
                "scopes": ["orchestration:read", "orchestration:operate", "settings:write", "filesystem:read", "filesystem:write"],
                "capabilities": ["push/1", "phone_alerts/1"],
            ])
        )
        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "host_status",
                "remoteMarkRead": true,
                "remoteThreadCommands": true,
                "remoteDeleteArchive": true,
                "remoteMoreThreadCommands": true,
                "remoteSettings": remoteSettings,
            ])
        )
        // Hub's own local provider catalog only has `pi-default` with no reasoning levels.
        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "providers",
                "subId": "sub-providers-hub",
                "providers": [
                    [
                        "instanceId": "pi",
                        "driver": "pi",
                        "displayName": "Pi",
                        "enabled": true,
                        "probe": [
                            "models": [
                                [
                                    "slug": "pi-default",
                                    "name": "Pi default",
                                    "isDefault": true,
                                    "capabilities": ["supportsReasoning": false],
                                ],
                            ],
                        ],
                    ],
                ],
            ])
        )
        // Fleet summary advertises active remote peers `lidge` and `macbookpro2`.
        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet_summary",
                "seq": 1,
                "homeNodeId": Self.hubEnvID,
                "machines": [
                    [
                        "machine": ["nodeId": Self.lidgeNodeID, "name": "lidge"],
                        "state": "online",
                        "enabled": true,
                        "hidden": false,
                    ],
                    [
                        "machine": ["nodeId": Self.mbp2NodeID, "name": "macbookpro2"],
                        "state": "online",
                        "enabled": true,
                        "hidden": false,
                    ],
                    [
                        "machine": ["nodeId": "offline-peer", "name": "Offline Mini"],
                        "state": "offline",
                        "enabled": true,
                        "hidden": false,
                    ],
                ],
            ])
        )
        return (client, bridge, socketID, keychainBackend)
    }

    private func remoteAntigravityProvidersPayload() -> [[String: Any]] {
        [
            [
                "instanceId": "antigravity",
                "driver": "antigravity",
                "displayName": "Antigravity",
                "enabled": true,
                "probe": [
                    "models": [
                        [
                            "slug": "gemini-4-neon",
                            "name": "Gemini 4 Neon",
                            "isDefault": true,
                            "capabilities": [
                                "supportsReasoning": true,
                                "optionDescriptors": [
                                    [
                                        "id": "reasoningEffort",
                                        "label": "Reasoning effort",
                                        "type": "select",
                                        "role": "reasoning",
                                        "options": [
                                            ["id": "low", "label": "Low"],
                                            ["id": "medium", "label": "Medium"],
                                            ["id": "high", "label": "High", "isDefault": true],
                                            ["id": "xhigh", "label": "Max"],
                                        ],
                                    ],
                                ],
                            ],
                        ],
                    ],
                ],
            ],
        ]
    }

    private func emitRemoteAntigravityProviders(
        bridge: RecordingBridge,
        socketID: String,
        nodeID: String,
        name: String
    ) {
        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "providers",
                "subId": "sub-providers-\(nodeID)",
                "machine": ["nodeId": nodeID, "name": name],
                "providers": remoteAntigravityProvidersPayload(),
            ])
        )
    }

    // MARK: - P0-9: Uncached Remote Subthread Real Title, Machine Name, Model/Reasoning & Phone-Safe Remote Provider Hydration

    func testRemoteSubthreadWithoutCachedCardHydratesRealTitleMachineModelViaPhoneAllowedRPC() async throws {
        let (client, bridge, _, _) = try await makeConnectedHubClient(remoteSettings: true)

        // 1. Paired phone sockets must NEVER send LocalUiOnly `subscribe_providers { machine }` (`phone_policy.rs:522`).
        let forbiddenRemoteProvSubs = bridge.recordedSubscriptions.filter {
            $0.topic == "subscribe_providers" && $0.params?["machine"] != nil
        }
        XCTAssertTrue(
            forbiddenRemoteProvSubs.isEmpty,
            "Paired phone socket must never emit LocalUiOnly subscribe_providers { machine }"
        )

        // 2. Open an uncached remote subthread via `env-hub::goat2-remote:lidge:thr_sub_99`.
        //    `loadThreadDetail` hydrates `lidge` providers via phone-allowed `get_machine_new_thread_options { machine }`!
        let latestPageJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "page",
            "threadId": "thr_sub_99",
            "hasMore": true,
            "lines": [
                [
                    "v": 1,
                    "seq": 10,
                    "at": "2026-12-22T00:10:00Z",
                    "type": "thread.created",
                    "kind": "thread",
                    "title": "Remote Build 19 Audit",
                    "engine": [
                        "providerInstanceId": "antigravity",
                        "modelSelection": [
                            "instanceId": "antigravity",
                            "model": "gemini-4-neon",
                            "options": [
                                ["id": "reasoningEffort", "value": "high"],
                            ],
                        ],
                        "runtimeMode": "full-access",
                        "cwd": "/srv/goat",
                    ],
                ],
                [
                    "v": 1,
                    "seq": 11,
                    "at": "2026-12-22T00:10:05Z",
                    "type": "thread.changed",
                    "title": "Remote Build 19 Audit (lidge)",
                ],
                [
                    "v": 1,
                    "seq": 12,
                    "at": "2026-12-22T00:10:10Z",
                    "type": "request.opened",
                    "requestId": "req-remote-sub-1",
                    "itemId": "item-appr-1",
                    "kind": "approval",
                ],
                [
                    "v": 1,
                    "seq": 13,
                    "at": "2026-12-22T00:10:11Z",
                    "type": "item.completed",
                    "item": [
                        "id": "item-appr-1",
                        "type": "approval_request",
                        "requestId": "req-remote-sub-1",
                        "requestKind": "command",
                        "prompt": "Run cargo test",
                        "title": "Run cargo test",
                    ],
                ],
            ],
        ])
        let olderPageJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "page",
            "threadId": "thr_sub_99",
            "hasMore": false,
            "lines": [
                [
                    "v": 1,
                    "seq": 1,
                    "at": "2026-12-22T00:09:00Z",
                    "type": "thread.created",
                    "kind": "thread",
                    "title": "Remote Build 19 Audit",
                    "engine": [
                        "providerInstanceId": "antigravity",
                        "modelSelection": [
                            "instanceId": "antigravity",
                            "model": "gemini-4-neon",
                            "options": [
                                ["id": "reasoningEffort", "value": "high"],
                            ],
                        ],
                        "runtimeMode": "full-access",
                        "cwd": "/srv/goat",
                    ],
                ],
            ],
        ])
        let remoteOptionsJSON = LiveGoatCoreClientProjections.encodeJSON([
            "machineNewThreadOptions": [
                "projects": [],
                "providers": remoteAntigravityProvidersPayload(),
            ],
        ])
        bridge.inner.rpcResponder = { method, paramsJSON in
            if method == "get_machine_new_thread_options" {
                return (true, remoteOptionsJSON, nil)
            }
            guard method == "read_page" else { return (true, "{}", nil) }
            let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
            let before = LiveGoatCoreClientProjections.uint64Value(obj?["before"]) ?? 0
            return (true, before <= 10 ? olderPageJSON : latestPageJSON, nil)
        }

        let remoteScopedID = "\(Self.hubEnvID)::goat2-remote:\(Self.lidgeNodeID):thr_sub_99"
        let detail = try await client.loadThreadDetail(threadID: remoteScopedID, machineID: nil)

        // Verify phone-allowed `get_machine_new_thread_options { machine: lidge }` hydrated `lidge` catalog without polluting Hub.
        let optionsRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "get_machine_new_thread_options" }))
        XCTAssertEqual(optionsRPC.environmentID, Self.hubEnvID)
        XCTAssertEqual((optionsRPC.params["machine"] as? [String: Any])?["nodeId"] as? String, Self.lidgeNodeID)
        XCTAssertEqual(client.frames.catalog.liveModelsByEnvironment()[Self.lidgeNodeID]?.models.map(\.id), ["gemini-4-neon"])
        XCTAssertEqual(client.frames.catalog.liveModelsByEnvironment()[Self.hubEnvID]?.models.map(\.id), ["pi-default"])

        // Still ZERO LocalUiOnly `subscribe_providers { machine }` frames emitted!
        XCTAssertTrue(
            bridge.recordedSubscriptions.filter { $0.topic == "subscribe_providers" && $0.params?["machine"] != nil }.isEmpty
        )

        // Header title & machine MUST reflect `lidge`, NOT `"Thread"` / `"thr_sub_99"` / `"jun's MacBook Pro"`.
        XCTAssertEqual(detail.summary.title, "Remote Build 19 Audit (lidge)")
        XCTAssertEqual(detail.summary.machineName, "lidge")
        XCTAssertEqual(detail.summary.machineID, Self.lidgeNodeID)

        // When opened via Hub transport scope (matching `ThreadLinkResolver` -> `ThreadDetailViewModel`),
        // header still displays real title + `"lidge"`, real model `gemini-4-neon`, AND `summary.machineID`
        // matches the Hub scope so `ThreadDetailViewModel.sendDraft()` never fails with "different host".
        let hubScopedDetail = try await client.loadThreadDetail(threadID: remoteScopedID, machineID: Self.hubEnvID)
        XCTAssertEqual(hubScopedDetail.summary.title, "Remote Build 19 Audit (lidge)")
        XCTAssertEqual(hubScopedDetail.summary.machineName, "lidge")
        XCTAssertEqual(hubScopedDetail.summary.machineID, Self.hubEnvID)
        XCTAssertEqual(hubScopedDetail.composerConfig.modelID, "gemini-4-neon")
        XCTAssertEqual(hubScopedDetail.availableModels.map(\.id), ["gemini-4-neon"])

        // Composer MUST reflect `antigravity / gemini-4-neon` + reasoning levels, NOT Hub `Pi default`.
        XCTAssertEqual(detail.composerConfig.modelID, "gemini-4-neon")
        XCTAssertEqual(detail.composerConfig.providerInstanceID, "antigravity")
        XCTAssertEqual(detail.composerConfig.modelLabel, "Gemini 4 Neon")
        XCTAssertEqual(detail.composerConfig.effort, .high)
        XCTAssertEqual(detail.availableModels.map(\.id), ["gemini-4-neon"])
        XCTAssertEqual(detail.availableModels.first?.supportsReasoningEffort, true)

        // Inline request target MUST be recorded under remote `lidge`, NOT Hub `env-hub-mbp`.
        let recordedTarget = client.frames.threadRequestTarget(for: "req-remote-sub-1")
        XCTAssertEqual(recordedTarget?.environmentID, Self.lidgeNodeID)
        XCTAssertEqual(recordedTarget?.threadID, "thr_sub_99")

        // Resolving that inline approval must route over Hub socket with `"machine": { nodeId: "lidge" }`.
        bridge.clearRecords()
        try await client.resolveDecision(decisionID: "req-remote-sub-1", action: .approve)
        let resolveRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "resolve_request" }))
        XCTAssertEqual(resolveRPC.environmentID, Self.hubEnvID)
        XCTAssertEqual(resolveRPC.params["threadId"] as? String, "thr_sub_99")
        XCTAssertEqual(resolveRPC.params["requestId"] as? String, "req-remote-sub-1")
        XCTAssertEqual((resolveRPC.params["machine"] as? [String: Any])?["nodeId"] as? String, Self.lidgeNodeID)

        // Pagination (`loadOlderThreadHistory`) must preserve remote node metadata & model catalog too.
        let older = try await client.loadOlderThreadHistory(
            threadID: remoteScopedID,
            machineID: nil,
            beforeSeq: 10,
            limit: 50
        )
        XCTAssertEqual(older.detail.summary.title, "Remote Build 19 Audit (lidge)")
        XCTAssertEqual(older.detail.summary.machineName, "lidge")
        XCTAssertEqual(older.detail.summary.machineID, Self.lidgeNodeID)
        XCTAssertEqual(older.detail.composerConfig.modelID, "gemini-4-neon")
        XCTAssertEqual(older.detail.availableModels.map(\.id), ["gemini-4-neon"])
    }

    func testRelayedRemoteCardMetadataAndComposerUpdateUseRemoteNodeCatalog() async throws {
        let (client, bridge, socketID, _) = try await makeConnectedHubClient(remoteSettings: true)
        emitRemoteAntigravityProviders(bridge: bridge, socketID: socketID, nodeID: Self.mbp2NodeID, name: "macbookpro2")

        // Seed relayed ThreadCard for `macbookpro2` on the Hub transport.
        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr_mbp2_lane",
                    "title": "Build 19 Remote Card",
                    "machine": ["nodeId": Self.mbp2NodeID, "name": "macbookpro2"],
                    "engine": [
                        "providerInstanceId": "antigravity",
                        "modelSelection": [
                            "instanceId": "antigravity",
                            "model": "gemini-4-neon",
                            "options": [
                                ["id": "reasoningEffort", "value": "medium"],
                            ],
                        ],
                        "runtimeMode": "full-access",
                    ],
                ],
            ])
        )

        bridge.inner.rpcResponder = { method, _ in
            if method == "read_page" {
                return (true, #"{"type":"page","threadId":"thr_mbp2_lane","hasMore":false,"lines":[]}"#, nil)
            }
            return (true, #"{"ok":true}"#, nil)
        }

        let remoteThreadArg = "\(Self.hubEnvID)::goat2-remote:\(Self.mbp2NodeID):thr_mbp2_lane"
        let detail = try await client.loadThreadDetail(threadID: remoteThreadArg, machineID: nil)
        XCTAssertEqual(detail.summary.title, "Build 19 Remote Card")
        XCTAssertEqual(detail.summary.machineName, "macbookpro2")
        XCTAssertEqual(detail.summary.machineID, Self.mbp2NodeID)
        XCTAssertEqual(detail.composerConfig.modelID, "gemini-4-neon")
        XCTAssertEqual(detail.composerConfig.modelLabel, "Gemini 4 Neon")
        XCTAssertEqual(detail.composerConfig.effort, .medium)

        bridge.clearRecords()
        let updated = try await client.updateComposerConfiguration(
            threadID: remoteThreadArg,
            configuration: ComposerConfiguration(
                modelID: "gemini-4-neon",
                modelLabel: "gemini-4-neon",
                providerInstanceID: nil,
                effort: .max,
                runtimeMode: .fullAccess,
                interactionMode: .build
            )
        )
        XCTAssertEqual(updated.modelLabel, "Gemini 4 Neon")
        let changeRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "change_thread" }))
        XCTAssertEqual(changeRPC.environmentID, Self.hubEnvID)
        XCTAssertEqual((changeRPC.params["machine"] as? [String: Any])?["nodeId"] as? String, Self.mbp2NodeID)
        let selection = try XCTUnwrap(changeRPC.params["modelSelection"] as? [String: Any])
        XCTAssertEqual(selection["instanceId"] as? String, "antigravity")
        XCTAssertEqual(selection["model"] as? String, "gemini-4-neon")
    }

    func testSubscribeProvidersMachineSkippedWhenHostReportsRemoteSettingsFalse() async throws {
        let (_, bridge, _, _) = try await makeConnectedHubClient(remoteSettings: false)
        let remoteProvSubs = bridge.recordedSubscriptions.filter {
            $0.topic == "subscribe_providers" && $0.params?["machine"] != nil
        }
        XCTAssertTrue(
            remoteProvSubs.isEmpty,
            "Client must not send subscribe_providers { machine } when host_status.remoteSettings is false"
        )
    }

    // MARK: - P0-1: Central performCanonicalRPCInternal Phone-Allowed Remote Routing & Strict Rejection of Local-Only Frames

    func testPerformCanonicalRPCInternalRoutesPhoneAllowedRemoteRPCsAndBlocksLocalOnlyAndClosedFrames() async throws {
        let (client, bridge, _, _) = try await makeConnectedHubClient(remoteSettings: true)
        bridge.clearRecords()
        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "workspace_read_file":
                return (true, #"{"workspaceFile":{"exists":false}}"#, nil)
            case "rescan_global_skills":
                return (true, #"{"globalSkills":{"globalSkillsDir":"/srv/skills","skills":[]}}"#, nil)
            case "get_machine_new_thread_options":
                return (true, #"{"machineNewThreadOptions":{"projects":[],"providers":[]}}"#, nil)
            default:
                return (true, #"{"ok":true}"#, nil)
            }
        }

        // 1. Phone-allowed remote-routable RPCs succeed via Hub transport with injected `"machine"`.
        _ = try await client.loadProjectOverviewActionsFile(environmentID: Self.lidgeNodeID, workspaceRoot: "/srv/goat")
        _ = try await client.rescanGlobalSkills(environmentID: Self.lidgeNodeID, threadID: "thr-skills-1")
        for (method, paramsJSON) in [
            ("git_status", #"{"cwd":"/srv/goat"}"#),
            ("vcs_diff", #"{"threadId":"thr-1","scope":"all"}"#),
            ("terminal_list", #"{"threadId":"thr-1"}"#),
            ("pull_request_list", #"{"cwd":"/srv/goat"}"#),
            ("change_thread", #"{"threadId":"thr-1","runtimeMode":"full-access"}"#),
            ("board_action", #"{"action":{"kind":"list"}}"#),
            ("resolve_request", #"{"threadId":"thr-1","requestId":"req-1","outcome":"accept"}"#),
            ("forge_providers", #"{"threadId":"thr-1"}"#),
            ("remove_worktree", #"{"threadId":"thr-1"}"#),
            ("get_machine_new_thread_options", "{}"),
        ] {
            _ = try await client.performCanonicalRPC(
                environmentID: Self.lidgeNodeID,
                method: method,
                paramsJSON: paramsJSON,
                clientRequestID: UUID().uuidString
            )
        }

        let expectedRoutedMethods = [
            "workspace_read_file",
            "rescan_global_skills",
            "git_status",
            "vcs_diff",
            "terminal_list",
            "pull_request_list",
            "change_thread",
            "board_action",
            "resolve_request",
            "forge_providers",
            "remove_worktree",
            "get_machine_new_thread_options",
        ]
        for method in expectedRoutedMethods {
            let rpc = try XCTUnwrap(
                bridge.recordedRPCs.first(where: { $0.method == method }),
                "Expected phone-allowed remote RPC '\(method)' to be dispatched over Hub transport"
            )
            XCTAssertEqual(rpc.environmentID, Self.hubEnvID, "'\(method)' must ride Hub transport socket")
            let machine = try XCTUnwrap(rpc.params["machine"] as? [String: Any], "'\(method)' must inject 'machine'")
            XCTAssertEqual(machine["nodeId"] as? String, Self.lidgeNodeID)
            XCTAssertEqual(machine["name"] as? String, "lidge")
        }

        // 2. Closed non-machine frames, open host-local frames (which would silently mutate the Hub!),
        //    and phone-policy LocalUiOnly-with-machine frames MUST fail closed with .environmentOffline and send ZERO wire RPCs.
        bridge.clearRecords()
        let forbiddenRemoteMethods: [(String, String)] = [
            // Closed frames without `machine` (`deny_unknown_fields`)
            ("update_project", #"{"projectId":"p1","title":"x"}"#),
            ("delete_project", #"{"projectId":"p1","force":true}"#),
            ("read_appearance", "{}"),
            ("update_appearance", #"{"themeAction":{"kind":"resetToDefault"}}"#),
            ("list_app_event_catalog", "{}"),
            ("create_attachment_upload_url", #"{"attachment":{"type":"image","name":"a.png","mimeType":"image/png","sizeBytes":10}}"#),
            // Open frames without `machine` (would silently execute on Hub!)
            ("list_bot_notes", #"{"botId":"bot-1"}"#),
            ("write_bot_notes", #"{"botId":"bot-1","text":"hi"}"#),
            ("proactive_action", #"{"action":{"kind":"get_status"}}"#),
            ("search_threads", #"{"query":"hello"}"#),
            // Phone-policy LocalUiOnly when `machine: Some(_)`
            ("artifact_list", #"{"limit":50}"#),
            ("browse_directory", #"{"partialPath":"/srv"}"#),
            ("create_directory", #"{"parentPath":"/srv","name":"x"}"#),
            ("update_settings", #"{"defaultExecutionMachine":"hub"}"#),
            ("refresh_providers", #"{"instanceId":"codex"}"#),
            ("memory_list_files", #"{"includeConflicts":true}"#),
            ("computer_use_permissions", "{}"),
            ("rescan_global_skills", "{}"), // LocalUiOnly without threadId (`phone_policy.rs:470`)
            ("forge_providers", "{}"),      // LocalUiOnly without threadId (`phone_policy.rs:84`)
            ("remove_worktree", #"{"path":"/srv/.wt/a"}"#), // Closed frame forbids machine without threadId (`client_frame_machines.rs:268`)
        ]
        for (method, paramsJSON) in forbiddenRemoteMethods {
            do {
                _ = try await client.performCanonicalRPC(
                    environmentID: Self.lidgeNodeID,
                    method: method,
                    paramsJSON: paramsJSON,
                    clientRequestID: UUID().uuidString
                )
                XCTFail("Expected environmentOffline for non-relayed / LocalUiOnly method '\(method)'")
            } catch let err as GoatCoreError {
                XCTAssertEqual(err, .environmentOffline(environmentID: Self.lidgeNodeID), "Wrong error for '\(method)'")
            }
        }
        XCTAssertTrue(
            bridge.recordedRPCs.isEmpty,
            "Forbidden remote RPCs must never hit the wire: \(bridge.recordedRPCs.map(\.method))"
        )

        // 3. Direct paired host RPC must NOT inject `"machine"`.
        bridge.clearRecords()
        _ = try await client.performCanonicalRPC(
            environmentID: Self.hubEnvID,
            method: "read_appearance",
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString
        )
        let localRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "read_appearance" }))
        XCTAssertEqual(localRPC.environmentID, Self.hubEnvID)
        XCTAssertNil(localRPC.params["machine"], "Direct Hub RPC must never inject remote 'machine'")

        // 4. Offline peer / unknown host must STILL fail with environmentOffline (strict host isolation).
        do {
            _ = try await client.performCanonicalRPC(
                environmentID: "offline-peer",
                method: "git_status",
                paramsJSON: #"{"cwd":"/srv"}"#,
                clientRequestID: UUID().uuidString
            )
            XCTFail("Expected environmentOffline for offline fleet peer")
        } catch let err as GoatCoreError {
            XCTAssertEqual(err, .environmentOffline(environmentID: "offline-peer"))
        }

        // 5. Revoked paired machine MUST NOT bypass revocation via Hub fleet relay (C-Gate R2 P1 #1).
        client.lock.withLock {
            client.pairedMachines["env-revoked-lidge"] = PersistedPairedMachineRecord(
                environmentID: "env-revoked-lidge",
                nodeID: Self.lidgeNodeID,
                displayName: "Revoked lidge",
                remoteNoisePubB64: Data(repeating: 0x22, count: 32).base64EncodedString(),
                relays: [],
                direct: [],
                hostAddress: "",
                routeKindRaw: "pen_relay"
            )
            client.revokedEnvIDs.insert("env-revoked-lidge")
        }
        bridge.clearRecords()
        do {
            _ = try await client.performCanonicalRPC(
                environmentID: "env-revoked-lidge",
                method: "send_input",
                paramsJSON: #"{"threadId":"thr-1","text":"hi"}"#,
                clientRequestID: UUID().uuidString
            )
            XCTFail("Revoked paired machine must fail closed and never relay through Hub")
        } catch let err as GoatCoreError {
            XCTAssertEqual(err, .environmentOffline(environmentID: "env-revoked-lidge"))
        }
        XCTAssertTrue(bridge.recordedRPCs.isEmpty, "Revoked paired machine must emit zero wire RPCs")
    }

    func testOfflineResolveDecisionOnRemoteSubthreadEnqueuesUnderHubTransportWithMachine() async throws {
        let (client, bridge, _, _) = try await makeConnectedHubClient(remoteSettings: true)
        let remoteOptionsJSON = LiveGoatCoreClientProjections.encodeJSON([
            "machineNewThreadOptions": ["projects": [], "providers": remoteAntigravityProvidersPayload()],
        ])
        let pageJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "page",
            "threadId": "thr_offline_appr",
            "hasMore": false,
            "lines": [
                ["v": 1, "seq": 1, "at": "2026-12-22T00:10:00Z", "type": "request.opened", "requestId": "req-off-1", "itemId": "item-off-1", "kind": "approval"],
                ["v": 1, "seq": 2, "at": "2026-12-22T00:10:01Z", "type": "item.completed", "item": ["id": "item-off-1", "type": "approval_request", "requestId": "req-off-1", "requestKind": "command", "prompt": "Run build"]],
            ],
        ])
        bridge.inner.rpcResponder = { method, _ in
            method == "get_machine_new_thread_options" ? (true, remoteOptionsJSON, nil) : (true, pageJSON, nil)
        }
        _ = try await client.loadThreadDetail(
            threadID: "\(Self.hubEnvID)::goat2-remote:\(Self.lidgeNodeID):thr_offline_appr",
            machineID: nil
        )

        // Hub disconnects -> resolving or dismissing the remote approval must enqueue under Hub envID with `machine`.
        client.lock.withLock { _ = client.socketIDByEnv.removeValue(forKey: Self.hubEnvID) }
        try await client.resolveDecision(decisionID: "req-off-1", action: .approve)

        let hubOutbox = try bridge.listOutbox(environmentID: Self.hubEnvID, scopeID: "thr_offline_appr")
        XCTAssertEqual(hubOutbox.count, 1, "Remote offline approval must enqueue under Hub transport envID so reconnect drains it")
        let queuedEntry = try XCTUnwrap(hubOutbox.first)
        XCTAssertEqual(queuedEntry.kind, .offlineApproval)
        let queuedPayload = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(queuedEntry.payloadJSON))
        XCTAssertEqual(queuedPayload["threadId"] as? String, "thr_offline_appr")
        XCTAssertEqual(queuedPayload["requestId"] as? String, "req-off-1")
        XCTAssertEqual((queuedPayload["machine"] as? [String: Any])?["nodeId"] as? String, Self.lidgeNodeID)
    }

    // MARK: - P0-4: Live Wiring for onTemporaryWebSessionAlert & setCloudEntitlementReader

    func testTemporaryWebSessionAlertCallbackWiredInLiveClient() async throws {
        let (client, bridge, socketID, _) = try await makeConnectedHubClient(remoteSettings: true)
        XCTAssertNotNil(client.frames.onTemporaryWebSessionAlert, "LiveGoatCoreClient.init must wire frames.onTemporaryWebSessionAlert")

        let observedBox = SendableBox<[HostTemporaryWebSessionAlertEvent]>([])
        let deliveredBox = SendableBox<[HostTemporaryWebSessionAlertEvent]>([])
        client.onTemporaryWebSessionAlertDeliveredForTesting = { alert in
            deliveredBox.withValue { $0.append(alert) }
        }
        let observer = NotificationCenter.default.addObserver(
            forName: .goatLiveTemporaryWebSessionAlert,
            object: nil,
            queue: nil
        ) { note in
            if let alert = note.userInfo?["alert"] as? HostTemporaryWebSessionAlertEvent {
                observedBox.withValue { $0.append(alert) }
            }
        }
        defer { NotificationCenter.default.removeObserver(observer) }

        bridge.inner.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "temporary_web_session_alert",
                "sessionId": "web-sess-b19",
                "origin": "https://app.goat.si",
                "browserLabel": "Safari on macOS",
                "ipRegion": "Seoul, KR",
                "createdAt": "2026-12-22T00:00:00Z",
                "expiresAt": "2026-12-22T02:00:00Z",
            ])
        )

        XCTAssertEqual(observedBox.value.count, 1)
        XCTAssertEqual(observedBox.value.first?.sessionID, "web-sess-b19")
        XCTAssertEqual(deliveredBox.value.count, 1)
        XCTAssertEqual(deliveredBox.value.first?.sessionID, "web-sess-b19")
        XCTAssertEqual(client.recentTemporaryWebSessionAlertsSnapshot().map(\.sessionID), ["web-sess-b19"])
    }

    func testCloudEntitlementReaderWiredInLiveClientResolvesStoredSessionAndLegacyEntitlement() async throws {
        let keychain = InMemoryKeychainForRealHub()
        let sessionJSON = #"{"accountId":"acct-b19-push","entitlement":"ent-token-from-keychain"}"#
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: MobileCloudKeychainStorage.defaultService,
            logicalKey: "signed-mobile-session",
            valueData: Data(sessionJSON.utf8),
            accessGroup: nil,
            accessibility: .afterFirstUnlock
        ))

        let (client, _, _, _) = try await makeConnectedHubClient(remoteSettings: true, keychainBackend: keychain)

        let target = HostPushTarget(baseURL: "https://relay.goat.si", accountID: "acct-b19-push", entitlement: "")
        let resolved = client.presenceAndPush.resolveEntitlement(for: target, keychainAccessGroup: nil)
        XCTAssertEqual(resolved, "ent-token-from-keychain")

        // Also verify fallback to migrated LegacyExpoSecureStoreKeys.cloudEntitlementV1.
        let legacyKeychain = InMemoryKeychainForRealHub()
        _ = legacyKeychain.upsert(NativeKeychainWriteItem(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: LegacyExpoSecureStoreKeys.cloudEntitlementV1,
            valueData: Data("ent-legacy-migrated-token".utf8),
            accessGroup: nil,
            accessibility: .afterFirstUnlock
        ))
        let (legacyClient, _, _, _) = try await makeConnectedHubClient(remoteSettings: true, keychainBackend: legacyKeychain)
        let legacyResolved = legacyClient.presenceAndPush.resolveEntitlement(for: target, keychainAccessGroup: nil)
        XCTAssertEqual(legacyResolved, "ent-legacy-migrated-token")
    }
}
