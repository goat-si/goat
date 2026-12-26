import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Wave2-C regression & performance invariant suite covering:
/// 1. iOS-TF5-C parity vs RN: New Task Fleet (`openFleetMachine`, `startFleetThread` lifecycle seed & `unknown_outcome`),
///    Threads Tab relayed-vs-direct card dedup, multi-host FTS history search + snippet preservation,
///    thread organization (`pinOrderKey`, `reorder_pinned_thread`, running-thread archive guard), `phone_alert` frames.
/// 2. iOS-Perf-B (21-Host Transport & RPC Shaping): single JSON parse per WS frame outside `bridge.lock`,
///    fast RFC3339 parser, `refreshBotsAsync` cap-3/10s guard, global single-flight read-RPC dedup with per-waiter cancel,
///    reconnect jitter + stagger, Usage parallel fan-out + ledger reuse across range switches, PR/Settings/Review bounded fan-out + cache.
/// 3. iOS-Perf-C (Workspace & 1,000+ Threads): `@Observable` domain slicing, `detailViewModels` LRU cap 10 + `evictInactiveDetails()`,
///    throttled `liveLifecycleToken` + list-level scroll offset (no per-row `ThreadsScrollViewFinder`), 60s per-thread PR TTL,
///    `workspaceTabActive` gating on `LibraryTabView` & `InboxTabView`.
final class LiveWave2CTransportThreadsPerfTests: XCTestCase {
    // MARK: - Helpers

