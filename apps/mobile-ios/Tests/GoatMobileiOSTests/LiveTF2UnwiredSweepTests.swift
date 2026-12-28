import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class LiveTF2UnwiredSweepTests: XCTestCase {
    private static let envID = "env-mac-studio"
    private static let threadID = "thr-sweep-1"
    private static let socketID = "sock-sweep-1"

    private var envID: String { Self.envID }
    private var threadID: String { Self.threadID }
    private var socketID: String { Self.socketID }

    // MARK: - Test Harness (Real `goat2-contracts` Wire Fixtures)

    private static func makeBootstrappedLiveStack() async throws -> (
        bootstrap: GoatAppBootstrap,
        gated: CutoverGatedGoatCoreClient,
        deferred: DeferredLiveGoatCoreClient,
        live: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        tempDir: URL
    ) {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tf2-unwired-sweep-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)

        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let identity = GoatAppIdentity(
            bundleIdentifier: "si.goat.mobile.tests",
            displayName: "GOAT Tests",
            urlScheme: "goat2",
            keychainAccessGroup: "group.si.goat.tests",
            appGroupIdentifier: "group.si.goat.tests",
            penChannel: .dev
        )
        let store = NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup)
        let phoneIdentity = try bridge.newPhoneIdentity()
        let keyRef = "goat.native.phone.identity.\(envID)"
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: keyRef,
            valueData: Data(phoneIdentity.noiseKeyB64.utf8),
            accessGroup: identity.keychainAccessGroup,
            accessibility: .whenUnlockedThisDeviceOnly
        ))
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: "node-mac-studio",
                displayName: "Mac Studio",
                remoteNoisePubB64: "remote-pub-b64",
                relays: ["https://relay.goat.test"],
                direct: [],
                hostAddress: "https://relay.goat.test",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue,
                phoneKeyRef: keyRef
            ),
        ])

        let protectedData = MutableProtectedDataProvider(initial: true)
        let gate = ProtectedDataGate(provider: protectedData)
        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: keychain,
            cacheDirectoryOverride: tempDir,
            bridgeFactory: { _, _, _ in bridge }
        )
        let cutoverState = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        XCTAssertTrue(cutoverState.allowsClientStartup)

        let gated = try XCTUnwrap(bootstrap.coreClient as? CutoverGatedGoatCoreClient)
        let deferred = try XCTUnwrap(gated.underlying as? DeferredLiveGoatCoreClient)
        _ = try await gated.loadWorkspaceSnapshot()
        let live = try XCTUnwrap(deferred.resolveForPenPairing() as? LiveGoatCoreClient)

        let activeSocketID = bridge.openedSockets.last?.socketID ?? socketID
        let phoneHello = LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello",
            "environmentId": envID,
            "label": "Mac Studio",
            "trustLevel": "owner",
            "platform": "darwin",
            "scopes": [
                "settings:write",
                "orchestration:read",
                "orchestration:operate",
                "filesystem:read",
                "filesystem:write",
                "terminal:read",
                "terminal:operate",
                "vcs:write",
                "hub:manage",
                "memory:read",
                "memory:write",
            ],
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: phoneHello)

        let projectsFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "projects",
            "projects": [[
                "id": "proj-goat",
                "title": "goat",
                "workspaceRoot": "/Users/jun/Developer/goat",
                "scripts": [[
                    "id": "script-test",
                    "name": "Run Swift Tests",
                    "command": "swift test",
                ]],
            ]],
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: projectsFrame)

        let cardFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_changed",
            "card": [
                "threadId": threadID,
                "id": threadID,
                "projectId": "proj-goat",
                "title": "TF2 Sweep Thread",
                "workspaceRoot": "/Users/jun/Developer/goat",
                "currentBranch": "goat2",
                "status": "running",
                "activeRunId": "run-parent-1",
                "updatedAt": "2026-12-20T06:00:00Z",
            ],
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: cardFrame)

        // Child thread + native subagent + active command for agent/background projection tests.
        let childCardFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_changed",
            "card": [
                "id": "thr-child-1",
                "title": "Child Worker",
                "parent": ["threadId": threadID],
                "status": "running",
                "activeRunId": "run-child-7",
                "updatedAt": "2026-12-20T06:01:00Z",
            ],
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: childCardFrame)

        let threadResetFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "thread_reset",
            "threadId": threadID,
            "fold": [
                "activeRunId": "run-parent-1",
                "nativeAgents": [[
                    "driver": "antigravity",
                    "subagentId": "sub-native-1",
                    "runId": "run-parent-1",
                    "status": "running",
                    "title": "Rust Contract Auditor",
                    "task": "Verify wire schemas",
                    "lastAt": "2026-12-20T06:02:00Z",
                ]],
            ],
            "lines": [[
                "type": "item.started",
                "item": [
                    "itemId": "cmd-bg-1",
                    "status": "running",
                    "body": [
                        "type": "command_execution",
                        "command": "cargo test -p goat2-contracts",
                        "cwd": "/Users/jun/Developer/goat",
                    ],
                ],
            ]],
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: threadResetFrame)

        let settingsFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "settings",
            "settings": [
                "autoResumeLimitedThreads": true,
                "snoozeLimitedThreads": true,
                "sidebarAutoSettleOnMerge": false,
                "sidebarAutoSettleAfterDays": 7,
                "defaultExecutionMachine": "hub",
                "notifications": [
                    "turnCompleteMode": "always",
                    "phoneOnlyWhenAway": false,
                    "awayAfterSecs": 120,
                    "heldEscalationSecs": 45,
                    "muteExemptNeedsYou": true,
                    "agentScope": "owned_agents_only",
                    "quietHours": ["enabled": true, "start": "23:00", "end": "07:00", "timezone": "Asia/Seoul"],
                ],
            ],
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: settingsFrame)

        // Real `HostFrame::Fleet` nested schema (`status.machine.{nodeId, name}`, `status.state`, `penNodeId`).
        let fleetFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "fleet",
            "snapshot": [
                "home": ["nodeId": "node-mac-studio"],
                "machines": [
                    [
                        "status": [
                            "machine": ["nodeId": "node-mac-studio", "name": "Mac Studio"],
                            "state": "online",
                            "enabled": true,
                        ],
                    ],
                    [
                        "penNodeId": "abcdefghijklmnopqrstuvwxyz",
                        "status": [
                            "machine": ["nodeId": "node-mac-mini", "name": "Mac mini"],
                            "state": "online",
                            "enabled": true,
                            "link": ["kind": "pen-relay"],
                        ],
                    ],
                ],
            ],
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: fleetFrame)

        let inboxFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "inbox",
            "items": [[
                "id": "dec-42",
                "source": "decision",
                "kind": "decision",
                "title": "Approve release cut?",
                "context": "Ready to upload Build 2 to TestFlight.",
                "recommended": "opt-yes",
                "options": [
                    ["id": "opt-yes", "label": "Approve", "consequence": "Ships build 2"],
                    ["id": "opt-no", "label": "Hold"],
                ],
                "pending": ["threadId": threadID, "requestId": "req-42"],
            ]],
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: inboxFrame)

        return (bootstrap, gated, deferred, live, bridge, tempDir)
    }

    // MARK: - 1. Wrapper Forwarding & Optional Protocol Conformance Parity

    func testWrapperProtocolConformanceParityAcrossLiveDeferredAndCutoverGated() async throws {
        let (bootstrap, gated, deferred, live, _, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        let clients: [(String, any GoatCoreClientProtocol)] = [
            ("LiveGoatCoreClient", live),
            ("DeferredLiveGoatCoreClient", deferred),
            ("CutoverGatedGoatCoreClient", gated),
        ]
        for (name, client) in clients {
            XCTAssertTrue(client is any DecisionHistoryClientCalls, "\(name) missing DecisionHistoryClientCalls")
            XCTAssertTrue(client is any GoatCoreMcpAppClient, "\(name) missing GoatCoreMcpAppClient")
            XCTAssertTrue(client is any GoatThreadBoardProviding, "\(name) missing GoatThreadBoardProviding")
            XCTAssertTrue(client is any PullRequestRoutingVerifying, "\(name) missing PullRequestRoutingVerifying")
            XCTAssertTrue(client is any GoatLibraryClientProtocol, "\(name) missing GoatLibraryClientProtocol")
            XCTAssertTrue(client is any ThreadHistorySearchClient, "\(name) missing ThreadHistorySearchClient")
            XCTAssertTrue(client is any ThreadListActionsClient, "\(name) missing ThreadListActionsClient")
            XCTAssertTrue(client is any ThreadFocusSurfaceClient, "\(name) missing ThreadFocusSurfaceClient")
            XCTAssertTrue(client is any GoatBotClientCalls, "\(name) missing GoatBotClientCalls")
            XCTAssertTrue(client is any GoatCoreNewTaskFleetClient, "\(name) missing GoatCoreNewTaskFleetClient")
            XCTAssertTrue(client is any PenPairingLiveClient, "\(name) missing PenPairingLiveClient")
            XCTAssertTrue(client is any LiveReconnectLifecycleClient, "\(name) missing LiveReconnectLifecycleClient")
        }
    }

    // MARK: - 2. Settings Host (Notifications, Thread Settings, Usage Error Surfacing, Hub Nodes)

    func testHostNotificationsAndThreadServerSettingsThroughWrappedClient() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        bridge.rpcResponder = { method, _ in
            if method == "update_settings" {
                return (true, LiveGoatCoreClientProjections.encodeJSON(["ok": true]), nil)
            }
            return (true, "{}", nil)
        }

        let notifSnap = try await gated.loadHostNotificationSettings(environmentID: envID)
        XCTAssertTrue(notifSnap.canWrite)
        XCTAssertEqual(notifSnap.settings.turnCompleteMode, .always)
        XCTAssertEqual(notifSnap.settings.awayAfterSecs, 120)
        XCTAssertEqual(notifSnap.settings.agentScope, .ownedAgentsOnly)
        XCTAssertEqual(notifSnap.settings.quietHours?.timezone, "Asia/Seoul")

        var updatedNotif = notifSnap.settings
        updatedNotif.turnCompleteMode = .longOnly
        let savedNotif = try await gated.updateHostNotificationSettings(environmentID: envID, settings: updatedNotif)
        XCTAssertEqual(savedNotif.turnCompleteMode, .longOnly)
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "update_settings" }.count, 1)

        // Thread automation settings are read-only (`LocalUiOnly`) on paired phone sockets.
        let threadSettings = try await gated.loadThreadServerSettings(environmentID: envID)
        XCTAssertTrue(threadSettings.autoResumeLimitedThreads)
        XCTAssertTrue(threadSettings.snoozeLimitedThreads)
        XCTAssertFalse(threadSettings.autoSettleOnMerge)
        XCTAssertEqual(threadSettings.autoSettleAfterDays, 7)
        XCTAssertFalse(threadSettings.canWrite)

        do {
            try await gated.updateThreadServerSettings(
                environmentID: envID,
                patch: SettingsThreadServerSettingsPatch(autoResumeLimitedThreads: false)
            )
            XCTFail("Expected desktop-only refusal for updateThreadServerSettings")
        } catch {
            XCTAssertTrue(error.localizedDescription.lowercased().contains("desktop"))
        }
        // Must NOT send a guaranteed-refused `LocalUiOnly` `update_settings` frame.
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "update_settings" }.count, 1)
    }

    func testClientUsageServiceQueriesLiveLedgerAndSurfacesErrors() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        bridge.rpcResponder = { method, _ in
            guard method == "query_usage" else { return (true, "{}", nil) }
            let bucket: [String: Any] = [
                "window": "week7d",
                "totals": [
                    "eventCount": 12,
                    "inputTokens": 40_000,
                    "cacheReadTokens": 80_000,
                    "cacheWriteTokens": 5_000,
                    "outputTokens": 15_000,
                    "reasoningTokens": 3_000,
                    "totalTokens": 143_000,
                    "cacheHitRate": 0.66,
                    "estimatedCostUsd": 2.45,
                    "effectiveCostUsd": 2.45,
                    "pricedEventCount": 12,
                    "unpricedEventCount": 0,
                ],
                "byProvider": [
                    ["provider": "codex", "aggregate": ["totalTokens": 100_000, "effectiveCostUsd": 1.80]],
                    ["provider": "claude", "aggregate": ["totalTokens": 43_000, "effectiveCostUsd": 0.65]],
                ],
                "byModel": [
                    ["provider": "codex", "model": "gpt-6.1", "aggregate": ["totalTokens": 100_000, "effectiveCostUsd": 1.80]],
                ],
                "byDay": [
                    ["day": "2026-12-20", "provider": "codex", "sessionCount": 3, "aggregate": ["totalTokens": 100_000, "effectiveCostUsd": 1.80]],
                ],
                "bySession": [["provider": "codex", "sessionId": "s1", "models": ["gpt-6.1"], "aggregate": ["totalTokens": 100_000]]],
                "byHour": [
                    ["hour": "2026-12-20T14", "provider": "codex", "sessionCount": 2, "aggregate": ["totalTokens": 60_000, "effectiveCostUsd": 1.10]],
                ],
            ]
            return (true, LiveGoatCoreClientProjections.encodeJSON(["usageLedger": ["today": bucket, "week7d": bucket, "month30d": bucket, "all": bucket]]), nil)
        }

        let service = ClientUsageService(client: gated)
        let window = UsageWindow(sinceDay: "2026-12-14", untilDay: "2026-12-20", timeZone: "UTC", resolution: "day")
        let snapshot = try await service.loadUsage(window: window)
        let envRecord = try XCTUnwrap(snapshot.environments.first(where: { $0.id == envID }))
        XCTAssertTrue(envRecord.hasSummary)
        XCTAssertNil(envRecord.error)
        XCTAssertEqual(envRecord.totals.totalTokens, 143_000)
        XCTAssertEqual(envRecord.totals.costUsd, 2.45, accuracy: 0.001)

        // P1-5: When `query_usage` fails (e.g. missing `diagnostics:read`), surface error & flag instead of fake zero.
        bridge.rpcResponder = { method, _ in
            if method == "query_usage" {
                return (false, nil, "Missing diagnostics:read scope")
            }
            return (true, "{}", nil)
        }
        let errSnapshot = try await service.loadUsage(window: window)
        let errEnv = try XCTUnwrap(errSnapshot.environments.first(where: { $0.id == envID }))
        XCTAssertFalse(errEnv.hasSummary)
        XCTAssertFalse(errEnv.canReadDiagnostics)
        XCTAssertNotNil(errEnv.error)
    }

    @MainActor
    func testLiveSettingsHubNodesServiceParsesRealFleetAndRefusesDesktopOnlyActions() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        bridge.rpcResponder = { _, _ in (true, "{}", nil) }

        let hubService = LiveSettingsHubNodesService(client: gated) {
            [SettingsMachineRecord(id: self.envID, label: "Mac Studio", status: .online)]
        }
        let snap = try await hubService.loadSnapshot(hubID: envID, hubLabel: "Mac Studio", hubConnected: true)
        XCTAssertTrue(snap.supportsDeviceList)
        XCTAssertEqual(snap.nodes.count, 2)
        XCTAssertTrue(snap.nodes.contains(where: { $0.id == "node-mac-mini" && $0.label == "Mac mini" && $0.isOnline }))

        // Verify `fleet_delta` updates & removes machines cleanly.
        let activeSocketID = bridge.openedSockets.last?.socketID ?? socketID
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "fleet_delta",
            "seq": 2,
            "updated": [[
                "machine": ["nodeId": "node-linux-box", "name": "Linux Box"],
                "state": "online",
                "enabled": true,
            ]],
            "removed": ["node-mac-studio"],
        ]))
        let afterDelta = try await hubService.loadSnapshot(hubID: envID, hubLabel: "Mac Studio", hubConnected: true)
        XCTAssertTrue(afterDelta.nodes.contains(where: { $0.id == "node-linux-box" && $0.label == "Linux Box" }))
        XCTAssertFalse(afterDelta.nodes.contains(where: { $0.id == "node-mac-studio" }))

        // The host's phone policy keeps hub administration on desktop: each action refuses here and sends nothing.
        let rpcsBefore = bridge.recordedRPCs.count
        let hubEnvID = envID
        func assertDesktopOnly(_ expected: String, _ action: () async throws -> Void) async {
            do {
                try await action()
                XCTFail("Expected refusal: \(expected)")
            } catch {
                XCTAssertEqual(error as? GoatCoreError, .rpcFailure(message: expected))
            }
        }
        await assertDesktopOnly("Checking hub devices is only available from GOAT on desktop or web.") {
            try await hubService.checkNode(hubID: hubEnvID, nodeID: "node-mac-mini")
        }
        await assertDesktopOnly("Enabling or disabling hub devices is only available from GOAT on desktop or web.") {
            try await hubService.setChildOptIn(hubID: hubEnvID, nodeID: "node-mac-mini", enabled: true)
        }
        await assertDesktopOnly("Removing hub devices is only available from GOAT on desktop or web.") {
            try await hubService.removeNode(hubID: hubEnvID, nodeID: "node-mac-mini")
        }
        await assertDesktopOnly("Hub proxy routing settings can only be changed from GOAT on desktop or web.") {
            try await hubService.setConnectProxy(hubID: hubEnvID, enabled: true)
        }
        XCTAssertEqual(bridge.recordedRPCs.count, rpcsBefore, "Desktop-only hub actions must not reach the wire")

        // Dismissing an import notice is allowed from a phone and sends an empty payload.
        try await hubService.dismissNotice(hubID: envID, noticeID: "offer-1")
        let dismissCall = try XCTUnwrap(bridge.recordedRPCs.first { $0.method == "dismiss_dev_import_offer" })
        let dismissParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(dismissCall.paramsJSON))
        XCTAssertTrue(dismissParams.isEmpty)
    }

    // MARK: - 3. Files (`FilesScope`), Terminal Streaming, Script Runner, Disconnect Cleanup & `start_thread`

    func testFilesScopeAndTerminalLiveOperationsThroughWrappedClient() async throws {
        let (bootstrap, gated, _, live, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        bridge.rpcResponder = { method, _ in
            switch method {
            case "workspace_list_entries":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "workspaceListing": [
                        "entries": [
                            ["path": "Sources/App.swift", "name": "App.swift", "kind": "file", "sizeBytes": 1024],
                            ["path": "Sources/Features", "name": "Features", "kind": "directory"],
                        ],
                    ],
                ]), nil)
            case "workspace_read_file":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "workspaceFile": ["contents": "let ok = true\n", "truncated": false],
                ]), nil)
            case "workspace_search_entries":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "workspaceSearchEntries": ["entries": [["path": "Sources/App.swift", "name": "App.swift", "kind": "file", "score": 99]]],
                ]), nil)
            case "workspace_asset_url":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "assetUrl": ["relativeUrl": "/api/assets/tok-1/diagram.png"],
                ]), nil)
            case "workspace_create_directory", "create_directory":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["workspaceDirectoryCreated": ["path": "Sources/NewDir"]]), nil)
            case "terminal_open":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "terminal": ["terminalId": "term-live-1", "cwd": "/Users/jun/Developer/goat", "live": true, "cols": 80, "rows": 24, "title": "zsh"],
                ]), nil)
            case "start_thread":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["threadId": "thr-backing-99"]), nil)
            default:
                return (true, "{}", nil)
            }
        }
        bridge.penHttpFetchHandler = { _, _ in
            PenHttpBinaryResponse(status: 200, contentType: "image/png", data: Data([0x89, 0x50, 0x4E, 0x47]))
        }

        let scope = FilesScope(environmentId: envID, threadId: threadID, projectId: "proj-goat")
        let canRead = try await gated.canReadFiles(scope: scope)
        let canWrite = try await gated.canWriteFiles(scope: scope)
        XCTAssertTrue(canRead)
        XCTAssertTrue(canWrite)

        let filesSnap = try await gated.loadFilesSnapshot(scope: scope, dirPath: "Sources")
        XCTAssertEqual(filesSnap.visibleEntries.count, 2)
        let content = try await gated.loadFileContent(scope: scope, path: "Sources/App.swift")
        XCTAssertEqual(content.contents, "let ok = true\n")

        // P1-3 / P1-R2-1: Project script runs real command via `ClientFrame::TerminalOpen`'s `shell` field (no `argv`/`title`).
        let scriptTerm = try await gated.runTerminalProjectScript(threadID: threadID, scriptID: "script-test")
        XCTAssertEqual(scriptTerm.activeSessionID, "term-live-1")
        let openCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "terminal_open" })
        let openParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(openCall.paramsJSON))
        XCTAssertEqual(openParams["shell"] as? [String], ["/bin/sh", "-lc", "swift test"])
        XCTAssertNil(openParams["argv"])
        XCTAssertNil(openParams["title"])

        // P0-1: `start_thread` sends `kind: "user"`, `modelSelection.instanceId`, and `workspaceStrategy` (no `creationSource`).
        let createdBackingID = try await gated.createTerminalBackingThread(CreateTerminalBackingThreadRequest(
            environmentId: envID,
            threadId: "thr-new",
            projectId: "proj-goat",
            modelSelection: TerminalLauncherModelSelection(instanceId: "codex-1", model: "gpt-6.1"),
            branch: "feat/term",
            worktreePath: "/Users/jun/Developer/goat-wt"
        ))
        XCTAssertEqual(createdBackingID, "thr-backing-99")
        let startCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "start_thread" })
        let startParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(startCall.paramsJSON))
        XCTAssertEqual(startParams["kind"] as? String, "user")
        XCTAssertNil(startParams["creationSource"])
        XCTAssertNil(startParams["branch"])
        XCTAssertNil(startParams["worktreePath"])
        let modelSel = try XCTUnwrap(startParams["modelSelection"] as? [String: Any])
        XCTAssertEqual(modelSel["instanceId"] as? String, "codex-1")
        XCTAssertNil(modelSel["providerInstanceId"])
        let strategy = try XCTUnwrap(startParams["workspaceStrategy"] as? [String: Any])
        XCTAssertEqual(strategy["type"] as? String, "existing_worktree")
        XCTAssertEqual(strategy["worktreePath"] as? String, "/Users/jun/Developer/goat-wt")
        XCTAssertEqual(strategy["branch"] as? String, "feat/term")

        // P1-2: Terminal output stream yields live chunks and terminates cleanly on environment disconnect.
        let stream = try await gated.subscribeTerminalOutput(sessionID: "term-live-1")
        let activeSocketID = bridge.openedSockets.last?.socketID ?? socketID
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "terminal_output",
            "terminalId": "term-live-1",
            "data": "hello-pty\r\n",
        ]))
        live.frames.botSettings.clearEnvironment(envID)
        var chunks: [String] = []
        for try await chunk in stream {
            chunks.append(String(decoding: chunk, as: UTF8.self))
        }
        XCTAssertEqual(chunks, ["hello-pty\r\n"])
    }

    // MARK: - 4. Git & Review (Real `VcsDiff`/`VcsPatch`/`GitActionProgress`/`HandoffWorktree`)

    func testGitAndReviewLiveOperationsThroughWrappedClient() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        let activeSocketID = bridge.openedSockets.last?.socketID ?? socketID
        let envIDLocal = envID
        bridge.rpcResponder = { method, _ in
            switch method {
            case "git_status":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "gitStatus": [
                        "isRepo": true,
                        "refName": "goat2_ios_tf2_d_unwired_sweep",
                        "sourceControlProvider": ["kind": "gitlab", "name": "GitLab", "baseUrl": "https://gitlab.com"],
                        "aheadCount": 1,
                        "behindCount": 0,
                        "hasWorkingTreeChanges": true,
                        "workingTree": ["files": [["path": "README.md", "insertions": 4, "deletions": 1]]],
                        "pr": [
                            "host": "gitlab.com",
                            "repository": "goat-si/goat",
                            "number": 7000,
                            "url": "https://gitlab.com/goat-si/goat/pull/7000",
                            "title": "Sweep MR",
                            "state": "open",
                        ],
                    ],
                ]), nil)
            case "list_refs":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "listRefs": [
                        "refs": [
                            ["name": "goat2", "isDefault": true, "current": false],
                            ["name": "goat2_ios_tf2_d_unwired_sweep", "current": true],
                        ],
                    ],
                ]), nil)
            case "git_run_action":
                // Real `HostFrame::GitActionProgress` nests `GitActionProgressEvent` in `event` and correlates via `cwd`.
                bridge.emitInboundFrame(environmentID: envIDLocal, socketID: activeSocketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                    "type": "git_action_progress",
                    "reqId": "req-git-1",
                    "cwd": "/Users/jun/Developer/goat",
                    "action": "commit",
                    "event": [
                        "kind": "phase_started",
                        "phase": "commit",
                        "label": "Committing",
                    ],
                ]))
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "gitAction": ["summary": "Committed changes"],
                ]), nil)
            case "vcs_diff":
                // Real `HostFrame::VcsDiff` nests `DiffList` inside `diff`.
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "reqId": "req-diff",
                    "threadId": Self.threadID,
                    "diff": [
                        "from": "HEAD",
                        "to": "WORKTREE",
                        "files": [["path": "README.md", "additions": 4, "deletions": 1]],
                    ],
                ]), nil)
            case "vcs_patch":
                // Real `HostFrame::VcsPatch` nests `DiffPatch` inside `patch`.
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "reqId": "req-patch",
                    "threadId": Self.threadID,
                    "patch": [
                        "patch": "diff --git a/README.md b/README.md\n+hello\n",
                        "truncated": false,
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let ref = GoatThreadRef(environmentId: envID, threadId: threadID)
        let status = try await gated.loadThreadGitStatus(thread: ref)
        XCTAssertEqual(status.refName, "goat2_ios_tf2_d_unwired_sweep")
        XCTAssertEqual(status.sourceControlProviderKind, .gitlab)
        XCTAssertEqual(status.linkedPullRequests.first?.number, 7000)

        let progressExpectation = expectation(description: "git action progress phase_started received")
        let outcome = try await gated.runThreadGitAction(
            thread: ref,
            input: ThreadGitActionRequest(action: .commit, commitMessage: "test"),
            onProgress: { event in
                if case .phaseStarted(let label) = event, label == "Committing" {
                    progressExpectation.fulfill()
                }
            }
        )
        XCTAssertEqual(outcome.summary, "Committed changes")
        await fulfillment(of: [progressExpectation], timeout: 2.0)

        // P1-3: `createThreadGitWorktree` calls `handoff_worktree` (NOT `git_create_branch`).
        _ = try await gated.createThreadGitWorktree(thread: ref, input: ThreadGitCreateWorktreeInput(baseBranch: "goat2", newBranch: "wt/1"))
        let handoffCall = try XCTUnwrap(bridge.recordedRPCs.first { $0.method == "handoff_worktree" })
        let handoffParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(handoffCall.paramsJSON))
        XCTAssertEqual(handoffParams["branch"] as? String, "wt/1")
        XCTAssertEqual(handoffParams["baseRef"] as? String, "goat2")

        // The host's phone policy keeps pull request linking on desktop, so the phone refuses and sends nothing.
        do {
            _ = try await gated.linkThreadPullRequest(thread: ref, reference: "goat-si/goat#7000")
            XCTFail("Linking a pull request from a phone must be refused")
        } catch {
            XCTAssertEqual(
                error as? GoatCoreError,
                .rpcFailure(message: "Linking pull requests is only available from GOAT on desktop or web.")
            )
        }
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "link_thread_pull_request" })

        // Watching a pull request is allowed from a phone. Its reference always names a host, and an invalid one is
        // refused before anything is sent.
        _ = try await gated.setThreadPullRequestWatch(thread: ref, url: "goat-si/goat#7000", watching: true)
        let watchCall = try XCTUnwrap(bridge.recordedRPCs.first { $0.method == "watch_thread_pull_request" })
        let watchParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(watchCall.paramsJSON))
        let watchedRef = try XCTUnwrap(watchParams["pullRequest"] as? [String: Any])
        XCTAssertEqual(watchedRef["host"] as? String, "github.com")
        XCTAssertEqual(watchedRef["repository"] as? String, "goat-si/goat")
        XCTAssertEqual(watchedRef["number"] as? Int, 7000)
        for invalid in ["not-a-pr", "goat-si/goat#0"] {
            do {
                _ = try await gated.setThreadPullRequestWatch(thread: ref, url: invalid, watching: true)
                XCTFail("Expected rejection of \(invalid)")
            } catch {
                XCTAssertEqual(error as? GoatCoreError, .rpcFailure(message: "Enter a valid pull request URL or number."))
            }
        }
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "watch_thread_pull_request" }.count, 1)

        // P0-7 & P1-3: Nested `vcs_diff`/`vcs_patch` parsing + `ComposerDraftStore.live` persistence.
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: threadID)
        let draftKey = ComposerDraftStore.key(environmentID: envID, threadID: scoped)
        defer { ComposerDraftStore.live.setDraft("", attachments: [], for: draftKey) }
        try await gated.appendReviewCommentDraft(thread: ref, formattedComment: "Nit: rename helper")
        XCTAssertTrue(ComposerDraftStore.live.draft(for: draftKey)?.text.contains("Nit: rename helper") == true)

        let review = try await gated.loadThreadReview(thread: ref)
        XCTAssertEqual(review.sections.count, 1)
        XCTAssertEqual(review.sections.first?.files?.first?.path, "README.md")
        XCTAssertEqual(review.sections.first?.diff, "diff --git a/README.md b/README.md\n+hello\n")
        XCTAssertGreaterThanOrEqual(review.pendingReviewCommentCount, 1)
    }

    // MARK: - 5. Pull Requests V2 & `forge_providers` (All 12 P0-6 Contract Checks)

    func testPullRequestsV2AndRoutingVerificationMatchRustContracts() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        let prSummaryObj: [String: Any] = [
            "host": "github.com",
            "repository": "goat-si/goat",
            "number": 7001,
            "url": "https://github.com/goat-si/goat/pull/7001",
            "state": "open",
            "title": "Wire all iOS live surfaces",
            "headBranch": "goat2_ios_tf2_d_unwired_sweep",
            "baseBranch": "goat2",
            "isDraft": false,
            "updatedAt": "2026-12-20T06:00:00Z",
            "syncedAt": "2026-12-20T06:01:00Z",
            "additions": 120,
            "deletions": 10,
            "changedFiles": 5,
            "author": ["login": "jun", "name": "Jun", "avatarUrl": NSNull()],
        ]
        let cursorObj: [String: Any] = [
            "updatedBefore": "2026-12-20T05:00:00Z",
            "delivered": 20,
            "scopeHash": String(repeating: "a", count: 64),
        ]
        let unifiedPatch = """
        diff --git a/Sources/A.swift b/Sources/A.swift
        --- a/Sources/A.swift
        +++ b/Sources/A.swift
        @@ -1,2 +1,3 @@ func demo()
         let a = 1
        -let b = 2
        +let b = 3
        +let c = 4
        """

        let prListJSON = LiveGoatCoreClientProjections.encodeJSON([
            "pullRequestList": [
                "scopeId": "s1",
                "host": "github.com",
                "repository": "goat-si/goat",
                "items": [prSummaryObj],
                "truncated": false,
                "continues": true,
                "nextCursor": cursorObj,
            ],
        ])
        let prSearchJSON = LiveGoatCoreClientProjections.encodeJSON([
            "pullRequestSearch": ["items": [prSummaryObj], "truncated": false],
        ])
        let prDetailJSON = LiveGoatCoreClientProjections.encodeJSON([
            "pullRequestDetail": [
                "summary": prSummaryObj,
                "body": "Full sweep",
                "headSha": "deadbeef",
                "checks": [
                    ["name": "swift test", "status": "success", "description": NSNull(), "url": "https://ci.example/1"],
                    ["name": "build", "status": "pending", "description": NSNull(), "url": NSNull()],
                ],
            ],
        ])

        bridge.rpcResponder = { method, _ in
            switch method {
            case "pull_request_list":
                return (true, prListJSON, nil)
            case "pull_request_search":
                return (true, prSearchJSON, nil)
            case "pull_request_get":
                return (true, prDetailJSON, nil)
            case "pull_request_timeline":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestTimeline": [
                        "comments": [["id": "cm-1", "kind": "issue-comment", "body": "LGTM", "createdAt": "2026-12-20T06:00:00Z"]],
                        "commits": [[
                            "oid": "abc123",
                            "messageHeadline": "feat: wire",
                            "committedDate": "2026-12-20T05:30:00Z",
                            "authors": [["login": "jun", "name": "Jun", "avatarUrl": NSNull()]],
                        ]],
                        "reactions": [["content": "rocket", "count": 2, "actors": ["jun"], "viewerHasReacted": true]],
                        "commentsTruncated": true,
                    ],
                ]), nil)
            case "pull_request_diff":
                // Real `PullRequestDiffResult` carries `patch` string, `revision.headSha`, and `omittedFileStats`.
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestDiff": [
                        "patch": unifiedPatch,
                        "truncated": false,
                        "nextCursor": NSNull(),
                        "revision": ["baseSha": "00001111", "headSha": "deadbeef"],
                        "omittedFileStats": [["path": "Generated/Big.swift", "additions": 500, "deletions": 20]],
                        "withheldFilesReadable": true,
                    ],
                ]), nil)
            case "pull_request_viewed_files":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestViewedFiles": [
                        "files": [
                            ["path": "Sources/A.swift", "state": "viewed"],
                            ["path": "Sources/B.swift", "state": "unviewed"],
                        ],
                        "truncated": false,
                    ],
                ]), nil)
            case "pull_request_linked_threads":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestLinkedThreads": [
                        "threads": [["id": Self.threadID, "projectId": "proj-goat", "title": "TF2", "archivedAt": "2026-12-20T05:00:00Z", "settled": true]],
                    ],
                ]), nil)
            case "pull_request_label_candidates":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestLabelCandidates": [
                        "candidates": [["name": "ios", "color": "007aff", "description": NSNull(), "isApplied": true]],
                        "truncated": false,
                    ],
                ]), nil)
            case "pull_request_reviewer_candidates":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestReviewerCandidates": [
                        "candidates": [
                            ["id": "u1", "kind": "user", "login": "jun", "isRequested": false],
                            ["id": "t1", "kind": "team", "login": "goat-si/ios-team", "isRequested": false],
                        ],
                        "truncated": false,
                    ],
                ]), nil)
            case "forge_providers":
                // Real `CommandValue.forgeProviders` is `Vec<ForgeProviderStatus>` directly!
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "forgeProviders": [[
                        "kind": "github",
                        "label": "GitHub",
                        "status": "available",
                        "auth": [
                            "status": "authenticated",
                            "account": "jun-gh",
                            "host": "github.com",
                            "accounts": [[
                                "host": "github.com",
                                "account": "jun-gh",
                                "active": true,
                                "authenticated": true,
                            ]],
                        ],
                    ]],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        // Default missing `host` on target must still send `"host": "github.com"`.
        let target = GoatPullRequestTarget(environmentId: envID, projectId: "proj-goat", repository: "goat-si/goat", number: 7001, host: nil)
        let list = try await gated.loadPullRequestList(request: PullRequestListRequest(environmentId: envID, controls: .defaultControls))
        XCTAssertEqual(list.items.first?.number, 7001)
        XCTAssertNotNil(list.nextCursor)
        // Round-trip structured cursor back as JSON object on page 2.
        _ = try await gated.loadPullRequestList(request: PullRequestListRequest(environmentId: envID, controls: .defaultControls, cursor: list.nextCursor))
        let page2Call = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "pull_request_list" })
        let page2Params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(page2Call.paramsJSON))
        XCTAssertNotNil(page2Params["cursor"] as? [String: Any])

        // `pull_request_search` sends `relation: "involved"`.
        _ = try await gated.searchPullRequestFilterOptions(request: PullRequestFilterOptionsRequest(kind: .authors, environmentIds: [envID], query: "jun"))
        let searchCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "pull_request_search" })
        let searchParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(searchCall.paramsJSON))
        XCTAssertEqual(searchParams["relation"] as? String, "involved")

        // `pull_request_get` parses nested `summary` and single check status enum.
        let detail = try await gated.loadPullRequestDetailV2(target: target)
        XCTAssertEqual(detail.entry.headBranch, "goat2_ios_tf2_d_unwired_sweep")
        XCTAssertEqual(detail.entry.baseBranch, "goat2")
        XCTAssertEqual(detail.entry.headSha, "deadbeef")
        XCTAssertEqual(detail.checks.first?.conclusion, .success)
        XCTAssertEqual(detail.checks.last?.status, .inProgress)

        // `pull_request_diff` parses unified diff patch + `revision.headSha` + `omittedFileStats`.
        let diff = try await gated.loadPullRequestDiff(target: target, commit: nil, cursor: nil)
        XCTAssertEqual(diff.headSha, "deadbeef")
        XCTAssertEqual(diff.files.first?.summary.path, "Sources/A.swift")
        XCTAssertEqual(diff.files.first?.summary.additions, 2)
        XCTAssertEqual(diff.files.first?.summary.deletions, 1)
        XCTAssertEqual(diff.withheldFiles.first?.path, "Generated/Big.swift")

        // `pull_request_viewed_files` parses `files: [{ path, state }]`.
        let viewed = try await gated.loadPullRequestFilesViewed(target: target)
        XCTAssertEqual(viewed, Set(["Sources/A.swift"]))

        // `pull_request_timeline` parses RFC3339 timestamps, `commits[].authors`, `reactions`, `commentsTruncated`.
        let activity = try await gated.loadPullRequestActivity(target: target)
        XCTAssertEqual(activity.commits.first?.author?.login, "jun")
        XCTAssertGreaterThan(activity.commits.first?.committedAtMs ?? 0, 0)
        XCTAssertEqual(activity.prReactions.first?.count, 2)
        XCTAssertTrue(activity.truncated)

        // `pull_request_linked_threads` reads `archivedAt != nil`.
        let linked = try await gated.loadPullRequestLinkedThreads(target: target)
        XCTAssertEqual(linked.first?.isArchived, true)

        // `pull_request_run_action` sends kebab-case (`"ready"`, `"enable-auto-merge"`).
        _ = try await gated.runPullRequestAction(target: target, action: .ready)
        let readyCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "pull_request_run_action" })
        let readyParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(readyCall.paramsJSON))
        XCTAssertEqual((readyParams["pullRequest"] as? [String: Any])?["host"] as? String, "github.com")
        XCTAssertEqual((readyParams["input"] as? [String: Any])?["action"] as? String, "ready")

        // `pull_request_submit_review` sends nested `PullRequestReviewPosition` (`position: { kind, newLine }`).
        try await gated.submitPullRequestReview(
            target: target,
            submission: PRReviewSubmission(
                verdict: .comment,
                body: "Nice",
                comments: [
                    PRReviewSubmissionComment(
                        path: "Sources/A.swift",
                        oldPath: nil,
                        position: .added(newLine: 3),
                        body: "Good add"
                    ),
                ],
                expectedHeadSHA: "deadbeef"
            )
        )
        let reviewCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "pull_request_submit_review" })
        let reviewParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(reviewCall.paramsJSON))
        let submittedComments = try XCTUnwrap((reviewParams["input"] as? [String: Any])?["comments"] as? [[String: Any]])
        let firstPos = try XCTUnwrap(submittedComments.first?["position"] as? [String: Any])
        XCTAssertEqual(firstPos["kind"] as? String, "added")
        XCTAssertEqual(firstPos["newLine"] as? Int, 3)
        XCTAssertNil(submittedComments.first?["line"])
        XCTAssertNil(submittedComments.first?["side"])

        // `pull_request_label_candidates` reads `candidates`; `pull_request_reviewer_candidates` parses `kind == "team"` and `request_reviewers` sends `kind: "user"|"team"`.
        let labelCandidates = try await gated.loadPullRequestLabelCandidates(target: target)
        XCTAssertEqual(labelCandidates.labels.first?.name, "ios")
        let revCandidates = try await gated.loadPullRequestReviewerCandidates(target: target, query: nil)
        XCTAssertEqual(revCandidates.reviewers.first(where: { $0.id == "u1" })?.isTeam, false)
        XCTAssertEqual(revCandidates.reviewers.first(where: { $0.id == "t1" })?.isTeam, true)
        try await gated.requestPullRequestReviewers(
            target: target,
            reviewers: [PullRequestReviewerInput(id: "u1", isTeam: false), PullRequestReviewerInput(id: "t1", isTeam: true)],
            requested: true
        )
        let reqRevCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "pull_request_request_reviewers" })
        let reqRevParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(reqRevCall.paramsJSON))
        let wireReviewers = try XCTUnwrap((reqRevParams["input"] as? [String: Any])?["reviewers"] as? [[String: Any]])
        XCTAssertEqual(wireReviewers.first?["kind"] as? String, "user")
        XCTAssertEqual(wireReviewers.last?["kind"] as? String, "team")
        XCTAssertNil(wireReviewers.first?["isTeam"])

        // `forge_providers` parses real `Vec<ForgeProviderStatus>`.
        let origin = try await gated.loadPullRequestRoutingOrigin(target: target)
        XCTAssertEqual(origin?.accountId, "jun-gh")
        let dest = try await gated.loadPullRequestRoutingIdentity(environmentID: envID, host: "github.com")
        XCTAssertEqual(dest?.accountId, "jun-gh")
    }

    // MARK: - 6. Media Studio (Pen HTTP `/api/media-gen/*`)

    func testMediaStudioPenHttpOperationsThroughWrappedClient() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        bridge.penHttpRequestHandler = { req in
            switch (req.method, req.path) {
            case ("GET", "/api/media-gen/capabilities"):
                return PenHttpUploadResponse(status: 200, body: LiveGoatCoreClientProjections.encodeJSON([
                    "models": [["provider": "gemini", "modelId": "nano-banana", "displayName": "Nano Banana", "configured": true, "operations": ["generate_image"]]],
                    "providers": [["provider": "gemini", "displayName": "Gemini", "routeKind": "byok", "enabled": true, "detected": true, "hasStoredKey": true]],
                ]))
            case ("GET", let p) where p.hasPrefix("/api/media-gen/library"):
                return PenHttpUploadResponse(status: 200, body: LiveGoatCoreClientProjections.encodeJSON([
                    "items": [["id": "m1", "kind": "image", "operation": "generate_image", "prompt": "Goat on moon", "saved": false]],
                    "total": 1,
                ]))
            case ("PATCH", "/api/media-gen/library/m1"):
                return PenHttpUploadResponse(status: 200, body: LiveGoatCoreClientProjections.encodeJSON([
                    "id": "m1", "kind": "image", "operation": "generate_image", "prompt": "Goat on moon", "saved": true,
                ]))
            case ("POST", "/api/media-gen/generate-image"):
                return PenHttpUploadResponse(status: 200, body: LiveGoatCoreClientProjections.encodeJSON([
                    "libraryItemId": "m2",
                ]))
            default:
                return PenHttpUploadResponse(status: 200, body: LiveGoatCoreClientProjections.encodeJSON(["models": [], "providers": []]))
            }
        }
        bridge.penHttpBinaryUploadHandler = { _, body in
            PenHttpUploadResponse(status: 200, body: LiveGoatCoreClientProjections.encodeJSON([
                "path": "/tmp/input.png", "mimeType": "image/png", "sizeBytes": body.count,
            ]))
        }
        bridge.penHttpFetchHandler = { _, _ in
            PenHttpBinaryResponse(status: 200, contentType: "image/png", data: Data([0x89, 0x50, 0x4E, 0x47]))
        }

        let caps = try await gated.fetchMediaCapabilities(environmentId: envID)
        XCTAssertEqual(caps.models.first?.modelId, "nano-banana")
        let lib = try await gated.fetchMediaLibrary(environmentId: envID, query: MediaLibraryQuery())
        XCTAssertEqual(lib.items.first?.id, "m1")
        let saved = try await gated.updateMediaLibraryItem(environmentId: envID, itemId: "m1", saved: true)
        XCTAssertTrue(saved.saved)
        try await gated.deleteMediaLibraryItem(environmentId: envID, itemId: "m1")
        let gen = try await gated.generateMedia(environmentId: envID, request: .generateImage(MediaGenerateImageArgs(prompt: "Goat", model: "nano-banana")))
        XCTAssertEqual(gen.libraryItemId, "m2")
        let up = try await gated.uploadMediaInput(environmentId: envID, data: Data([1, 2, 3]), mimeType: "image/png")
        XCTAssertEqual(up.path, "/tmp/input.png")
    }

    // MARK: - 7. Decisions, MCP Apps (Loopback HTTP + Unwrap), Board (v2 Wire), Agents & Background Work

    func testDecisionsMcpAppBoardAgentsAndBackgroundWorkMatchRustContracts() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        let futureExpiresMs = UInt64((Date().timeIntervalSince1970 + 600) * 1000)
        bridge.rpcResponder = { method, paramsJSON in
            let parsed = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "create_side_chat":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["threadId": "thr-side-7", "title": "Quick check"]), nil)
            case "get_turn_item":
                // Real `TurnItemBody::DynamicTool` uses `"input"` and `"output"`.
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "turnItem": [
                        "itemId": "item-1",
                        "body": [
                            "type": "dynamic_tool",
                            "input": ["k": "v"],
                            "output": ["ok": true],
                        ],
                    ],
                ]), nil)
            case "mcp_app_request":
                // Real `CommandValue.mcpToolInfo` wrapper!
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "mcpToolInfo": [
                        "callable": true,
                        "readOnly": true,
                        "tool": ["name": "chart", "description": "Render chart"],
                    ],
                ]), nil)
            case "create_asset_url":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "assetUrl": [
                        "relativeUrl": "/api/assets/tok-mcp/index.html",
                        "expiresAt": futureExpiresMs,
                    ],
                ]), nil)
            case "subscribe_board":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "boardSubscription": [
                        "boardId": "brd_real_1",
                        "afterSeq": 1,
                        "summary": ["boardId": "brd_real_1", "title": "TF2 Board", "highWater": 1],
                    ],
                ]), nil)
            case "board_action":
                let actionObj = parsed["action"] as? [String: Any]
                let op = (actionObj?["action"] as? String) ?? ""
                switch op {
                case "list_for_thread":
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "boardAction": [
                            "action": "list_for_thread",
                            "result": [
                                "threadId": Self.threadID,
                                "boards": [[
                                    "summary": ["boardId": "brd_real_1", "title": "TF2 Board", "highWater": 1],
                                    "membership": ["memberId": "m1", "alias": "owner"],
                                ]],
                            ],
                        ],
                    ]), nil)
                case "read":
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "boardAction": [
                            "action": "read",
                            "result": [
                                "highWater": 1,
                                "events": [["eventId": "ev-1", "seq": 1, "kind": "progress", "text": "Initial post", "authorMemberId": "m1"]],
                            ],
                        ],
                    ]), nil)
                case "members":
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "boardAction": [
                            "action": "members",
                            "result": [
                                "members": [["memberId": "m1", "alias": "owner", "status": "working"]],
                                "channels": [["name": "main"]],
                            ],
                        ],
                    ]), nil)
                case "post":
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "boardAction": [
                            "action": "post",
                            "result": [
                                "event": ["eventId": "ev-9", "seq": 9, "kind": "done", "text": "Ready for merge", "authorMemberId": "m1"],
                            ],
                        ],
                    ]), nil)
                default:
                    return (true, LiveGoatCoreClientProjections.encodeJSON(["boardAction": ["action": op, "result": [:]]]), nil)
                }
            default:
                return (true, "{}", nil)
            }
        }
        bridge.penHttpFetchHandler = { _, _ in
            PenHttpBinaryResponse(status: 200, contentType: "text/html; charset=utf-8", data: Data("<html><body>ok-mcp</body></html>".utf8))
        }

        // P1-4: Agents & Background Work emit real projected child threads, native subagents, and background tasks.
        let agentStream = gated.subscribeThreadAgents(environmentID: envID, threadID: threadID)
        var firstRoster: ThreadAgentRoster?
        for try await roster in agentStream {
            firstRoster = roster
            break
        }
        XCTAssertEqual(firstRoster?.agents.count, 2)
        XCTAssertTrue(firstRoster?.agents.contains(where: { $0.id == "thr-child-1" && $0.origin == .appOwned }) == true)
        XCTAssertTrue(firstRoster?.agents.contains(where: { $0.id == "sub-native-1" && $0.origin == .providerNative }) == true)

        let bgStream = gated.subscribeThreadBackgroundWork(environmentID: envID, threadID: threadID)
        var firstBg: ThreadBackgroundWork?
        for try await bg in bgStream {
            firstBg = bg
            break
        }
        XCTAssertEqual(firstBg?.parentBusy, true)
        XCTAssertEqual(firstBg?.items.count, 3)

        // P0-2: `stopThreadAgent` sends closed `StopAgentTarget` array (`targets: [{ kind, driver, subagentId, expectedRunId }]`).
        try await gated.stopThreadAgent(environmentID: envID, target: .agent(threadID: threadID, subagentID: "sub-native-1"))
        let stopCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "stop_agents" })
        let stopParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(stopCall.paramsJSON))
        let targets = try XCTUnwrap(stopParams["targets"] as? [[String: Any]])
        XCTAssertEqual(targets.first?["kind"] as? String, "native")
        XCTAssertEqual(targets.first?["driver"] as? String, "antigravity")
        XCTAssertEqual(targets.first?["subagentId"] as? String, "sub-native-1")
        XCTAssertEqual(targets.first?["expectedRunId"] as? String, "run-parent-1")
        XCTAssertNil(stopParams["subagentId"])
        XCTAssertNil(stopParams["scope"])

        // P0-4: MCP App unwraps `mcpToolInfo`, reads `input`/`output`, and serves asset over `http://127.0.0.1`.
        let mcpData = try await gated.mcpAppRequest(
            GoatMcpAppTarget(threadID: threadID, itemID: "item-1", environmentID: envID),
            .toolInfo(name: "chart")
        )
        let mcpJSON = try XCTUnwrap(try JSONSerialization.jsonObject(with: mcpData) as? [String: Any])
        XCTAssertEqual(mcpJSON["callable"] as? Bool, true)
        XCTAssertEqual(mcpJSON["readOnly"] as? Bool, true)
        XCTAssertNotNil(mcpJSON["tool"])

        let mcpAsset = try await gated.mcpAppAssetURL(threadID: threadID, environmentID: envID, attachmentID: "att-1")
        XCTAssertTrue(ThreadMcpAppDocument.acceptsAsset(mcpAsset.url, allowsInlineDocument: false))
        XCTAssertEqual(mcpAsset.url.scheme, "http")
        XCTAssertEqual(mcpAsset.url.host, "127.0.0.1")
        XCTAssertEqual(mcpAsset.expiresAt.timeIntervalSince1970, Double(futureExpiresMs) / 1000.0, accuracy: 1.0)
        // Verify loopback HTTP server actually serves the asset with `?goat-color-scheme=dark`!
        let themedURL = ThreadMcpAppDocument.frameURL(mcpAsset.url, dark: true)
        let (servedData, servedResp) = try await URLSession.shared.data(from: themedURL)
        XCTAssertEqual((servedResp as? HTTPURLResponse)?.statusCode, 200)
        XCTAssertEqual(String(decoding: servedData, as: UTF8.self), "<html><body>ok-mcp</body></html>")

        let mcpTool = try await gated.mcpAppToolCall(threadID: threadID, environmentID: envID, itemID: "item-1", runID: nil)
        XCTAssertNotNil(mcpTool.arguments)
        XCTAssertNotNil(mcpTool.result)

        // P0-3 & P1-1: Board uses `list_for_thread` + `subscribe_board` (no `clientRequestId`) + nested `input` + `board_update`.
        let boardService = gated.makeThreadBoardService()
        let boardSnap = try await boardService.fetchBoard(threadID: HostScopedThreadID.format(environmentID: envID, threadID: threadID))
        XCTAssertEqual(boardSnap.boardID, "brd_real_1")
        XCTAssertEqual(boardSnap.posts.first?.id, "ev-1")
        XCTAssertEqual(boardSnap.members.first?.id, "m1")

        let subBoardCall = try XCTUnwrap(bridge.recordedRPCs.first { $0.method == "subscribe_board" })
        XCTAssertNil(subBoardCall.clientRequestID)

        let post = try await boardService.postMessage(
            boardID: "brd_real_1",
            draft: ThreadBoardPostDraft(body: "Ready for merge", kind: .done),
            clientRequestID: "req-post-9"
        )
        XCTAssertEqual(post.id, "ev-9")
        let postCall = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "board_action" })
        let postParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(postCall.paramsJSON))
        XCTAssertNil(postParams["boardId"])
        let postAction = try XCTUnwrap(postParams["action"] as? [String: Any])
        XCTAssertEqual(postAction["action"] as? String, "post")
        let postInput = try XCTUnwrap(postAction["input"] as? [String: Any])
        XCTAssertEqual(postInput["boardId"] as? String, "brd_real_1")
        XCTAssertEqual(postInput["clientRequestId"] as? String, "req-post-9")

        // Verify live `HostFrame::BoardUpdate` push frame delivers `.postUpserted`.
        let updateStream = await boardService.subscribeUpdates(boardID: "brd_real_1")
        let activeSocketID = bridge.openedSockets.last?.socketID ?? socketID
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "board_update",
            "boardId": "brd_real_1",
            "update": [
                "type": "event",
                "event": ["eventId": "ev-live-2", "seq": 2, "kind": "progress", "text": "Pushed live", "authorMemberId": "m1"],
            ],
        ]))
        var sawLivePush = false
        for await upd in updateStream {
            if case .postUpserted(let p) = upd, p.id == "ev-live-2" {
                sawLivePush = true
                break
            }
        }
        XCTAssertTrue(sawLivePush)
    }

    // MARK: - 8. Route Registration Coverage Audit

    @MainActor
    func testAppShellRegistersAllShippedLiveRoutes() async throws {
        let (bootstrap, gated, _, _, _, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        let workspace = WorkspaceViewModel(client: gated, identity: .current())
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)

        var expectedLiveRoutes: [GoatRouteName] = [
            .settings,
            .settingsEnvironments,
            .settingsEnvironmentDetail,
            .settingsEnvironmentNew,
            .settingsProviderAccounts,
            .settingsScheduledTasks,
            .settingsScheduledTaskNew,
            .settingsScheduledTaskEdit,
            .settingsThreads,
            .settingsUsage,
            .settingsDiagnostics,
            .settingsHubNodes,
            .settingsGoatBot,
            .settingsChannels,
            .settingsConnectors,
            .settingsAgentApprovals,
            .settingsDecisionInbox,
            .decisions,
            .mediaStudio,
            .pullRequests,
            .pullRequest,
            .threadPullRequests,
            .gitOverview,
            .gitCommit,
            .gitBranches,
            .gitConfirm,
            .threadReview,
            .threadReviewComment,
            .threadFiles,
            .projectFiles,
            .threadFile,
            .threadTerminal,
            .threadAgents,
            .threadBackgroundWork,
            .threadSettingsSheet,
            .threadModelPicker,
            .threadQueue,
            .addProject,
            .addProjectNew,
            .addProjectLocal,
            .addProjectRepository,
            .addProjectDestination,
            .connections,
            .connectionsNew,
            .pair,
        ]
        #if os(iOS)
        expectedLiveRoutes.append(.settingsNotifications)
        #endif
        for route in expectedLiveRoutes {
            XCTAssertTrue(workspace.navigator.canOpen(route), "Route \(route.rawValue) must be registered in GoatAppDestinations")
        }
    }
}
