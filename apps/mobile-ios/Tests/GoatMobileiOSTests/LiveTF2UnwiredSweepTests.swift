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

    // MARK: - Test Harness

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

        // Simulate phone_hello + projects + settings + fleet + inbox frames on the live socket.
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
            ]],
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: projectsFrame)

        let cardFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_changed",
            "card": [
                "threadId": threadID,
                "projectId": "proj-goat",
                "title": "TF2 Sweep Thread",
                "workspaceRoot": "/Users/jun/Developer/goat",
                "currentBranch": "goat2",
                "status": "running",
                "updatedAt": "2026-12-20T06:00:00Z",
            ],
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: cardFrame)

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

        let fleetFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "fleet",
            "homeNodeId": "node-mac-studio",
            "machines": [
                ["nodeId": "node-mac-studio", "name": "Mac Studio", "online": true, "isHub": true, "transport": "pen-direct"],
                ["nodeId": "node-mac-mini", "name": "Mac mini", "online": true, "isHub": false, "transport": "pen-relay", "removable": true],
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

        // Every live optional capability protocol must conform on ALL THREE layers (zero dropped conformances).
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

    // MARK: - 2. Settings Host (Notifications, Thread Settings, Usage, Hub Nodes)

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

        let threadSettings = try await gated.loadThreadServerSettings(environmentID: envID)
        XCTAssertTrue(threadSettings.autoResumeLimitedThreads)
        XCTAssertTrue(threadSettings.snoozeLimitedThreads)
        XCTAssertFalse(threadSettings.autoSettleOnMerge)
        XCTAssertEqual(threadSettings.autoSettleAfterDays, 7)

        try await gated.updateThreadServerSettings(
            environmentID: envID,
            patch: SettingsThreadServerSettingsPatch(autoResumeLimitedThreads: false, autoSettleOnMerge: true)
        )
        let afterUpdate = try await gated.loadThreadServerSettings(environmentID: envID)
        XCTAssertFalse(afterUpdate.autoResumeLimitedThreads)
        XCTAssertTrue(afterUpdate.autoSettleOnMerge)
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "update_settings" }.count, 2)
    }

    func testClientUsageServiceQueriesLiveUsageLedger() async throws {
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
        XCTAssertEqual(envRecord.totals.totalTokens, 143_000)
        XCTAssertEqual(envRecord.totals.costUsd, 2.45, accuracy: 0.001)
        XCTAssertEqual(envRecord.providers.count, 2)
        XCTAssertEqual(envRecord.models.first?.model, "gpt-6.1")
        XCTAssertEqual(envRecord.daily.first?.key, "2026-12-20")
        XCTAssertEqual(envRecord.hourly.count, 1)
    }

    @MainActor
    func testLiveSettingsHubNodesServiceReadsFleetAndDispatchesActions() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        bridge.rpcResponder = { _, _ in (true, "{}", nil) }

        let hubService = LiveSettingsHubNodesService(client: gated) {
            [SettingsMachineRecord(id: self.envID, label: "Mac Studio", status: .online)]
        }
        let snap = try await hubService.loadSnapshot(hubID: envID, hubLabel: "Mac Studio", hubConnected: true)
        XCTAssertTrue(snap.supportsDeviceList)
        XCTAssertNil(snap.openCodexLinkError)
        XCTAssertEqual(snap.nodes.count, 2)
        XCTAssertEqual(snap.nodes.last?.id, "node-mac-mini")

        try await hubService.checkNode(hubID: envID, nodeID: "node-mac-mini")
        try await hubService.setChildOptIn(hubID: envID, nodeID: "node-mac-mini", enabled: true)
        try await hubService.removeNode(hubID: envID, nodeID: "node-mac-mini")
        try await hubService.refreshDisposableMachines(hubID: envID)
        try await hubService.dismissNotice(hubID: envID, noticeID: "offer-1")

        let methods = Set(bridge.recordedRPCs.map(\.method))
        XCTAssertTrue(methods.contains("retry_machine"))
        XCTAssertTrue(methods.contains("set_machine_enabled"))
        XCTAssertTrue(methods.contains("forget_machine"))
        XCTAssertTrue(methods.contains("opencodex_sync"))
        XCTAssertTrue(methods.contains("dismiss_dev_import_offer"))
    }

    // MARK: - 3. Files (`FilesScope`) & Terminal (Streaming, Resize, Launcher)

    func testFilesScopeAndTerminalLiveOperationsThroughWrappedClient() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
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
                    "terminal": ["terminalId": "term-live-1", "cwd": "/Users/jun/Developer/goat", "status": "running", "cols": 80, "rows": 24, "title": "zsh"],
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
        let matches = try await gated.searchFiles(scope: scope, query: "App", limit: 10)
        XCTAssertEqual(matches.first?.path, "Sources/App.swift")
        let kind = try await gated.fileKind(scope: scope, path: "Sources/Features")
        XCTAssertEqual(kind, .directory)
        try await gated.createDirectory(scope: scope, path: "Sources/NewDir")
        let assetURL = try await gated.fileAssetURL(scope: scope, path: "diagram.png")
        XCTAssertTrue(FileManager.default.fileExists(atPath: assetURL.path))
        try? FileManager.default.removeItem(at: assetURL)

        // Terminal access, open with initialInput, resize, output stream & launcher
        let access = try await gated.terminalAccess(environmentID: envID)
        XCTAssertTrue(access.canRead)
        XCTAssertTrue(access.canOperate)
        XCTAssertTrue(access.isMac)

        let opened = try await gated.openTerminal(
            environmentID: envID,
            threadID: threadID,
            terminalID: "term-live-1",
            cwd: "/Users/jun/Developer/goat",
            initialInput: "echo hi\n"
        )
        XCTAssertEqual(opened.activeSessionID, "term-live-1")
        XCTAssertTrue(bridge.rawFramesSent.contains { $0.text.contains("terminal_input") && $0.text.contains("echo hi") })

        let resized = try await gated.resizeTerminal(sessionID: "term-live-1", cols: 120, rows: 40)
        XCTAssertEqual(resized.dimensions.cols, 120)
        XCTAssertEqual(resized.dimensions.rows, 40)
        XCTAssertTrue(bridge.rawFramesSent.contains { $0.text.contains("terminal_resize") })

        let stream = try await gated.subscribeTerminalOutput(sessionID: "term-live-1")
        let activeSocketID = bridge.openedSockets.last?.socketID ?? socketID
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "terminal_output",
            "terminalId": "term-live-1",
            "data": "hello-pty\r\n",
        ]))
        var receivedText = ""
        for try await chunk in stream {
            receivedText = String(decoding: chunk, as: UTF8.self)
            break
        }
        XCTAssertEqual(receivedText, "hello-pty\r\n")

        let launcher = try await gated.loadTerminalLauncherSnapshot()
        XCTAssertEqual(launcher.machines.first?.id, envID)
        XCTAssertEqual(launcher.executionConfig.defaultExecutionMachineSetting, "hub")

        let createdBackingID = try await gated.createTerminalBackingThread(CreateTerminalBackingThreadRequest(
            environmentId: envID,
            threadId: "thr-new",
            projectId: "proj-goat",
            modelSelection: TerminalLauncherModelSelection(instanceId: "codex-1", model: "gpt-6.1")
        ))
        XCTAssertEqual(createdBackingID, "thr-backing-99")
    }

    // MARK: - 4. Git & Review

    func testGitAndReviewLiveOperationsThroughWrappedClient() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        let activeSocketID = bridge.openedSockets.last?.socketID ?? socketID
        let envIDLocal = envID
        let threadIDLocal = threadID
        bridge.rpcResponder = { method, _ in
            switch method {
            case "git_status":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "gitStatus": [
                        "isRepo": true,
                        "branch": "goat2_ios_tf2_d_unwired_sweep",
                        "aheadCount": 1,
                        "behindCount": 0,
                        "hasWorkingTreeChanges": true,
                        "workingTree": ["files": [["path": "README.md", "insertions": 4, "deletions": 1]]],
                        "repository": "goat-si/goat",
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
                bridge.emitInboundFrame(environmentID: envIDLocal, socketID: activeSocketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                    "type": "git_action_progress",
                    "threadId": threadIDLocal,
                    "kind": "phase_started",
                    "label": "Committing",
                ]))
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "gitAction": ["summary": "Committed changes"],
                ]), nil)
            case "vcs_diff":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "from": "HEAD",
                    "to": "WORKTREE",
                    "files": [["path": "README.md", "additions": 4, "deletions": 1]],
                ]), nil)
            case "vcs_patch":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["patch": "+hello\n"]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let ref = GoatThreadRef(environmentId: envID, threadId: threadID)
        let status = try await gated.loadThreadGitStatus(thread: ref)
        XCTAssertEqual(status.refName, "goat2_ios_tf2_d_unwired_sweep")
        XCTAssertEqual(status.workingTreeFiles.count, 1)

        let branches = try await gated.loadThreadGitBranches(thread: ref, cursor: nil)
        XCTAssertEqual(branches.branches.count, 2)

        let outcome = try await gated.runThreadGitAction(
            thread: ref,
            input: ThreadGitActionRequest(action: .commit, commitMessage: "test"),
            onProgress: { _ in }
        )
        XCTAssertEqual(outcome.summary, "Committed changes")

        _ = try await gated.pullThreadGitBranch(thread: ref)
        _ = try await gated.createThreadGitBranch(thread: ref, branchName: "feat/demo")
        _ = try await gated.checkoutThreadGitBranch(thread: ref, branchName: "goat2")
        _ = try await gated.createThreadGitWorktree(thread: ref, input: ThreadGitCreateWorktreeInput(baseBranch: "goat2", newBranch: "wt/1"))
        _ = try await gated.linkThreadPullRequest(thread: ref, reference: "goat-si/goat#7000")
        _ = try await gated.setThreadPullRequestWatch(thread: ref, url: "https://github.com/goat-si/goat/pull/7000", watching: true)
        _ = try await gated.unlinkThreadPullRequest(thread: ref, url: "https://github.com/goat-si/goat/pull/7000")

        try await gated.appendReviewCommentDraft(thread: ref, formattedComment: "Nit: rename helper")
        let review = try await gated.loadThreadReview(thread: ref)
        XCTAssertEqual(review.sections.count, 1)
        XCTAssertGreaterThanOrEqual(review.pendingReviewCommentCount, 1)
    }

    // MARK: - 5. Pull Requests V2 & Routing Verification

    func testPullRequestsV2AndRoutingVerificationThroughWrappedClient() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        let prObj: [String: Any] = [
            "number": 7001,
            "repository": "goat-si/goat",
            "title": "Wire all iOS live surfaces",
            "url": "https://github.com/goat-si/goat/pull/7001",
            "state": "open",
            "headBranch": "goat2_ios_tf2_d_unwired_sweep",
            "baseBranch": "goat2",
            "headSha": "deadbeef",
            "additions": 120,
            "deletions": 10,
            "changedFiles": 5,
            "body": "Full sweep",
            "checks": [["id": "c1", "name": "swift test", "status": "completed", "conclusion": "success"]],
        ]
        let prListJSON = LiveGoatCoreClientProjections.encodeJSON(["pullRequestList": ["pullRequests": [prObj]]])
        let prDetailJSON = LiveGoatCoreClientProjections.encodeJSON(["pullRequestDetail": prObj])
        let threadPRJSON = LiveGoatCoreClientProjections.encodeJSON(["threadPullRequest": ["linkedPullRequests": [prObj]]])
        let linkedThreadsJSON = LiveGoatCoreClientProjections.encodeJSON([
            "pullRequestLinkedThreads": ["threads": [["threadId": threadID, "title": "TF2"]]],
        ])

        bridge.rpcResponder = { method, _ in
            switch method {
            case "pull_request_list":
                return (true, prListJSON, nil)
            case "pull_request_get":
                return (true, prDetailJSON, nil)
            case "pull_request_timeline":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestTimeline": [
                        "comments": [["id": "cm-1", "body": "LGTM", "kind": "issue-comment"]],
                        "commits": [["oid": "abc123", "messageHeadline": "feat: wire"]],
                    ],
                ]), nil)
            case "pull_request_diff":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestDiff": [
                        "headSha": "deadbeef",
                        "files": [["path": "Sources/A.swift", "status": "modified", "additions": 10, "deletions": 2, "hunks": []]],
                    ],
                ]), nil)
            case "pull_request_viewed_files":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["pullRequestViewedFiles": ["paths": ["Sources/A.swift"]]]), nil)
            case "pull_request_linked_threads":
                return (true, linkedThreadsJSON, nil)
            case "pull_request_reply_thread":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["comment": ["id": "rep-1", "body": "Done"]]), nil)
            case "pull_request_set_thread_resolution":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["thread": ["id": "rt-1", "isResolved": true]]), nil)
            case "pull_request_label_candidates":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["pullRequestLabelCandidates": ["labels": [["name": "ios", "color": "007aff"]]]]), nil)
            case "pull_request_reviewer_candidates":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["pullRequestReviewerCandidates": ["reviewers": [["id": "u1", "login": "jun"]]]]), nil)
            case "thread_pull_request":
                return (true, threadPRJSON, nil)
            case "forge_providers":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "forgeProviders": ["providers": [["provider": "github", "host": "github.com", "accountId": "jun-gh"]]],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let target = GoatPullRequestTarget(environmentId: envID, projectId: "proj-goat", repository: "goat-si/goat", number: 7001, host: "github.com")
        let list = try await gated.loadPullRequestList(request: PullRequestListRequest(environmentId: envID, controls: .defaultControls))
        XCTAssertEqual(list.items.first?.number, 7001)

        let detail = try await gated.loadPullRequestDetailV2(target: target)
        XCTAssertEqual(detail.checks.first?.name, "swift test")

        let activity = try await gated.loadPullRequestActivity(target: target)
        XCTAssertEqual(activity.comments.count, 1)
        XCTAssertEqual(activity.commits.count, 1)

        let diff = try await gated.loadPullRequestDiff(target: target, commit: nil, cursor: nil)
        XCTAssertEqual(diff.files.first?.summary.path, "Sources/A.swift")

        let viewed = try await gated.setPullRequestFilesViewed(target: target, updates: ["Sources/A.swift": true])
        XCTAssertTrue(viewed.contains("Sources/A.swift"))

        let linked = try await gated.loadPullRequestLinkedThreads(target: target)
        XCTAssertEqual(linked.first?.id, threadID)

        _ = try await gated.runPullRequestAction(target: target, action: .ready)
        _ = try await gated.updatePullRequest(target: target, update: PullRequestFieldUpdate(title: "Updated"))
        try await gated.postPullRequestComment(target: target, body: "Ship it")
        let reply = try await gated.replyToPullRequestThread(target: target, threadID: "rt-1", body: "Fixed")
        XCTAssertEqual(reply.body, "Done")
        let resolved = try await gated.setPullRequestThreadResolution(target: target, threadID: "rt-1", resolved: true)
        XCTAssertTrue(resolved.isResolved)
        try await gated.setPullRequestReaction(target: target, subjectID: "cm-1", content: .rocket, reacted: true)
        let labelCandidates = try await gated.loadPullRequestLabelCandidates(target: target)
        XCTAssertEqual(labelCandidates.labels.first?.name, "ios")
        let appliedLabels = try await gated.setPullRequestLabels(target: target, labels: ["ios"], applied: true)
        XCTAssertEqual(appliedLabels.first?.name, "ios")
        let reviewers = try await gated.loadPullRequestReviewerCandidates(target: target, query: "jun")
        XCTAssertEqual(reviewers.reviewers.first?.login, "jun")
        try await gated.requestPullRequestReviewers(target: target, reviewers: [PullRequestReviewerInput(id: "u1")], requested: true)

        let threadPRs = try await gated.loadThreadLinkedPullRequests(thread: GoatThreadRef(environmentId: envID, threadId: threadID))
        XCTAssertEqual(threadPRs.first?.number, 7001)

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
                    "libraryItemId": "m2", "url": "/api/media-gen/file/m2.png",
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
        let dl = try await gated.downloadMediaFile(environmentId: envID, path: "/api/media-gen/file/m2.png", fileName: "m2.png", mimeType: "image/png")
        XCTAssertTrue(FileManager.default.fileExists(atPath: dl.localFileURL.path))
        try? FileManager.default.removeItem(at: dl.localFileURL)
    }

    // MARK: - 7. Decisions, MCP Apps, Thread Board, Side Chat, Agents, Background Work & Folder Browsing

    func testDecisionsMcpAppBoardSideChatAgentsAndFolderBrowsing() async throws {
        let (bootstrap, gated, _, _, bridge, tempDir) = try await Self.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: tempDir) }

        bridge.rpcResponder = { method, _ in
            switch method {
            case "create_side_chat":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["threadId": "thr-side-7", "title": "Quick check"]), nil)
            case "get_turn_item":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "turnItem": ["output": "Full kept output", "arguments": ["k": "v"], "result": ["ok": true]],
                ]), nil)
            case "mcp_app_request":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["ok": true, "value": 42]), nil)
            case "create_asset_url":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["assetUrl": ["relativeUrl": "/api/assets/tok-mcp/index.html"]]), nil)
            case "board_action":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["event": ["eventId": "ev-9", "seq": 9]]), nil)
            case "browse_directory":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "directoryBrowse": [
                        "parentPath": "/Users/jun/Developer",
                        "entries": [["name": "goat", "fullPath": "/Users/jun/Developer/goat"]],
                    ],
                ]), nil)
            case "create_directory":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["directoryCreated": ["fullPath": "/Users/jun/Developer/new-repo"]]), nil)
            default:
                return (true, "{}", nil)
            }
        }
        bridge.penHttpFetchHandler = { _, _ in
            PenHttpBinaryResponse(status: 200, contentType: "text/html", data: Data("<html>ok</html>".utf8))
        }

        // Decisions (`DecisionHistoryClientCalls`)
        let decisions = try await gated.decisionHistoryItems(environmentID: envID, includeClosed: false, limit: 50)
        XCTAssertEqual(decisions.items.first?.id, "dec-42")
        XCTAssertEqual(decisions.items.first?.recommendedOptionID, "opt-yes")

        // Side Chat & Kept Item Output
        let sideChat = try await gated.startSideChat(threadID: HostScopedThreadID.format(environmentID: envID, threadID: threadID), prompt: "Explain this diff")
        XCTAssertTrue(sideChat.id.contains("thr-side-7"))
        let kept = try await gated.loadKeptItemOutput(threadID: HostScopedThreadID.format(environmentID: envID, threadID: threadID), itemID: "item-1")
        XCTAssertEqual(kept, "Full kept output")

        // Thread Agents & Background Work
        let canStop = try await gated.canStopThreadAgents(environmentID: envID)
        XCTAssertTrue(canStop)
        try await gated.stopThreadAgent(environmentID: envID, target: .agent(threadID: threadID, subagentID: "sub-1"))
        try await gated.interruptThreadTurn(environmentID: envID, threadID: threadID)

        // MCP App (`GoatCoreMcpAppClient`)
        let mcpData = try await gated.mcpAppRequest(
            GoatMcpAppTarget(threadID: threadID, itemID: "item-1", environmentID: envID),
            .toolInfo(name: "chart")
        )
        XCTAssertFalse(mcpData.isEmpty)
        let mcpAsset = try await gated.mcpAppAssetURL(threadID: threadID, environmentID: envID, attachmentID: "att-1")
        XCTAssertTrue(FileManager.default.fileExists(atPath: mcpAsset.url.path))
        try? FileManager.default.removeItem(at: mcpAsset.url)
        let mcpTool = try await gated.mcpAppToolCall(threadID: threadID, environmentID: envID, itemID: "item-1", runID: nil)
        XCTAssertNotNil(mcpTool.arguments)
        XCTAssertNotNil(mcpTool.result)

        // Thread Board (`GoatThreadBoardProviding`)
        let boardService = gated.makeThreadBoardService()
        let boardSnap = try await boardService.fetchBoard(threadID: HostScopedThreadID.format(environmentID: envID, threadID: threadID))
        XCTAssertFalse(boardSnap.boardID.isEmpty)
        let post = try await boardService.postMessage(
            boardID: boardSnap.boardID,
            draft: ThreadBoardPostDraft(body: "Ready for merge", kind: .done),
            clientRequestID: UUID().uuidString
        )
        XCTAssertEqual(post.id, "ev-9")
        let resolvedPost = try await boardService.resolvePost(boardID: boardSnap.boardID, postID: "ev-9")
        XCTAssertTrue(resolvedPost.isResolved)

        // Folder Browsing (`LiveProjectFolderBrowsingClient`)
        let folderClient = LiveProjectFolderBrowsingClient(client: gated)
        let listing = try await folderClient.browse(environmentID: envID, partialPath: "/Users/jun/Developer/")
        XCTAssertEqual(listing.entries.first?.name, "goat")
        let createdFolder = try await folderClient.createFolder(environmentID: envID, parentPath: "/Users/jun/Developer", name: "new-repo")
        XCTAssertEqual(createdFolder, "new-repo")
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