    private final class LockedBox<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var _value: T
        init(_ value: T) { _value = value }
        var value: T {
            get { lock.withLock { _value } }
            set { lock.withLock { _value = newValue } }
        }
        @discardableResult
        func mutate<R>(_ body: (inout T) -> R) -> R {
            lock.withLock { body(&_value) }
        }
    }

    private static func makePairedClient(
        machineCount: Int = 1,
        nodeIDs: [String]? = nil,
        bridge: FakeNativeClientBridge = FakeNativeClientBridge(),
        reconnectBaseDelaySeconds: TimeInterval = 0.05,
        reconnectMaxDelaySeconds: TimeInterval = 0.20,
        hotShellStore: NativeHotShellSnapshotStore? = nil
    ) throws -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, envIDs: [String]) {
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain)
        var records: [PersistedPairedMachineRecord] = []
        var envIDs: [String] = []
        for idx in 1...machineCount {
            let envID = "env-w2c-\(idx)"
            let nodeID = (nodeIDs != nil && idx - 1 < (nodeIDs?.count ?? 0)) ? nodeIDs![idx - 1] : "node-w2c-\(idx)"
            let phoneIdentity = try bridge.newPhoneIdentity()
            let keyRef = "goat.native.phone.identity.\(envID)"
            _ = keychain.upsert(NativeKeychainWriteItem(
                service: LegacyExpoSecureStoreReader.defaultNativeService,
                logicalKey: keyRef,
                valueData: Data(phoneIdentity.noiseKeyB64.utf8),
                accessGroup: nil,
                accessibility: .whenUnlockedThisDeviceOnly
            ))
            records.append(PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: nodeID,
                displayName: "Host \(idx)",
                remoteNoisePubB64: "remote-pub-\(idx)",
                relays: ["https://relay.goat.test"],
                direct: [],
                hostAddress: "https://relay.goat.test",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue,
                phoneKeyRef: keyRef
            ))
            envIDs.append(envID)
        }
        store.savePairedMachines(records)
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .dev,
            machineStore: store,
            reconnectBaseDelaySeconds: reconnectBaseDelaySeconds,
            reconnectMaxDelaySeconds: reconnectMaxDelaySeconds,
            enableNetworkMonitor: false,
            hotShellStore: hotShellStore
        )
        return (client, bridge, envIDs)
    }

    private static func socketID(for envID: String, nodeID: String? = nil, bridge: FakeNativeClientBridge) -> String {
        if let match = bridge.openedSockets.last(where: {
            $0.socketID.contains(envID) || (nodeID != nil && $0.nodeID == nodeID)
        }) {
            return match.socketID
        }
        return bridge.openedSockets.last?.socketID ?? "sock-\(envID)"
    }

    private static func connectEnv(
        _ envID: String,
        nodeID: String? = nil,
        label: String = "Host",
        capabilities: [String] = ["phone_alerts/1"],
        bridge: FakeNativeClientBridge
    ) {
        let sock = socketID(for: envID, nodeID: nodeID, bridge: bridge)
        var hello: [String: Any] = [
            "type": "phone_hello",
            "environmentId": nodeID ?? envID,
            "nodeId": nodeID ?? envID,
            "label": label,
            "trustLevel": "owner",
            "platform": "darwin",
            "scopes": ["orchestration:read", "orchestration:operate", "source-control:write", "filesystem:read"],
            "capabilities": capabilities,
        ]
        if nodeID == nil {
            hello["nodeId"] = envID
        }
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(hello)
        )
    }

    // MARK: - Deliverable 1: TF5-C RN Parity

    func testOpenFleetMachineFetchesOptionsPopulatesProvidersAndCachesProjects() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 1)
        let hubEnv = envIDs[0]
        _ = try await client.loadWorkspaceSnapshot()
        Self.connectEnv(hubEnv, label: "Hub Mac", bridge: bridge)

        let peerNode = "node-linux-fleet-1"
        bridge.emitInboundFrame(
            environmentID: hubEnv,
            socketID: Self.socketID(for: hubEnv, bridge: bridge),
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet",
                "snapshot": [
                    "machines": [[
                        "penNodeId": peerNode,
                        "status": [
                            "machine": [
                                "nodeId": peerNode,
                                "name": "Linux Fleet",
                            ],
                            "state": "online",
                            "enabled": true,
                            "hidden": false,
                            "link": ["phase": "connected"],
                        ],
                    ]],
                ],
            ])
        )

        let capturedRPCs = LockedBox<[(method: String, paramsJSON: String)]>([])
        bridge.rpcResponder = { method, paramsJSON in
            capturedRPCs.mutate { $0.append((method, paramsJSON)) }
            if method == "get_machine_new_thread_options" {
                let response: [String: Any] = [
                    "machineNewThreadOptions": [
                        "projects": [
                            [
                                "id": "proj-active",
                                "title": "Active Repo",
                                "workspaceRoot": "/srv/active",
                                "pinned": true,
                            ],
                            [
                                "id": "proj-archived",
                                "title": "Archived Repo",
                                "workspaceRoot": "/srv/archived",
                                "archivedAt": "2026-12-01T00:00:00Z",
                            ],
                        ],
                        "worktreeProjectIds": ["proj-active"],
                        "providers": [[
                            "instanceId": "codex-remote",
                            "driver": "codex",
                            "displayName": "Codex",
                            "available": true,
                            "models": [[
                                "id": "gpt-6.1-terra",
                                "label": "GPT 6.1 Terra",
                            ]],
                        ]],
                    ],
                ]
                return (true, LiveGoatCoreClientProjections.encodeJSON(response), nil)
            }
            return (true, "{}", nil)
        }

        let projects = try await client.openFleetMachine(environmentId: peerNode)
        XCTAssertEqual(projects.map(\.id), ["proj-active"], "Archived fleet projects must be filtered out")
        XCTAssertEqual(projects.first?.environmentId, peerNode)
        XCTAssertEqual(projects.first?.isGitRepository, true, "worktreeProjectIds must mark isGitRepository")

        let ctx = try await client.loadNewTaskContext()
        XCTAssertTrue(ctx.projects.contains(where: { $0.id == "proj-active" && $0.environmentId == peerNode }))
        let peerModels = ctx.modelsByEnvironment[peerNode]?.models ?? []
        XCTAssertTrue(peerModels.contains(where: { $0.id == "gpt-6.1-terra" }), "openFleetMachine must ingest peer providers into catalog")
    }

    func testStartFleetThreadSeedsProvisionalLifecycleAndMapsUnknownOutcome() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 1)
        let hubEnv = envIDs[0]
        _ = try await client.loadWorkspaceSnapshot()
        Self.connectEnv(hubEnv, label: "Hub Mac", bridge: bridge)

        let peerNode = "node-fleet-worker"
        bridge.emitInboundFrame(
            environmentID: hubEnv,
            socketID: Self.socketID(for: hubEnv, bridge: bridge),
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet",
                "snapshot": [
                    "machines": [[
                        "penNodeId": peerNode,
                        "status": [
                            "machine": [
                                "nodeId": peerNode,
                                "name": "Worker Box",
                            ],
                            "state": "online",
                            "enabled": true,
                            "hidden": false,
                            "link": ["phase": "connected"],
                        ],
                    ]],
                ],
            ])
        )

        let startParamsBox = LockedBox<String>("")
        bridge.rpcResponder = { method, paramsJSON in
            if method == "start_thread" {
                startParamsBox.value = paramsJSON
                return (false, nil, "unknown_outcome")
            }
            return (true, "{}", nil)
        }

        let request = NewTaskFleetStartRequest(
            threadId: "thr-client-1",
            commandId: "cmd-1",
            messageId: "msg-1",
            createdAt: Date(timeIntervalSince1970: 1_797_760_800),
            environmentId: peerNode,
            transportEnvironmentId: hubEnv,
            machineLabel: "Worker Box",
            projectId: "proj-1",
            cwd: "/srv/repo",
            workspace: NewTaskWorkspaceSelection(
                mode: .local,
                branch: NewTaskBranchRef(name: "main", isDefault: true),
                worktreePath: nil,
                startFromOrigin: false
            ),
            configuration: ComposerConfiguration(),
            text: "Run diagnostics",
            uploadedAttachments: []
        )

        do {
            _ = try await client.startFleetThread(request)
            XCTFail("Expected unknownOutcome error")
        } catch let err as NewTaskFleetStartError {
            if case .unknownOutcome = err {
                // Expected
            } else {
                XCTFail("Expected .unknownOutcome, got \(err)")
            }
        }

        // Verify local mode for fleet omits `branch` in workspaceStrategy (RN use-new-task-fleet.ts)
        let decodedParams = LiveGoatCoreClientProjections.parseJSONObject(startParamsBox.value)
        let wsStrategy = decodedParams?["workspaceStrategy"] as? [String: Any]
        XCTAssertEqual(wsStrategy?["type"] as? String, "root")
        XCTAssertNil(wsStrategy?["branch"], "Fleet local mode must omit branch from workspaceStrategy")

        // Now succeed and verify provisional lifecycle is seeded before card_changed arrives
        bridge.rpcResponder = { method, _ in
            if method == "start_thread" {
                return (true, #"{"threadId":"thr-remote-99"}"#, nil)
            }
            return (true, "{}", nil)
        }
        let ref = try await client.startFleetThread(request)
        XCTAssertEqual(ref.environmentId, peerNode)
        XCTAssertEqual(ref.threadId, "thr-remote-99")
        let scoped = HostScopedThreadID.format(environmentID: peerNode, threadID: "thr-remote-99")
        let seeded = client.frames.threadList.lifecycleRecord(forScopedID: scoped)
        XCTAssertNotNil(seeded, "startFleetThread must seed provisional lifecycle so immediate open routes via hub transport")
        XCTAssertEqual(seeded?.transportEnvironmentID, hubEnv)
        XCTAssertEqual(seeded?.remoteMachineNodeID, peerNode)
    }

    func testRelayedVsDirectCardDedupDirectWinsAndHubRemovalPreservesDirect() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(
            machineCount: 2,
            nodeIDs: ["node-hub-a", "node-mac-b"]
        )
        let hubA = envIDs[0]
        let envB = envIDs[1]
        _ = try await client.loadWorkspaceSnapshot()
        // Only the home machine dials on load (two-socket governor); connecting another one is an explicit user action.
        _ = try await client.reconnectMachine(id: envB)
        Self.connectEnv(hubA, nodeID: "node-hub-a", label: "Hub A", bridge: bridge)
        Self.connectEnv(envB, nodeID: "node-mac-b", label: "Mac B", bridge: bridge)

        let sockA = Self.socketID(for: hubA, nodeID: "node-hub-a", bridge: bridge)
        let sockB = Self.socketID(for: envB, nodeID: "node-mac-b", bridge: bridge)

        // Direct card on Mac B (envB, localNodeID = node-mac-b)
        bridge.emitInboundFrame(
            environmentID: envB,
            socketID: sockB,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-shared-1",
                    "title": "Direct Title",
                    "status": "idle",
                    "appliedSeq": 10,
                    "updatedAt": "2026-12-20T10:00:00.000Z",
                ],
            ])
        )
        // Hub A relays Mac B's same thread with machine.nodeId = node-mac-b
        bridge.emitInboundFrame(
            environmentID: hubA,
            socketID: sockA,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-shared-1",
                    "title": "Relayed Stale Title",
                    "status": "idle",
                    "appliedSeq": 12,
                    "updatedAt": "2026-12-20T10:01:00.000Z",
                    "machine": ["nodeId": "node-mac-b", "name": "Mac B"],
                ],
            ])
        )

        let live = client.frames.liveThreads()
        let matching = live.filter { HostScopedThreadID.rawThreadID(from: $0.id) == "thr-shared-1" }
        XCTAssertEqual(matching.count, 1, "Relayed and direct cards for the same paired host thread must deduplicate to 1 row")
        XCTAssertEqual(matching.first?.title, "Direct Title", "Direct paired card must beat hub-relayed copy")
        XCTAssertEqual(matching.first?.machineID, envB, "Canonical machineID must resolve to paired environmentID")

        let directScoped = HostScopedThreadID.format(environmentID: envB, threadID: "thr-shared-1")
        let lifecycleBeforeRemoval = client.frames.threadList.lifecycleRecord(forScopedID: directScoped)
        XCTAssertEqual(lifecycleBeforeRemoval?.transportEnvironmentID, envB, "Relayed card must not clobber direct lifecycle transport")
        XCTAssertNil(lifecycleBeforeRemoval?.remoteMachineNodeID, "Direct lifecycle must stay non-remote")

        // Hub A removes the relayed copy -> Mac B's direct card and lifecycle must remain intact!
        bridge.emitInboundFrame(
            environmentID: hubA,
            socketID: sockA,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_removed",
                "threadId": "thr-shared-1",
                "machine": ["nodeId": "node-mac-b"],
            ])
        )
        let afterRemoval = client.frames.liveThreads().filter { HostScopedThreadID.rawThreadID(from: $0.id) == "thr-shared-1" }
        XCTAssertEqual(afterRemoval.count, 1, "Hub card_removed must not delete Mac B's direct card")
        XCTAssertEqual(
            client.frames.threadList.lifecycleRecord(forScopedID: directScoped)?.transportEnvironmentID,
            envB,
            "Hub card_removed must not wipe Mac B's direct lifecycle"
        )
    }

    @MainActor
    func testMultiHostFTSSearchFansOutFixesMetadataAndPreservesSnippet() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 2)
        let env1 = envIDs[0]
        let env2 = envIDs[1]
        _ = try await client.loadWorkspaceSnapshot()
        // Only the home machine dials on load (two-socket governor); connecting another one is an explicit user action.
        _ = try await client.reconnectMachine(id: env2)
        Self.connectEnv(env1, label: "Mac One", bridge: bridge)
        Self.connectEnv(env2, label: "Mac Two", bridge: bridge)

        // Seed a live card on env1 whose previewText is different from the FTS match snippet
        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: Self.socketID(for: env1, bridge: bridge),
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-fts-1",
                    "title": "Alpha Thread",
                    "latestAnswerExcerpt": "Latest live answer excerpt",
                    "status": "idle",
                    "updatedAt": "2026-12-20T10:00:00.123Z",
                ],
            ])
        )

        let queriedEnvs = LockedBox<[(env: String, params: String)]>([])
        bridge.rpcResponder = { method, paramsJSON in
            guard method == "search_threads" else { return (true, "{}", nil) }
            // FakeNativeClientBridge doesn't pass env to rpcResponder, so inspect recordedRPCs afterwards;
            // return distinct hits based on call index.
            let idx = queriedEnvs.mutate { list -> Int in
                list.append(("call-\(list.count + 1)", paramsJSON))
                return list.count
            }
            if idx == 1 {
                let payload: [String: Any] = [
                    "searchThreads": [
                        "matches": [
                            [
                                "threadId": "thr-fts-1",
                                "title": "Alpha Thread",
                                "snippet": "matched **needle** in history",
                                "kind": "user",
                                "status": "waiting",
                                "updatedAt": "2026-12-20T10:05:00.456Z",
                            ],
                            [
                                "threadId": "thr-sidechat",
                                "title": "Side Chat",
                                "snippet": "should be filtered",
                                "sideChat": true,
                                "kind": "user",
                            ],
                        ],
                        "hasMore": false,
                        "total": 2,
                    ],
                ]
                return (true, LiveGoatCoreClientProjections.encodeJSON(payload), nil)
            } else {
                let payload: [String: Any] = [
                    "searchThreads": [
                        "matches": [
                            [
                                "threadId": "thr-fts-2",
                                "title": "Beta Worker",
                                "snippet": "worker match snippet",
                                "kind": "worker",
                                "status": "idle",
                                "updatedAt": "2026-12-20T10:06:00.789Z",
                            ],
                        ],
                        "hasMore": false,
                        "total": 1,
                    ],
                ]
                return (true, LiveGoatCoreClientProjections.encodeJSON(payload), nil)
            }
        }

        let page = try await client.searchThreads(query: ThreadSearchQuery(query: "needle", limit: 20))
        let searchRPCs = bridge.recordedRPCs.filter { $0.method == "search_threads" }
        XCTAssertEqual(Set(searchRPCs.map(\.environmentID)), Set([env1, env2]), "All-machines FTS search must fan out to all connected hosts")
        for rpc in searchRPCs {
            let p = LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON)
            XCTAssertEqual(p?["excludeSideChats"] as? Bool, true, "search_threads must send excludeSideChats: true")
        }
        XCTAssertFalse(page.items.contains(where: { HostScopedThreadID.rawThreadID(from: $0.id) == "thr-sidechat" }), "Side chats must be excluded")
        let alpha = try XCTUnwrap(page.items.first(where: { HostScopedThreadID.rawThreadID(from: $0.id) == "thr-fts-1" }))
        XCTAssertEqual(alpha.isOwnedAgent, true, "kind=user must have isOwnedAgent == true")
        XCTAssertEqual(alpha.status, .waiting, "status=waiting must map to .waiting")
        XCTAssertNotNil(alpha.updatedAt, "Fractional RFC3339 updatedAt must parse cleanly")
        XCTAssertEqual(alpha.previewText, "matched **needle** in history")

        let beta = try XCTUnwrap(page.items.first(where: { HostScopedThreadID.rawThreadID(from: $0.id) == "thr-fts-2" }))
        XCTAssertEqual(beta.isOwnedAgent, false, "kind=worker must have isOwnedAgent == false")

        // Verify ThreadsViewModel.listedThreads preserves FTS snippet when searching (does not overwrite with live excerpt)
        let vm = ThreadsViewModel()
        vm.openSearch(entryOffset: nil)
        vm.searchQuery = "needle"
        await vm.loadPage { _ in page }
        let ws = try await client.loadWorkspaceSnapshot()
        let listed = vm.listedThreads(snapshot: ws)
        let listedAlpha = try XCTUnwrap(listed.first(where: { HostScopedThreadID.rawThreadID(from: $0.id) == "thr-fts-1" }))
        XCTAssertEqual(listedAlpha.previewText, "matched **needle** in history", "Search mode must preserve FTS snippet over live excerpt")
    }

    @MainActor
    func testThreadOrganizationPinReorderAndRunningArchiveGuard() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 1)
        let env1 = envIDs[0]
        _ = try await client.loadWorkspaceSnapshot()
        Self.connectEnv(env1, label: "Mac One", bridge: bridge)
        let sock = bridge.openedSockets.last?.socketID ?? "sock-1"

        // Seed two pinned threads with pinOrderKey
        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "cards_changed",
                "cards": [
                    [
                        "id": "thr-pin-1",
                        "title": "Pin One",
                        "status": "idle",
                        "pinnedAt": "2026-12-20T09:00:00Z",
                        "pinOrderKey": "bm",
                        "updatedAt": "2026-12-20T09:00:00Z",
                    ],
                    [
                        "id": "thr-pin-2",
                        "title": "Pin Two",
                        "status": "idle",
                        "pinnedAt": "2026-12-20T09:01:00Z",
                        "pinOrderKey": "cm",
                        "updatedAt": "2026-12-20T09:01:00Z",
                    ],
                ],
            ])
        )

        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let lifecycleSnap = try await client.loadThreadListLifecycle(threadIDs: ["\(env1)::thr-pin-1", "\(env1)::thr-pin-2"])
        XCTAssertTrue(lifecycleSnap.calls.contains(.move), "loadThreadListLifecycle must advertise .move")
        XCTAssertTrue(lifecycleSnap.capabilities[env1]?.contains(.pinReorder) == true, "Capabilities must include .pinReorder")

        try await client.moveThread(threadID: "\(env1)::thr-pin-2", direction: .up)
        let reorderRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "reorder_pinned_thread" }))
        let reorderParams = LiveGoatCoreClientProjections.parseJSONObject(reorderRPC.paramsJSON)
        XCTAssertEqual(reorderParams?["threadId"] as? String, "thr-pin-2")
        let newKey = try XCTUnwrap(reorderParams?["orderKey"] as? String)
        XCTAssertTrue(LiveGoatCoreClient.isValidPinOrderKey(newKey))
        XCTAssertTrue(newKey < "bm", "Moving Pin Two above Pin One ('bm') must compute an orderKey < 'bm'")

        // Running-thread archive guard in ThreadsViewModel
        let workingThread = ThreadSummary(
            id: "\(env1)::thr-working",
            title: "Busy Thread",
            projectName: "Repo",
            machineName: "Mac One",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: env1,
            status: .working
        )
        let row = ThreadListRowModel(
            thread: workingThread,
            lifecycle: ThreadListLifecycle(),
            variant: .card,
            snoozed: false,
            pinned: false,
            canMoveUp: false,
            canMoveDown: false
        )
        let vm = ThreadsViewModel()
        let archiveCountBefore = bridge.recordedRPCs.filter { $0.method == "archive_thread" }.count
        await vm.perform(.archive, on: row, client: client, destinations: ThreadsTabDestinations(openMachines: {}), refresh: {})
        let archiveCountAfter = bridge.recordedRPCs.filter { $0.method == "archive_thread" }.count
        XCTAssertEqual(archiveCountAfter, archiveCountBefore, "Working thread archive must be blocked before RPC")
        XCTAssertNotNil(vm.alert, "Working thread archive must surface an alert")
    }

    // MARK: - Deliverable 2: iOS-Perf-B (21-Host Transport & RPC Shaping)

    func testFastRFC3339ParserMatchesAllWireFormats() {
        // UTC without fractional seconds
        XCTAssertEqual(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-20T10:00:00Z"), 1_797_760_800_000)
        // Fractional seconds (1, 3, 6, 9 digits)
        XCTAssertEqual(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-20T10:00:00.5Z"), 1_797_760_800_500)
        XCTAssertEqual(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-20T10:00:00.123Z"), 1_797_760_800_123)
        XCTAssertEqual(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-20T10:00:00.123456Z"), 1_797_760_800_123)
        XCTAssertEqual(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-20T10:00:00.123456789Z"), 1_797_760_800_123)
        // Positive and negative numeric offsets
        XCTAssertEqual(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-20T19:00:00+09:00"), 1_797_760_800_000)
        XCTAssertEqual(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-20T03:00:00-07:00"), 1_797_760_800_000)
        XCTAssertEqual(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-20T15:30:00+05:30"), 1_797_760_800_000)
        // Leap year valid vs invalid
        XCTAssertNotNil(LiveGoatCoreClientFrames.parseRFC3339Ms("2024-02-29T12:00:00Z"))
        XCTAssertNil(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-02-29T12:00:00Z"))
        // Trailing garbage rejected
        XCTAssertNil(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-20T10:00:00Zjunk"))
        XCTAssertNil(LiveGoatCoreClientFrames.parseRFC3339Ms("not-a-date"))
    }

    func testRefreshBotsAsyncCappedAt3AndCooldown10sAcross21Hosts() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 21)
        // Build 11 P1-1: Connecting 21 remote Pen hosts must NEVER spam LocalUiOnly `list_bots {}`.
        bridge.rpcResponder = nil
        let connectedChanges: [NativeClientChange] = envIDs.enumerated().map { idx, envID in
            .socketStateChanged(environmentID: envID, socketID: "sock-21-\(idx)", state: "connected", detail: nil)
        }
        bridge.triggerWake(with: NativeChangeBatch(changes: connectedChanges, hasMore: false))
        await client.waitForDrainIdle()
        for _ in 0..<20 { await Task.yield() }

        let localListBots = bridge.recordedRPCs.filter { $0.method == "list_bots" && !$0.paramsJSON.contains("\"machine\"") }
        XCTAssertEqual(
            localListBots.count,
            0,
            "Connecting 21 hosts must send 0 LocalUiOnly list_bots {} RPCs (got \(localListBots.count))"
        )

        // Triggering loadWorkspaceSnapshot across 21 hosts must also send 0 LocalUiOnly list_bots {} RPCs.
        _ = try await client.loadWorkspaceSnapshot()
        let localAfterSnapshot = bridge.recordedRPCs.filter { $0.method == "list_bots" && !$0.paramsJSON.contains("\"machine\"") }
        XCTAssertEqual(localAfterSnapshot.count, 0, "loadWorkspaceSnapshot must not send LocalUiOnly list_bots {}")

        // Advertising a remote Pool Hub hydrates via a single Pen-safe `list_bots { machine }` RPC and caches revision.
        bridge.rpcResponder = { method, params in
            if method == "list_bots", params.contains("\"machine\"") {
                return (true, #"{"bots":[{"botId":"hub-bot-21","name":"Hub Bot","role":"main"}]}"#, nil)
            }
            return (true, "{}", nil)
        }
        bridge.emitInboundFrame(
            environmentID: envIDs[0],
            socketID: "sock-21-0",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "host_status",
                "poolOwner": ["v": 1, "phase": "ready", "nodeId": "hub-21", "generation": 1, "rosterRevision": 1],
                "poolMain": ["nodeId": "hub-21", "botId": "hub-bot-21"],
            ])
        )
        let snap1 = try await client.loadWorkspaceSnapshot()
        XCTAssertTrue(snap1.bots.contains(where: { $0.id == "hub-bot-21" }))
        let remoteAfterFirst = bridge.recordedRPCs.filter { $0.method == "list_bots" && $0.paramsJSON.contains("\"machine\"") }.count
        XCTAssertEqual(remoteAfterFirst, 1, "Remote Pool Hub revision should fetch once")
        _ = try await client.loadWorkspaceSnapshot()
        let remoteAfterSecond = bridge.recordedRPCs.filter { $0.method == "list_bots" && $0.paramsJSON.contains("\"machine\"") }.count
        XCTAssertEqual(remoteAfterSecond, 1, "Cached remote Pool Hub revision must suppress duplicate list_bots RPC")
    }

    func testGlobalSingleFlightReadRPCDedupAndPerWaiterCancellation() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 1)
        let env1 = envIDs[0]
        _ = try await client.loadWorkspaceSnapshot()
        Self.connectEnv(env1, label: "Mac One", bridge: bridge)
        // Clear connect list_bots before testing single-flight
        bridge.rpcResponder = nil

        let params = LiveGoatCoreClientProjections.encodeJSON(["refresh": false])
        let tasks = (0..<10).map { _ in
            Task {
                try await client.performCanonicalRPC(
                    environmentID: env1,
                    method: "query_usage",
                    paramsJSON: params
                )
            }
        }
        // Wait until every caller has joined the shared request. One that starts after the response would send its own.
        func waiterCount() -> Int { client.lock.withLock { client.inFlightReadRPCs.values.reduce(0) { $0 + $1.waiters.count } } }
        await waitUntilPolled("10 callers joining one request") { waiterCount() == 10 }
        let sentCount = bridge.recordedRPCs.filter { $0.method == "query_usage" }.count
        XCTAssertEqual(sentCount, 1, "10 concurrent identical read RPCs must coalesce into 1 wire request")

        // Cancel 1 waiter; remaining 9 must still receive the response cleanly!
        tasks[0].cancel()
        await waitUntilPolled("the cancelled caller leaving") { waiterCount() == 9 }

        let reqIdx = try XCTUnwrap(bridge.recordedRPCs.lastIndex(where: { $0.method == "query_usage" }))
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.rpcResponseReceived(
                environmentID: env1,
                requestID: "req-\(reqIdx + 1)",
                ok: true,
                resultJSON: #"{"usageLedger":{"all":{"totals":{"totalTokens":42}}}}"#,
                errorCode: nil,
                errorMessage: nil
            )],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        var succeeded = 0
        for idx in 1..<tasks.count {
            let res = try await tasks[idx].value
            XCTAssertTrue(res?.contains("42") == true)
            succeeded += 1
        }
        XCTAssertEqual(succeeded, 9)

        // Write RPCs (`archive_thread`) must NEVER be deduplicated
        let write1 = Task {
            try await client.performCanonicalRPC(environmentID: env1, method: "archive_thread", paramsJSON: #"{"threadId":"t1","archived":true}"#)
        }
        let write2 = Task {
            try await client.performCanonicalRPC(environmentID: env1, method: "archive_thread", paramsJSON: #"{"threadId":"t1","archived":true}"#)
        }
        await waitUntilPolled("both writes") { bridge.recordedRPCs.filter { $0.method == "archive_thread" }.count == 2 }
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "archive_thread" }.count, 2, "Write RPCs must never coalesce")
        write1.cancel()
        write2.cancel()
    }

    func testReconnectStaggerDoesNotDialAll21HostsSynchronously() async throws {
        let (client, bridge, _) = try Self.makePairedClient(machineCount: 21)
        client.handleSceneDidBecomeActive()
        await client.waitForDrainIdle()
        // Immediate wave must be bounded (<= 4) rather than dialing all 21 synchronously
        let immediateCount = bridge.openedSockets.count
        XCTAssertGreaterThan(immediateCount, 0)
        XCTAssertLessThanOrEqual(
            immediateCount,
            4,
            "Foreground reconnect across 21 offline hosts must stagger instead of dialing all 21 at once (got \(immediateCount))"
        )
        client.stopReconnectAndNetworkMonitoring()
    }

    @MainActor
    func testUsageReusesCachedLedgerAcrossRangeSwitches() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 2)
        _ = try await client.loadWorkspaceSnapshot()
        // Only the home machine dials on load (two-socket governor); connecting another one is an explicit user action.
        _ = try await client.reconnectMachine(id: envIDs[1])
        for envID in envIDs {
            Self.connectEnv(envID, label: "Host \(envID)", bridge: bridge)
        }
        let usageJSON = LiveGoatCoreClientProjections.encodeJSON([
            "usageLedger": [
                "today": ["totals": ["totalTokens": 100], "byDay": [["day": "2026-12-20", "aggregate": ["totalTokens": 100]]]],
                "week7d": ["totals": ["totalTokens": 700], "byDay": [["day": "2026-12-20", "aggregate": ["totalTokens": 700]]]],
                "month30d": ["totals": ["totalTokens": 3000], "byDay": [["day": "2026-12-20", "aggregate": ["totalTokens": 3000]]]],
                "quarter90d": ["totals": ["totalTokens": 9000], "byDay": [["day": "2026-12-20", "aggregate": ["totalTokens": 9000]]]],
                "all": ["totals": ["totalTokens": 12000], "byDay": [["day": "2026-12-20", "aggregate": ["totalTokens": 12000]]]],
            ],
        ])
        bridge.rpcResponder = { method, _ in
            if method == "query_usage" {
                return (true, usageJSON, nil)
            }
            return (true, "{}", nil)
        }

        let service = ClientUsageService(client: client)
        let fixedNow = Date(timeIntervalSince1970: 1_797_760_800)
        let vm = UsageViewModel(service: service, clock: { fixedNow })
        await vm.loadIfNeeded()
        let initialCalls = bridge.recordedRPCs.filter { $0.method == "query_usage" }.count
        XCTAssertEqual(initialCalls, 2)

        // Switching ranges across 30D -> All -> 1D must reuse cached ledger with 0 additional RPCs
        await vm.selectRange(.thirtyDays)?.value
        await vm.selectRange(.all)?.value
        await vm.selectRange(.oneDay)?.value
        let afterSwitches = bridge.recordedRPCs.filter { $0.method == "query_usage" }.count
        XCTAssertEqual(afterSwitches, initialCalls, "Switching usage ranges must reuse cached ledger without re-running query_usage RPCs")

        // Explicit refresh must force fresh RPCs
        await vm.refresh()
        let afterRefresh = bridge.recordedRPCs.filter { $0.method == "query_usage" }.count
        XCTAssertEqual(afterRefresh, initialCalls + 2, "Explicit Usage refresh must re-query hosts")
    }

    @MainActor
    func testDecisionHistoryBoundedConcurrencyAndToggleCache() async throws {
        final class FakeDecisionHistoryService: DecisionHistoryService, @unchecked Sendable {
            private let lock = NSLock()
            private var inFlight = 0
            private var peakInFlight = 0
            private var callCount = 0
            let envCount: Int
            init(envCount: Int) { self.envCount = envCount }
            var peak: Int { lock.withLock { peakInFlight } }
            var calls: Int { lock.withLock { callCount } }

            func loadTargets() async -> DecisionHistoryTargets {
                let envs = (1...envCount).map { DecisionHistoryEnvironment(id: "env-\($0)", label: "Host \($0)") }
                return DecisionHistoryTargets(hasPairedMachines: true, environments: envs)
            }
            func loadDecisions(environmentID: String, includeClosed: Bool, limit: Int) async throws -> DecisionHistoryPage {
                lock.withLock {
                    inFlight += 1
                    peakInFlight = max(peakInFlight, inFlight)
                    callCount += 1
                }
                await Task.yield()
                await Task.yield()
                lock.withLock { inFlight -= 1 }
                return DecisionHistoryPage(items: [])
            }
        }

        let service = FakeDecisionHistoryService(envCount: 10)
        let vm = DecisionHistoryViewModel(service: service)
        await vm.load()
        XCTAssertLessThanOrEqual(service.peak, 4, "DecisionHistoryViewModel must bound concurrent host fan-out to <= 4")
        XCTAssertEqual(service.calls, 10)

        await vm.toggleIncludeClosed()
        XCTAssertEqual(service.calls, 20)
        // Toggling back to open within TTL must hit cache with 0 RPCs
        await vm.toggleIncludeClosed()
        XCTAssertEqual(service.calls, 20, "Toggling includeClosed back to cached state must reuse cache with 0 RPCs")
        // Explicit refresh bypasses cache
        await vm.refresh(environmentID: "env-1")
        XCTAssertEqual(service.calls, 21)
    }

    // MARK: - Deliverable 3: iOS-Perf-C (Workspace & 1,000+ Threads)

    @MainActor
    func testWorkspaceDetailViewModelLRUCap10() async throws {
        let (client, _, _) = try Self.makePairedClient(machineCount: 1)
        let workspace = WorkspaceViewModel(client: client)
        let first = workspace.detailViewModel(for: "thr-1", machineID: "env-w2c-1")
        for idx in 2...15 {
            _ = workspace.detailViewModel(for: "thr-\(idx)", machineID: "env-w2c-1")
        }
        // thr-1 (oldest, unmounted) must have been evicted by the LRU cap of 10
        XCTAssertNil(
            workspace.existingDetailViewModel(for: "thr-1", machineID: "env-w2c-1"),
            "LRU cap (10) must evict oldest inactive detailViewModel"
        )
        XCTAssertNotNil(
            workspace.existingDetailViewModel(for: "thr-15", machineID: "env-w2c-1"),
            "Most recently accessed detailViewModel must remain cached"
        )
        _ = first
    }

    @MainActor
    func testThreadsLifecycleTokenThrottledAnd60sPerThreadPRTTL() async throws {
        var currentNow = Date(timeIntervalSince1970: 1_797_760_800)
        let vm = ThreadsViewModel(now: { currentNow })
        vm.setTabActive(true)
        let before = vm.liveLifecycleToken
        // 50 rapid workspace ticks while active must be throttled, not bump 50 times!
        for _ in 0..<50 {
            vm.noteLiveWorkspaceSignal()
        }
        let delta = vm.liveLifecycleToken - before
        XCTAssertLessThanOrEqual(delta, 1, "Active-tab liveLifecycleToken must be throttled (bumped \(delta) times for 50 ticks)")

        // 60s per-thread TTL for loadLinkedPullRequests (even across unrelated sheet/navigation dismissal)
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 1)
        let env1 = envIDs[0]
        _ = try await client.loadWorkspaceSnapshot()
        Self.connectEnv(env1, label: "Host 1", bridge: bridge)
        bridge.rpcResponder = { method, _ in
            if method == "thread_pull_request" {
                return (true, #"{"pullRequests":[]}"#, nil)
            }
            return (true, "{}", nil)
        }
        let thread = ThreadSummary(
            id: "\(env1)::thr-pr-ttl",
            title: "PR TTL Thread",
            projectName: "Repo",
            machineName: "Host 1",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: env1,
            status: .ready,
            updatedAt: currentNow
        )

        await vm.loadLinkedPullRequests(threads: [thread], client: client)
        let callsAfterFirst = bridge.recordedRPCs.filter { $0.method == "thread_pull_request" }.count
        XCTAssertEqual(callsAfterFirst, 1)

        // Closing an unrelated sheet bumps rowDataToken, but within 60s TTL must NOT re-fire all 24 PR RPCs
        vm.noteNavigation(presentations: 1, pathDepth: 0)
        vm.noteNavigation(presentations: 0, pathDepth: 0)
        currentNow = currentNow.addingTimeInterval(30)
        await vm.loadLinkedPullRequests(threads: [thread], client: client)
        let callsAt30s = bridge.recordedRPCs.filter { $0.method == "thread_pull_request" }.count
        XCTAssertEqual(callsAt30s, callsAfterFirst, "Within 60s TTL, loadLinkedPullRequests must not re-fetch")

        // Past 60s TTL, thread becomes eligible for refresh
        currentNow = currentNow.addingTimeInterval(31)
        await vm.loadLinkedPullRequests(threads: [thread], client: client)
        let callsAt61s = bridge.recordedRPCs.filter { $0.method == "thread_pull_request" }.count
        XCTAssertEqual(callsAt61s, callsAfterFirst + 1, "After 60s TTL, loadLinkedPullRequests must re-fetch")
    }

    func testPhoneAlertFrameValidationDedupPrivacyAndCollapseIDs() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 1)
        let env1 = envIDs[0]
        _ = try await client.loadWorkspaceSnapshot()
        Self.connectEnv(env1, label: "Mac One", capabilities: ["phone_alerts/1"], bridge: bridge)
        let sock = Self.socketID(for: env1, bridge: bridge)
        XCTAssertTrue(client.frames.supportsPhoneAlerts(for: env1))

        // Seed thread title for full-privacy test
        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-alert-1",
                    "title": "Deploy Production Cluster Verification",
                    "status": "idle",
                    "updatedAt": "2026-12-20T10:00:00Z",
                ],
            ])
        )

        let delivered = LockedBox<[PhoneAlertNotificationPayload]>([])
        client.onPhoneAlertDeliveredForTesting = { payload in
            delivered.mutate { $0.append(payload) }
        }
        client.phoneAlertAppActiveOverrideForTesting = false

        // Invalid frame (empty eventId) must be rejected
        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_alert",
                "eventId": "   ",
                "kind": "turn_completed",
                "threadId": "thr-alert-1",
                "viaPush": false,
            ])
        )
        XCTAssertTrue(delivered.value.isEmpty, "Invalid phone_alert with blank eventId must be dropped")

        // Until the saved choice arrives the client must hide thread title & preview
        let alertFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_alert",
            "eventId": "evt-1",
            "kind": "turn_completed",
            "threadId": "thr-alert-1",
            "preview": "## **Secret** [link](https://example.com) output",
            "viaPush": false,
        ])
        bridge.emitInboundFrame(environmentID: env1, socketID: sock, rawJSON: alertFrame)
        XCTAssertEqual(delivered.value.count, 1)
        let safePayload = try XCTUnwrap(delivered.value.first)
        XCTAssertEqual(safePayload.title, "GOAT")
        XCTAssertFalse(safePayload.body.contains("Secret"), "safeGeneric must never leak preview text")
        XCTAssertTrue(safePayload.identifier.hasSuffix("/thr:thr-alert-1"))
        XCTAssertEqual(safePayload.userInfo["threadId"] as? String, "thr-alert-1")
        XCTAssertEqual(safePayload.userInfo["environmentId"] as? String, env1)

        // Duplicate eventId must be dropped by claimAlertEvent
        bridge.emitInboundFrame(environmentID: env1, socketID: sock, rawJSON: alertFrame)
        XCTAssertEqual(delivered.value.count, 1, "Duplicate phone_alert eventId must be deduplicated")

        // The full text is the computer's own words, unchanged, under the conversation's name
        client.lock.withLock { client.notificationPrivacy = .fullPreview }
        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_alert",
                "eventId": "evt-2",
                "kind": "bot_reply",
                "threadId": "thr-alert-1",
                "botId": "bot-main",
                "preview": "Kept ~/old_build and a_b*c",
                "viaPush": false,
            ])
        )
        XCTAssertEqual(delivered.value.count, 2)
        let fullPayload = try XCTUnwrap(delivered.value.last)
        XCTAssertTrue(fullPayload.identifier.hasSuffix("/bot:bot-main/thr:thr-alert-1"))
        XCTAssertEqual(fullPayload.body, "Kept ~/old_build and a_b*c")
        XCTAssertEqual(fullPayload.title, "Deploy Production Cluster Verification")
        XCTAssertEqual(fullPayload.userInfo["botId"] as? String, "bot-main")

        // Foreground appActive == true suppresses banner
        client.phoneAlertAppActiveOverrideForTesting = true
        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_alert",
                "eventId": "evt-3",
                "kind": "needs_you",
                "threadId": "thr-alert-1",
                "viaPush": false,
            ])
        )
        XCTAssertEqual(delivered.value.count, 2, "Foreground app must suppress local phone_alert banner")

        // S9: the computer has a relay, but this phone never registered with it, so the alert is shown here.
        client.phoneAlertAppActiveOverrideForTesting = false
        func alert(_ id: String, viaPush: Bool) -> String {
            LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_alert", "eventId": id, "kind": "turn_completed", "threadId": "thr-alert-1", "preview": "Done and tested", "viaPush": viaPush,
            ])
        }
        let target = HostPushTarget(baseURL: "https://relay.example.test", accountID: "acct", entitlement: "")
        client.presenceAndPush.recordPushTarget(target, for: env1)
        bridge.emitInboundFrame(environmentID: env1, socketID: sock, rawJSON: alert("evt-4", viaPush: true))
        XCTAssertEqual(delivered.value.count, 3, "a relay on the computer is not a push to this phone")

        // S8: once registered the push brings it; when the push failed, the copy with the same id still comes through, once.
        client.presenceAndPush.markRegistered(
            accountKey: LivePresenceAndPushState.accountKey(for: target), fingerprint: "f", environmentIDs: [env1],
            target: target, deviceID: "dev", phoneKeyRef: "", noiseKeyB64: ""
        )
        bridge.emitInboundFrame(environmentID: env1, socketID: sock, rawJSON: alert("evt-5", viaPush: true))
        XCTAssertEqual(delivered.value.count, 3)
        bridge.emitInboundFrame(environmentID: env1, socketID: sock, rawJSON: alert("evt-5", viaPush: false))
        XCTAssertEqual(delivered.value.count, 4)
        bridge.emitInboundFrame(environmentID: env1, socketID: sock, rawJSON: alert("evt-5", viaPush: false))
        XCTAssertEqual(delivered.value.count, 4)
    }

    func testInboundFrameSingleJSONParseOutsideLock() throws {
        let frames = LiveGoatCoreClientFrames()
        frames.resetPerfCounters()
        let rawCard = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_changed",
            "card": [
                "id": "thr-preparsed",
                "title": "Pre-parsed Frame",
                "status": "idle",
                "updatedAt": "2026-12-20T10:00:00Z",
            ],
        ])
        let preParsed = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rawCard))
        // Pre-parsed dispatch must perform 0 fallback JSON parses inside LiveGoatCoreClientFrames
        frames.handleInboundFrame(
            environmentID: "env-1",
            socketID: "sock-1",
            rawJSON: rawCard,
            preParsedRoot: preParsed,
            machineNameLookup: { $0 }
        )
        XCTAssertEqual(frames.perfFallbackJSONParseCount, 0, "Pre-parsed inbound frame must not re-parse JSON")
        XCTAssertEqual(frames.liveThreads().count, 1)

        // Verify pre-parsed root overload on UniFFINativeClientBridge works without raw JSON re-parsing
        let errRoot: [String: Any] = [
            "type": "command_result",
            "reqId": "req-9",
            "ok": false,
            "error": ["reason": "unknown_outcome", "message": "Timed out"],
        ]
        let extracted = UniFFINativeClientBridge.extractRpcErrorDetail(from: errRoot)
        XCTAssertEqual(extracted?.reason, "unknown_outcome")
        XCTAssertEqual(extracted?.message, "Timed out")
    }

    @MainActor
    func testWorkspaceDomainSlicingAndEvictInactiveDetails() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 1)
        let env1 = envIDs[0]
        _ = try await client.loadWorkspaceSnapshot()
        Self.connectEnv(env1, label: "Mac One", bridge: bridge)
        let sock = Self.socketID(for: env1, bridge: bridge)

        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-slice-1",
                    "title": "Slice Thread",
                    "latestAnswerExcerpt": "First chunk",
                    "status": "running",
                    "updatedAt": "2026-12-20T10:00:00Z",
                ],
            ])
        )
        let workspace = WorkspaceViewModel(client: client)
        await workspace.refresh()

        let machinesInvalidated = LockedBox(false)
        let inboxInvalidated = LockedBox(false)
        let threadsInvalidated = LockedBox(false)

        withObservationTracking {
            _ = workspace.machines
        } onChange: {
            machinesInvalidated.value = true
        }
        withObservationTracking {
            _ = workspace.inboxItems
            _ = workspace.needsYouCount
        } onChange: {
            inboxInvalidated.value = true
        }
        withObservationTracking {
            _ = workspace.threads
        } onChange: {
            threadsInvalidated.value = true
        }

        // Streaming tick changes only thread previewText — must invalidate ONLY `threads`, NOT `machines` or `inboxItems`!
        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-slice-1",
                    "title": "Slice Thread",
                    "latestAnswerExcerpt": "Second streaming chunk",
                    "status": "running",
                    "updatedAt": "2026-12-20T10:00:01Z",
                ],
            ])
        )
        await workspace.refresh()

        XCTAssertTrue(threadsInvalidated.value, "threads domain must invalidate when thread preview changes")
        XCTAssertFalse(machinesInvalidated.value, "machines domain must NOT invalidate on thread-only streaming tick")
        XCTAssertFalse(inboxInvalidated.value, "inboxItems/needsYouCount domain must NOT invalidate on thread-only streaming tick")

        // Verify evictInactiveDetails protects mounted navigator route while evicting unmounted cached VMs
        let mountedRef = GoatThreadRef(environmentId: env1, threadId: "thr-mounted")
        workspace.navigator.path = [.thread(.existing(mountedRef))]
        _ = workspace.detailViewModel(for: "thr-mounted", machineID: env1)
        _ = workspace.detailViewModel(for: "thr-idle-1", machineID: env1)
        _ = workspace.detailViewModel(for: "thr-idle-2", machineID: env1)

        let evicted = workspace.evictInactiveDetails()
        XCTAssertEqual(evicted, 2, "evictInactiveDetails must evict all unmounted inactive detail VMs")
        XCTAssertNotNil(workspace.existingDetailViewModel(for: "thr-mounted", machineID: env1), "Mounted route VM must be protected")
        XCTAssertNil(workspace.existingDetailViewModel(for: "thr-idle-1", machineID: env1))
    }

    @MainActor
    func testHotShellColdStartHydratesCachedMachinesThreadsAndBotsBeforeSocketsConnect() async throws {
        let tempURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("wave2c-hot-shell-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: tempURL) }

        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain)
        let bridge1 = FakeNativeClientBridge()
        let phoneIdentity = try bridge1.newPhoneIdentity()
        let env1 = "env-hot-mac"
        let keyRef = "goat.native.phone.identity.\(env1)"
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: keyRef,
            valueData: Data(phoneIdentity.noiseKeyB64.utf8),
            accessGroup: nil,
            accessibility: .whenUnlockedThisDeviceOnly
        ))
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: env1,
                nodeID: "node-hot-mac",
                displayName: "jun's MacBook Pro",
                remoteNoisePubB64: "remote-pub",
                relays: ["https://relay.goat.test"],
                direct: [],
                hostAddress: "https://relay.goat.test",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue,
                phoneKeyRef: keyRef
            ),
        ])

        // Session 1: live connected session populates cards + bots and persists hot-shell snapshot to disk.
        let diskStore1 = NativeHotShellSnapshotStore(fileURL: tempURL)
        let client1 = LiveGoatCoreClient(
            bridge: bridge1,
            identity: .dev,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: diskStore1
        )
        bridge1.rpcResponder = { method, _ in
            if method == "list_bots" {
                return (true, #"{"bots":[{"botId":"bot-chief","name":"Chief Bot","purpose":"Ops","sessionThreadId":"thr-bot-1"}]}"#, nil)
            }
            return (true, "{}", nil)
        }
        _ = try await client1.loadWorkspaceSnapshot()
        Self.connectEnv(env1, nodeID: "node-hot-mac", label: "jun's MacBook Pro", bridge: bridge1)
        let sock1 = Self.socketID(for: env1, nodeID: "node-hot-mac", bridge: bridge1)
        bridge1.emitInboundFrame(
            environmentID: env1,
            socketID: sock1,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-cached-1",
                    "title": "Cached Build 5 Thread",
                    "latestAnswerExcerpt": "Ready to ship",
                    "status": "idle",
                    "pinnedAt": "2026-12-20T09:00:00Z",
                    "updatedAt": "2026-12-20T10:00:00Z",
                ],
            ])
        )
        bridge1.emitInboundFrame(
            environmentID: env1,
            socketID: sock1,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "bot_changed",
                "bot": [
                    "botId": "bot-chief",
                    "name": "Chief Bot",
                    "purpose": "Ops",
                    "sessionThreadId": "thr-bot-1",
                ],
            ])
        )
        bridge1.emitInboundFrame(
            environmentID: env1,
            socketID: sock1,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "cards_caught_up",
                "subId": "sub-cards-hot",
            ])
        )
        let liveSnap = try await client1.loadWorkspaceSnapshot()
        XCTAssertEqual(liveSnap.threads.count, 1)
        XCTAssertEqual(liveSnap.bots.map(\.id), ["bot-chief"])
        // Force synchronous flush for deterministic read-back in Session 2
        diskStore1.writeSync(NativeHotShellSnapshot.build(from: liveSnap))

        // Session 2 (COLD LAUNCH, 0/1 sockets connected): brand-new bridge + client + WorkspaceViewModel!
        let bridge2 = FakeNativeClientBridge()
        let diskStore2 = NativeHotShellSnapshotStore(fileURL: tempURL)
        let client2 = LiveGoatCoreClient(
            bridge: bridge2,
            identity: .dev,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: diskStore2
        )
        let workspace2 = WorkspaceViewModel(client: client2)
        // Frame 0 (BEFORE refresh / BEFORE any socket connects): cached machines, threads, and bots MUST be hydrated!
        XCTAssertEqual(workspace2.loadPhase, .loaded, "Cold launch must immediately hydrate hot-shell snapshot before sockets connect")
        XCTAssertEqual(workspace2.machines.count, 1)
        XCTAssertEqual(workspace2.threads.map(\.title), ["Cached Build 5 Thread"])
        XCTAssertEqual(workspace2.bots.map(\.id), ["bot-chief"])

        // Pager searchThreads while 0 sockets are connected also returns cached threads (never blank!)
        let coldPage = try await client2.searchThreads(query: ThreadSearchQuery(query: "", limit: 20))
        XCTAssertEqual(coldPage.items.map(\.title), ["Cached Build 5 Thread"])
    }

    @MainActor
    func testPullRequestListAndSettingsScheduledTasksBoundedParallelAndCached() async throws {
        // 1. SettingsScheduledTasksModel bounded concurrency (<= 4) & connectionChanged coalescing
        let inFlight = LockedBox(0)
        let peak = LockedBox(0)
        let calls = LockedBox(0)
        let targets = (1...10).map { SettingsScheduledTasksTarget(id: "env-\($0)", label: "Host \($0)") }
        let model = SettingsScheduledTasksModel(
            targets: targets,
            hasAvailableTargets: true,
            load: { _ in
                inFlight.mutate {
                    $0 += 1
                    peak.value = max(peak.value, $0)
                }
                calls.mutate { $0 += 1 }
                await Task.yield()
                await Task.yield()
                inFlight.mutate { $0 -= 1 }
                return GoatScheduledTasksResult(tasks: [], timeZone: "UTC", canToggle: true, canRunNow: true, mobileRoutineCrud: true, canWrite: true)
            },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )
        await model.refreshAll(targets)
        XCTAssertLessThanOrEqual(peak.value, 4, "SettingsScheduledTasksModel must bound concurrent fan-out to <= 4")
        XCTAssertEqual(calls.value, 10)

        let machines = targets.map { SettingsMachineRecord(id: $0.id, label: $0.label, status: .online) }
        await model.syncConnectionStates(machines)
        let afterSync = calls.value
        XCTAssertEqual(afterSync, 20)
        // Rapid workspace-change connectionChanged bursts with unchanged online set must be coalesced within TTL
        model.connectionChanged(machines)
        model.connectionChanged(machines)
        for _ in 0..<20 { await Task.yield() }
        XCTAssertEqual(calls.value, afterSync, "Unchanged online set connectionChanged bursts must coalesce within cooldown")

        // 2. PullRequest list short-TTL cache hit + refresh bypass
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 1)
        let env1 = envIDs[0]
        _ = try await client.loadWorkspaceSnapshot()
        Self.connectEnv(env1, label: "PR Mac", bridge: bridge)
        let sock = Self.socketID(for: env1, bridge: bridge)
        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "projects",
                "projects": [[
                    "id": "proj-1",
                    "title": "GOAT",
                    "workspaceRoot": "/srv/goat",
                    "isGitRepository": true,
                ]],
            ])
        )
        bridge.rpcResponder = { method, _ in
            if method == "pull_request_list" {
                return (true, #"{"pullRequests":[]}"#, nil)
            }
            return (true, "{}", nil)
        }
        let req = PullRequestListRequest(environmentId: env1, controls: PullRequestListControls(), query: "", cursor: nil, limit: 20, refresh: false)
        _ = try await client.loadPullRequestList(request: req)
        let firstPRCalls = bridge.recordedRPCs.filter { $0.method == "pull_request_list" }.count
        XCTAssertEqual(firstPRCalls, 1)
        _ = try await client.loadPullRequestList(request: req)
        XCTAssertEqual(
            bridge.recordedRPCs.filter { $0.method == "pull_request_list" }.count,
            firstPRCalls,
            "Identical repeat loadPullRequestList within TTL must reuse cache"
        )
        let refreshReq = PullRequestListRequest(environmentId: env1, controls: PullRequestListControls(), query: "", cursor: nil, limit: 20, refresh: true)
        _ = try await client.loadPullRequestList(request: refreshReq)
        XCTAssertEqual(
            bridge.recordedRPCs.filter { $0.method == "pull_request_list" }.count,
            firstPRCalls + 1,
            "refresh: true must bypass PR list cache"
        )
    }

    // MARK: - C-Gate Round 1 Regression Tests (P0-1..P0-2, P1-1..P1-5, P2-1)

    func testCGateP0BotHydrationSignalNeverLeaksAndDeduplicatesQueuedConnectItems() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 5)
        // Leave `bridge.rpcResponder = nil` so remote Pool Hub list_bots stays pending until resolved via `triggerWake`.
        bridge.rpcResponder = nil
        _ = try await client.loadWorkspaceSnapshot()
        for (i, envID) in envIDs.enumerated() {
            Self.connectEnv(envID, label: "Host \(i + 1)", bridge: bridge)
        }
        // Build 11 P1-1: connect must NEVER send LocalUiOnly `list_bots {}`.
        XCTAssertEqual(
            bridge.recordedRPCs.filter { $0.method == "list_bots" }.count,
            0,
            "Connecting 5 hosts without remote Pool Hub must send 0 LocalUiOnly list_bots {} RPCs"
        )

        // Without any remote Pool Hub bots to fetch, enqueueBotHydration returns false so callers never wait on an orphaned signal.
        let sigNone = LiveGoatCoreClient.SingleShotSignal()
        XCTAssertFalse(client.enqueueBotHydration(envIDs: envIDs, fromConnect: false, completionSignal: sigNone))

        // Record a remote Pool Hub so enqueueBotHydration schedules one Pen-safe `list_bots { machine }` RPC. This goes
        // to the catalog directly because a `host_status` frame starts the hydration by itself (checked below).
        let env1 = envIDs[0]
        func poolStatus(rosterRevision: Int) -> [String: Any] {
            [
                "type": "host_status",
                "poolOwner": ["v": 1, "phase": "ready", "nodeId": "hub-remote-dedup", "generation": 1, "rosterRevision": rosterRevision],
                "poolMain": ["nodeId": "hub-remote-dedup", "botId": "bot-hub-dedup"],
            ]
        }
        XCTAssertTrue(client.frames.catalog.updatePoolOwner(from: poolStatus(rosterRevision: 1), environmentID: env1))

        let sig1 = LiveGoatCoreClient.SingleShotSignal()
        let started = client.enqueueBotHydration(envIDs: [env1], fromConnect: false, completionSignal: sig1)
        XCTAssertTrue(started, "Pending remote Pool Hub revision must start background hydration with completion signal")

        // A second overlapping enqueue while in-flight must return false (never leaving an orphaned SingleShotSignal).
        let sigDup = LiveGoatCoreClient.SingleShotSignal()
        let rejected = client.enqueueBotHydration(envIDs: [env1], fromConnect: false, completionSignal: sigDup)
        XCTAssertFalse(rejected, "In-flight remote Pool Hub hydration must reject duplicate enqueue without leaking signal")

        // Wait for the single remote Pool Hub `list_bots { machine }` RPC to hit the wire, then resolve it.
        let sig1Wait = Task { await sig1.wait() }
        await waitUntilPolled("the Pool Hub list_bots request") {
            bridge.recordedRPCs.contains(where: { $0.method == "list_bots" })
        }
        let remoteIdx = try XCTUnwrap(bridge.recordedRPCs.firstIndex(where: { $0.method == "list_bots" }))
        XCTAssertTrue(bridge.recordedRPCs[remoteIdx].paramsJSON.contains("\"machine\""))
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.rpcResponseReceived(
                environmentID: bridge.recordedRPCs[remoteIdx].environmentID,
                requestID: "req-\(remoteIdx + 1)",
                ok: true,
                resultJSON: #"{"bots":[{"botId":"bot-hub-dedup","name":"Hub Bot","role":"main"}]}"#,
                errorCode: nil,
                errorMessage: nil
            )],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        await sig1Wait.value
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "list_bots" }.count, 1)

        // A newer roster in a `host_status` frame starts exactly one more hydration without any caller asking.
        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: Self.socketID(for: env1, bridge: bridge),
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(poolStatus(rosterRevision: 2))
        )
        await waitUntilPolled("hydration for the new roster") {
            bridge.recordedRPCs.filter { $0.method == "list_bots" }.count == 2
        }
        XCTAssertFalse(client.enqueueBotHydration(envIDs: [env1], fromConnect: false))
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "list_bots" }.count, 2)
    }

    func testCGateP0SingleFlightReadRPCErrorAndEarlyCancelSafety() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 1)
        let env1 = envIDs[0]
        _ = try await client.loadWorkspaceSnapshot()
        Self.connectEnv(env1, label: "SingleFlight Mac", bridge: bridge)

        // Subtest A: Early follower cancellation must NOT cancel the shared wire RPC while leader is waiting.
        bridge.rpcResponder = nil
        let leaderTask = Task {
            try await client.performCanonicalRPC(
                environmentID: env1,
                method: "query_usage",
                paramsJSON: #"{"range":"7d"}"#,
                clientRequestID: "sf-leader",
                timeoutMs: 5_000
            )
        }
        for _ in 0..<200 where bridge.recordedRPCs.filter({ $0.method == "query_usage" }).isEmpty {
            await Task.yield()
        }
        let followerTask = Task {
            try await client.performCanonicalRPC(
                environmentID: env1,
                method: "query_usage",
                paramsJSON: #"{"range":"7d"}"#,
                clientRequestID: "sf-follower",
                timeoutMs: 5_000
            )
        }
        for _ in 0..<50 { await Task.yield() }
        followerTask.cancel()
        do {
            _ = try await followerTask.value
            XCTFail("Cancelled follower should throw CancellationError")
        } catch is CancellationError {
            // expected
        }
        let reqIdx = try XCTUnwrap(bridge.recordedRPCs.lastIndex(where: { $0.method == "query_usage" }))
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.rpcResponseReceived(
                environmentID: env1,
                requestID: "req-\(reqIdx + 1)",
                ok: true,
                resultJSON: #"{"days":[{"date":"2026-12-20"}]}"#,
                errorCode: nil,
                errorMessage: nil
            )],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        let leaderResult = try await leaderTask.value
        XCTAssertTrue(leaderResult?.contains("2026-12-20") == true, "Leader must still receive wire response after follower cancels")
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "query_usage" }.count, 1, "Single-flight must send exactly 1 wire RPC")

        // Subtest B: Synchronous immediate response completes cleanly without dropping result.
        bridge.rpcResponder = { method, _ in
            if method == "query_usage" {
                return (true, #"{"days":[{"date":"2026-12-21"}]}"#, nil)
            }
            return (true, "{}", nil)
        }
        let fastA = try await client.performCanonicalRPC(
            environmentID: env1,
            method: "query_usage",
            paramsJSON: #"{"range":"today"}"#,
            clientRequestID: "sf-fast",
            timeoutMs: 5_000
        )
        XCTAssertTrue(fastA?.contains("2026-12-21") == true)
    }

    @MainActor
    func testCGateP1DeferredLiveClientColdStartHydratesHotShellWithoutOpeningSQLite() async throws {
        let tempURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("wave2c-deferred-hot-shell-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: tempURL) }

        let store = NativeHotShellSnapshotStore(fileURL: tempURL)
        let seedSnapshot = NativeHotShellSnapshot(
            schemaVersion: NativeHotShellSnapshot.schemaVersion,
            savedAtMs: 1_766_200_000_000,
            activeMachineID: "env-prod-1",
            machines: [
                NativeHotShellMachineSummary(
                    id: "env-prod-1",
                    name: "jun's MacBook Pro",
                    routeKind: ConnectionRouteKind.penRelay.rawValue,
                    hostAddress: "https://relay.goat.test",
                    waiting: 1,
                    running: 2
                ),
            ],
            cards: [
                NativeHotShellCardSummary(
                    id: HostScopedThreadID.format(environmentID: "env-prod-1", threadID: "thr-cold-1"),
                    environmentID: "env-prod-1",
                    threadID: "thr-cold-1",
                    projectID: "proj-1",
                    projectName: "GOAT",
                    machineName: "jun's MacBook Pro",
                    title: "Instant Production Hot Shell Thread",
                    status: "working",
                    isPinned: true,
                    isOwnedAgent: true,
                    unreadCount: 1,
                    updatedAtMs: 1_766_200_000_000,
                    preview: "Streaming from cached hot shell"
                ),
            ],
            bots: [
                NativeHotShellBotSummary(
                    id: "bot-prod-1",
                    environmentID: "env-prod-1",
                    name: "GOAT Bot",
                    roleSummary: "Chief",
                    activeThreadID: "thr-bot-1",
                    unreadCount: 0,
                    needsYou: false,
                    isOwnedAgent: true,
                    latestAnswerExcerpt: "Ready"
                ),
            ],
            inboxCounts: NativeHotShellInboxCounts(needsYou: 1, unread: 1)
        )
        store.writeSync(seedSnapshot)

        let bootstrap = GoatAppBootstrap(
            identity: .dev,
            protectedDataGate: ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: InMemoryKeychainForRealHub()
        )
        // Production path: CutoverGatedGoatCoreClient wrapping DeferredLiveGoatCoreClient
        let workspace = WorkspaceViewModel(
            client: bootstrap.coreClient,
            identity: .dev,
            cutoverGate: bootstrap.cutoverGate,
            hotShellStore: store
        )

        XCTAssertNil(bootstrap.resolvedLiveClientIfReady(), "Cold-start hot-shell hydration must NOT trigger lazy SQLite/LiveGoatCoreClient startup")
        XCTAssertEqual(workspace.loadPhase, .loaded, "Production DeferredLiveGoatCoreClient must hydrate hot-shell on Frame 0")
        XCTAssertTrue(workspace.didHydrateFromHotShell)
        XCTAssertEqual(workspace.machines.first?.status, MachineConnectionStatus.connecting, "Cold-start machines must display connecting, never offline error")
        XCTAssertEqual(workspace.threads.map(\.title), ["Instant Production Hot Shell Thread"])
        XCTAssertEqual(workspace.bots.map(\.id), ["bot-prod-1"])
    }

    func testCGateP1OpenFleetMachineSendsClosedSetMachineInterestFrame() async throws {
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 1)
        let hubEnv = envIDs[0]
        _ = try await client.loadWorkspaceSnapshot()
        Self.connectEnv(hubEnv, nodeID: "node-hub", label: "Hub Mac", bridge: bridge)
        let sock = Self.socketID(for: hubEnv, nodeID: "node-hub", bridge: bridge)
        bridge.emitInboundFrame(
            environmentID: hubEnv,
            socketID: sock,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet",
                "snapshot": [
                    "machines": [[
                        "penNodeId": "node-remote-1",
                        "status": [
                            "machine": [
                                "nodeId": "node-remote-1",
                                "name": "Remote Studio",
                            ],
                            "state": "online",
                            "enabled": true,
                        ],
                    ]],
                ],
            ])
        )
        bridge.rpcResponder = { method, _ in
            if method == "get_machine_new_thread_options" {
                return (true, #"{"projects":[{"id":"p1","title":"Repo","workspaceRoot":"/repo"}]}"#, nil)
            }
            return (true, "{}", nil)
        }

        _ = try await client.openFleetMachine(environmentId: "node-remote-1")
        let interestFrame = bridge.rawFramesSent
            .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .first { ($0["type"] as? String) == "set_machine_interest" }
        let frame = try XCTUnwrap(interestFrame, "openFleetMachine must send set_machine_interest")
        XCTAssertFalse(((frame["reqId"] as? String) ?? "").isEmpty, "set_machine_interest requires reqId")
        XCTAssertFalse(((frame["clientRequestId"] as? String) ?? "").isEmpty, "set_machine_interest requires clientRequestId")
        XCTAssertEqual(frame["level"] as? String, "focus")
        XCTAssertNil(frame["open"], "Closed set_machine_interest schema forbids extra 'open' field")
    }

    func testCGateP1PinOrderKeyMonotonic20TopPinsAndSpreadFallback() throws {
        var currentTop: String? = nil
        var generated: [String] = []
        for _ in 0..<20 {
            let next = try XCTUnwrap(
                LiveGoatCoreClient.pinOrderKeyBetween(before: nil, after: currentTop),
                "Top-pinning must never fail for valid keys"
            )
            XCTAssertTrue(LiveGoatCoreClient.isValidPinOrderKey(next), "Key '\(next)' must be valid [a-z] and not end in 'a'")
            if let prev = currentTop {
                XCTAssertLessThan(next, prev, "Each top-pin '\(next)' must sort strictly before '\(prev)'")
            }
            generated.append(next)
            currentTop = next
        }
        XCTAssertEqual(Set(generated).count, 20)

        // Corrupt/non-RN keys return nil so moveThread falls back to spread rewrite
        XCTAssertNil(LiveGoatCoreClient.pinOrderKeyBetween(before: nil, after: "00"))
        XCTAssertNil(LiveGoatCoreClient.pinOrderKeyBetween(before: "ba", after: "c"))
        XCTAssertNil(LiveGoatCoreClient.pinOrderKeyBetween(before: "m", after: "b"))

        let spread = LiveGoatCoreClient.generateSpreadPinOrderKeys(count: 6)
        XCTAssertEqual(spread.count, 6)
        for i in 0..<spread.count {
            XCTAssertTrue(LiveGoatCoreClient.isValidPinOrderKey(spread[i]))
            if i > 0 {
                XCTAssertLessThan(spread[i - 1], spread[i], "Spread keys must be strictly ascending")
            }
        }
    }

    func testCGateP1PartialHostConnectPreservesOtherCachedCardsAndNoGhostBots() async throws {
        let tempURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("wave2c-partial-connect-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: tempURL) }

        let diskStore = NativeHotShellSnapshotStore(fileURL: tempURL)
        let (client, bridge, envIDs) = try Self.makePairedClient(machineCount: 2, hotShellStore: diskStore)
        let env1 = envIDs[0]
        let env2 = envIDs[1]

        // Pre-seed disk hot-shell with cached cards & bots for BOTH machines.
        let seed = NativeHotShellSnapshot(
            schemaVersion: NativeHotShellSnapshot.schemaVersion,
            savedAtMs: 1_766_200_000_000,
            activeMachineID: env1,
            machines: [
                NativeHotShellMachineSummary(id: env1, name: "Host 1", routeKind: "penRelay", hostAddress: nil, waiting: 0, running: 1),
                NativeHotShellMachineSummary(id: env2, name: "Host 2", routeKind: "penRelay", hostAddress: nil, waiting: 0, running: 1),
            ],
            cards: [
                NativeHotShellCardSummary(
                    id: HostScopedThreadID.format(environmentID: env1, threadID: "thr-h1-old"),
                    environmentID: env1, threadID: "thr-h1-old", projectID: "p1", projectName: "P1",
                    machineName: "Host 1", title: "Host 1 Cached Thread", status: "ready",
                    isPinned: false, isOwnedAgent: true, unreadCount: 0, updatedAtMs: 1_000, preview: nil
                ),
                NativeHotShellCardSummary(
                    id: HostScopedThreadID.format(environmentID: env2, threadID: "thr-h2-cached"),
                    environmentID: env2, threadID: "thr-h2-cached", projectID: "p2", projectName: "P2",
                    machineName: "Host 2", title: "Host 2 Cached Thread", status: "working",
                    isPinned: false, isOwnedAgent: true, unreadCount: 0, updatedAtMs: 2_000, preview: nil
                ),
            ],
            bots: [
                NativeHotShellBotSummary(
                    id: "bot-h1-deleted", environmentID: env1, name: "Deleted Bot", roleSummary: "Old",
                    activeThreadID: nil, unreadCount: 0, needsYou: false, isOwnedAgent: true, latestAnswerExcerpt: nil
                ),
                NativeHotShellBotSummary(
                    id: "bot-h2-cached", environmentID: env2, name: "Host 2 Bot", roleSummary: "Active",
                    activeThreadID: nil, unreadCount: 0, needsYou: false, isOwnedAgent: true, latestAnswerExcerpt: nil
                ),
            ],
            inboxCounts: NativeHotShellInboxCounts(needsYou: 0, unread: 0)
        )
        diskStore.writeSync(seed)
        client.lock.withLock { client.cachedHotShellSnapshot = seed }

        // Keep Host 2 genuinely offline/connecting while Host 1 connects (1/2)!
        bridge.failingConnectEnvironments = [env2]
        // Host 1 connects (1/2), returns authoritative empty `list_bots: {"bots":[]}` (NO bots_snapshot frame!),
        // and emits 1 live card. Host 2 is still offline/connecting!
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" { return (true, #"{"bots":[]}"#, nil) }
            return (true, "{}", nil)
        }
        _ = try await client.loadWorkspaceSnapshot()
        Self.connectEnv(env1, label: "Host 1", bridge: bridge)
        await client.waitForDrainIdle() // Another thread takes the socket over and may send the first requests.
        let sock1 = Self.socketID(for: env1, bridge: bridge)
        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: sock1,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-h1-live",
                    "title": "Host 1 Live Thread",
                    "status": "idle",
                    "updatedAt": "2026-12-20T12:00:00Z",
                ],
            ])
        )
        // Host 1 finishes initial subscribe_cards catch-up with 0 local bots (authoritative empty roster).
        bridge.emitInboundFrame(
            environmentID: env1,
            socketID: sock1,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "cards_caught_up",
                "subId": bridge.cardsSubID,
            ])
        )

        let snap = try await client.loadWorkspaceSnapshot()
        let titles = Set(snap.threads.map(\.title))
        XCTAssertTrue(titles.contains("Host 1 Live Thread"))
        XCTAssertTrue(titles.contains("Host 2 Cached Thread"), "Host 1 connecting must NOT wipe unconnected Host 2's cached cards")
        XCTAssertFalse(titles.contains("Host 1 Cached Thread"), "Host 1 live card must replace Host 1's stale cached card")

        let botIDs = Set(snap.bots.map(\.id))
        XCTAssertFalse(botIDs.contains("bot-h1-deleted"), "Authoritative empty list_bots must NOT resurrect deleted cached bot")
        XCTAssertTrue(botIDs.contains("bot-h2-cached"), "Unconnected Host 2's cached bot must remain visible")

        let page = try await client.searchThreads(query: ThreadSearchQuery(query: "", limit: 20))
        XCTAssertTrue(page.items.map(\.title).contains("Host 2 Cached Thread"))
    }

    func testCGateP1PhoneAlertEarlyBufferingAndSanitization() throws {
        let frames = LiveGoatCoreClientFrames()
        // Emit phone_alert BEFORE onPhoneAlert handler is attached -> must buffer and drain on attach
        frames.handleInboundFrame(
            environmentID: "env-1",
            socketID: "sock-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_alert",
                "eventId": "evt-early-1",
                "kind": "turn_completed",
                "threadId": "thr-early-1",
                "preview": "Build succeeded cleanly",
                "viaPush": false,
            ]),
            machineNameLookup: { $0 }
        )

        let received = LockedBox<[HostPhoneAlertEvent]>([])
        frames.onPhoneAlert = { _, _, alert in
            received.mutate { $0.append(alert) }
        }
        XCTAssertEqual(received.value.count, 1, "Buffered early phone_alert must drain when onPhoneAlert is attached")
        XCTAssertEqual(received.value.first?.eventID, "evt-early-1")
        XCTAssertEqual(
            received.value.first?.preview,
            "Build succeeded cleanly"
        )

        // Interior whitespace in eventId or threadId must be rejected
        let badID = HostPhoneAlertEvent.parse(
            from: [
                "type": "phone_alert",
                "eventId": "evt 1",
                "kind": "turn_completed",
                "threadId": "thr-1",
                "viaPush": false,
            ],
            environmentID: "env-1"
        )
        XCTAssertNil(badID, "validatedID must reject interior whitespace")
    }
}
