import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 lane 1: scheduled tasks, Dreaming access, Memory editing, decisions gaps, snooze presets, settings,
/// usage, search and thread status parity.
final class Build23SchedMemSettingsTests: XCTestCase {
    static func makeLiveClient(
        envID: String,
        scopes: [String] = ["orchestration:read", "orchestration:operate", "settings:write", "memory:read", "memory:write"],
        direct: [String] = []
    ) async -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.b23l1.\(UUID().uuidString)")
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: envID, nodeID: "ab23cd45ef67gh23ij45kl67mn", displayName: "Mac Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=", relays: ["https://relay.example"], direct: direct,
            hostAddress: "studio.local", routeKindRaw: "penRelay"
        )])
        let client = LiveGoatCoreClient(
            bridge: bridge, machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000, enableNetworkMonitor: false
        )
        client.workspaceBurstCoalesceNanoseconds = 0
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: "sock-1", state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        await emit(bridge, client, envID, [
            "type": "phone_hello", "environmentId": envID, "label": "Mac Studio", "trustLevel": "owner", "scopes": scopes,
            "capabilities": ["host_memory", "host_memory_settings"],
            "hello": ["capabilities": ["host_memory", "host_memory_settings"]],
        ])
        return (client, bridge)
    }

    static func emit(_ bridge: FakeNativeClientBridge, _ client: LiveGoatCoreClient, _ envID: String, _ frame: [String: Any]) async {
        bridge.emitInboundFrame(environmentID: envID, socketID: "sock-1", rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame))
        await client.waitForDrainIdle()
    }

    static func taskRow(_ overrides: [String: Any] = [:]) -> [String: Any] {
        var row: [String: Any] = [
            "scheduledTaskId": "sched-1", "projectId": "proj-1", "title": "Morning report", "prompt": "Summarise the open pull requests.",
            "enabled": true, "boundThreadId": "thr-9", "freshSession": false,
            "schedule": ["type": "interval", "everyMs": 3_600_000],
            "notificationPolicy": "important_updates", "lastRunStatus": "never",
        ]
        for (key, value) in overrides { row[key] = value }
        return row
    }

    // MARK: I2 / I3 / I4: scheduled task decoding

    func testScheduledTaskDecodesPromptPolicyAndThread() throws {
        let task = try LiveGoatCoreClient.decodeScheduledTask(Self.taskRow())
        XCTAssertEqual(task.prompt, "Summarise the open pull requests.")
        XCTAssertEqual(task.notificationPolicy, "important_updates")
        XCTAssertEqual(task.threadID, "thr-9")
        XCTAssertNil(task.webhook, "Only webhook tasks have webhook details")
    }

    func testScheduledTaskDecodesWebhookAddressAndSignature() throws {
        let signed = try LiveGoatCoreClient.decodeScheduledTask(Self.taskRow([
            "schedule": ["type": "webhook", "signature": ["scheme": "github"]],
            "webhookUrl": "https://hooks.example/v1/hooks/sched-1", "webhookAuth": "github",
        ]))
        XCTAssertEqual(signed.webhook?.url, "https://hooks.example/v1/hooks/sched-1")
        XCTAssertEqual(signed.webhook?.signatureConfigured, true)
        let unsigned = try LiveGoatCoreClient.decodeScheduledTask(Self.taskRow([
            "schedule": ["type": "webhook", "signature": NSNull()], "webhookAuth": "url_token", "webhookSignature": "none",
        ]))
        XCTAssertEqual(unsigned.webhook?.signatureConfigured, false)
        XCTAssertNil(unsigned.webhook?.url)
    }

    @MainActor
    func testEditingATaskKeepsItsPromptAndSavesTheNotificationPolicyWithoutAFalseFailure() async throws {
        let envID = "env-b23-sched"
        let (client, bridge) = await Self.makeLiveClient(envID: envID)
        await Self.emit(bridge, client, envID, ["type": "host_status", "mobileRoutineCrud": true])
        bridge.rpcResponder = { method, paramsJSON in
            var row = Self.taskRow()
            if method == "update_scheduled_task" {
                let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
                if let policy = params["notificationPolicy"] { row["notificationPolicy"] = policy }
                return (true, LiveGoatCoreClientProjections.encodeJSON(["scheduledTask": row]), nil)
            }
            return (true, LiveGoatCoreClientProjections.encodeJSON(["scheduledTasks": [row]]), nil)
        }
        let loaded = try await client.loadScheduledTasks(environmentID: envID)
        let task = try XCTUnwrap(loaded.tasks.first)
        let model = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(environmentID: envID, environmentLabel: "Mac Studio", task: task),
            createTask: { try await client.createScheduledTask(environmentID: $0, input: $1) },
            updateTask: { try await client.updateScheduledTask(environmentID: $0, input: $1) },
            rotateWebhookSecret: { try await client.rotateScheduledTaskWebhookSecret(environmentID: $0, taskID: $1) }
        )
        XCTAssertEqual(model.draft.prompt, "Summarise the open pull requests.")
        XCTAssertTrue(model.availableNotificationPolicies.contains(.importantUpdates))
        model.draft.notificationPolicy = GoatScheduledTaskNotificationPolicy.failedRunsOnly.rawValue
        var saved = false
        await model.save { saved = true }
        XCTAssertNil(model.alertError)
        XCTAssertTrue(saved)
        let sent = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "update_scheduled_task" })
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sent.paramsJSON))
        XCTAssertEqual(params["notificationPolicy"] as? String, "failed_runs_only")
        XCTAssertNil(params["prompt"], "An unchanged prompt is never sent back")
    }

    // MARK: I1: Dreaming provider access

    @MainActor
    private func consentModel(_ authorized: [String]) -> SettingsMemoryV2ViewModel {
        SettingsMemoryV2ViewModel(environmentID: "env", dreamConsent: SettingsMemoryV2DreamConsent(
            providers: [
                .init(instanceID: "codex", name: "Codex", canAuthorize: true),
                .init(instanceID: "claudeAgent", name: "Claude Code", canAuthorize: true),
                .init(instanceID: "cursor", name: "Cursor", canAuthorize: false),
            ],
            authorized: authorized
        ))
    }

    @MainActor
    func testEmptyDreamListShowsEveryConnectedProviderAllowed() {
        let model = consentModel([])
        XCTAssertEqual(model.consentRows.map(\.instanceID), ["codex", "claudeAgent"])
        XCTAssertEqual(model.authorizedProviders, ["codex", "claudeAgent"])
    }

    @MainActor
    func testDreamOptOutRulesAreReadAsRulesNotAsProviderNames() {
        let optOut = consentModel(["!codex"])
        XCTAssertEqual(optOut.authorizedProviders, ["claudeAgent"])
        XCTAssertEqual(optOut.consentRows.map(\.instanceID), ["codex", "claudeAgent"])
        let none = consentModel(["!*"])
        XCTAssertEqual(none.authorizedProviders, [])
        XCTAssertEqual(none.consentRows.map(\.instanceID), ["codex", "claudeAgent"])
        let gone = consentModel(["!*", "retired"])
        XCTAssertEqual(gone.consentRows.map(\.name), ["Codex", "Claude Code", "retired"])
        XCTAssertEqual(gone.authorizedProviders, ["retired"])
    }

    @MainActor
    func testTurningProvidersOffNeverSavesAnEmptyList() async throws {
        let machine = SettingsMachineRecord(id: "synthetic-selected-tunnel", label: "Test hub", status: .online)
        let client = PreviewGoatCoreClient()
        try client.setPreviewLegacyMemoryAccess(
            environmentID: machine.id,
            snapshot: .init(authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true)
        )
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": machine.id], machines: [machine], client: client)
        await route.load()
        defer { route.stop() }
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while (route.v2.settingsAccess.unavailableReason != nil || route.v2.dreamConsent?.providers == nil) && ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep Bounded polling of in-process Preview feeds; no child process.
            try await Task.sleep(for: .milliseconds(10))
        }
        await route.v2.setDreamConsent(instanceID: "codex", allowed: false)
        XCTAssertEqual(route.v2.dreamConsent?.authorized, ["!codex"])
        await route.v2.setDreamConsent(instanceID: "claudeAgent", allowed: false)
        XCTAssertEqual(route.v2.dreamConsent?.authorized, ["!codex", "!claudeAgent"])
        XCTAssertEqual(route.v2.authorizedProviders, [])

        // An allowlist written by an older build: turning its last provider off must not reopen every provider.
        try await client.updateMemorySettings(environmentID: machine.id, patch: .init(memoryDreamAuthorizedProviders: ["codex"]))
        let second = ContinuousClock.now.advanced(by: .seconds(5))
        while route.v2.dreamConsent?.authorized != ["codex"] && ContinuousClock.now < second {
            // discipline-allow: test-fixed-sleep Bounded polling of in-process Preview feeds; no child process.
            try await Task.sleep(for: .milliseconds(10))
        }
        await route.v2.setDreamConsent(instanceID: "codex", allowed: false)
        XCTAssertEqual(route.v2.dreamConsent?.authorized, ["!*"])
        await route.v2.setDreamConsent(instanceID: "claudeAgent", allowed: true)
        XCTAssertEqual(route.v2.dreamConsent?.authorized, ["!*", "claudeAgent"])
    }

    // MARK: G3-08: card status

    func testDecisionAndResendRequestsAreInput() {
        for kind in ["question", "decision", "resend"] {
            XCTAssertEqual(LiveGoatCoreClientFrames.resolveThreadListStatus(from: ["status": "needs_you", "needsYou": ["kind": kind]]), .input, kind)
        }
        for kind in ["handoff", "secret", "signin"] {
            XCTAssertEqual(LiveGoatCoreClientFrames.resolveThreadListStatus(from: ["status": "needs_you", "needsYou": ["kind": kind]]), .request, kind)
        }
        XCTAssertEqual(LiveGoatCoreClientFrames.resolveThreadListStatus(from: ["needsYou": ["kind": "approval"]]), .approval)
    }

    // MARK: I9: snooze presets

    func testSnoozeMenuFollowsTheHostSettings() async throws {
        let envID = "env-b23-snooze"
        let (client, bridge) = await Self.makeLiveClient(envID: envID)
        await Self.emit(bridge, client, envID, ["type": "settings", "settings": ["snoozePresets": [
            ["kind": "after", "minutes": 90], ["kind": "at", "day": "monday", "time": "09:00"],
        ]]])
        let presets = try await client.loadThreadListLifecycle(threadIDs: []).presets(forMachine: envID)
        XCTAssertEqual(presets.count, 2)
        let monday = try XCTUnwrap(presets.last { Calendar.current.component(.weekday, from: $0.until) == 2 })
        XCTAssertEqual(Calendar.current.component(.hour, from: monday.until), 9)

        await Self.emit(bridge, client, envID, ["type": "settings", "settings": ["snoozePresets": [[String: Any]]()]])
        let cleared = try await client.loadThreadListLifecycle(threadIDs: []).presets(forMachine: envID)
        XCTAssertTrue(cleared.isEmpty, "A host that offers no presets shows none")
    }

    // MARK: G3-06 / G3-07: machine settings

    func testDirectModeComesFromTheHostAndIsUnknownUntilItReports() async throws {
        let envID = "env-b23-direct"
        let (client, bridge) = await Self.makeLiveClient(envID: envID, direct: ["192.168.0.4:4100"])
        bridge.rpcResponder = { _, _ in (false, nil, "not available") }
        let record = SettingsMachineRecord(id: envID, label: "Mac Studio", status: .online)
        let before = await client.enrichSettingsMachineRecords([record])
        XCTAssertNil(before.first?.directConnection?.directMode, "A saved address says nothing about the host's mode")
        await Self.emit(bridge, client, envID, ["type": "host_status", "lanConnections": ["enabled": true, "mode": "tailnet"]])
        let after = await client.enrichSettingsMachineRecords([record])
        XCTAssertEqual(after.first?.directConnection?.directMode, .tailnet)
    }

    @MainActor
    func testControlsTheHostRefusesFromAPhoneAreReadOnly() async {
        final class Service: SettingsServerControlsServing {
            func loadEnvironments(environmentIDs: [String]) async throws -> [ServerControlsEnvironmentState] {
                [.init(environmentID: "studio", label: "Mac Studio", canWrite: true, settings: .init(finalConfirm: true), capabilities: .goat2Host)]
            }
            func updateSettings(environmentID: String, patch: ServerControlsPatch) async throws -> ServerControlsSettings { .init() }
            func removeComputerUseAllowedApp(environmentID: String, app: String) async throws -> [String] { [] }
            func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot { .init(emergencyStopped: false) }
            func checkFleetUpdates(environmentID: String) async throws -> FleetUpdateCheckSnapshot { throw GoatCoreError.remoteOutdated }
        }
        let model = SettingsServerControlsModel(page: .agentBehavior, environmentIDs: ["studio"], service: Service())
        await model.load()
        XCTAssertTrue(model.canWriteSettings, "The phone holds settings:write")
        XCTAssertTrue(model.isWriteDisabled, "The host still refuses these fields from a phone")
        XCTAssertEqual(model.uniformFinalConfirm, true, "The host's value stays readable")
    }

    // MARK: I8: decisions gaps

    func testDecisionsReportUnreadableThreadsOverflowAndUnlistedRequests() async throws {
        let envID = "env-b23-gaps"
        let (client, bridge) = await Self.makeLiveClient(envID: envID)
        await Self.emit(bridge, client, envID, [
            "type": "card_changed", "card": ["id": "thr-1", "kind": "user", "title": "Build", "status": "needs_you", "openAsks": 2, "updatedAt": "2026-12-22T00:00:00Z"],
        ])
        XCTAssertEqual(client.inboxFeedGaps(environmentIDs: [envID]), [], "Nothing is unlisted before the first complete list")

        await Self.emit(bridge, client, envID, [
            "type": "inbox", "items": [[String: Any]](), "unreadable": ["threadIds": ["thr-8", "thr-9"], "total": 5],
        ])
        let gaps = try XCTUnwrap(client.inboxFeedGaps(environmentIDs: [envID]).first)
        XCTAssertEqual(gaps.unreadableThreadIDs, ["thr-8", "thr-9"])
        XCTAssertEqual(gaps.unreadableTotal, 5)
        XCTAssertEqual(gaps.unlistedRequests, 2)

        let machine = MachineSummary(id: envID, name: "Mac Studio", transportLabel: "", status: .online, activeThreadCount: 0)
        let summary = InboxFeedGapsSummary(gaps: [gaps], machines: [machine], threads: [])
        XCTAssertEqual(summary.threads.map(\.threadID), ["thr-8", "thr-9"].map { "\(envID)::\($0)" })
        XCTAssertEqual(summary.threads.map(\.title), ["Untitled thread", "Untitled thread"])
        XCTAssertEqual(summary.moreLine(locale: Locale(identifier: "en")), "3 more threads could not be read.")
        XCTAssertEqual(summary.unlisted, 2)

        await Self.emit(bridge, client, envID, ["type": "inbox", "items": [[String: Any]](), "unreadable": ["threadIds": ["thr-1"], "total": 1]])
        XCTAssertEqual(client.inboxFeedGaps(environmentIDs: [envID]).first?.unlistedRequests, 0, "An unreadable thread is not counted twice")
    }

    func testOnlyTheLastInboxPartMayCarryUnreadableThreads() async {
        let envID = "env-b23-parts"
        let (client, bridge) = await Self.makeLiveClient(envID: envID)
        let unreadable: [String: Any] = ["threadIds": ["thr-8"], "total": 1]
        func part(_ index: Int, last: Bool, unreadable: [String: Any]? = nil) -> [String: Any] {
            var frame: [String: Any] = ["type": "inbox", "items": [[String: Any]](), "part": ["snapshotId": "s1", "index": index, "last": last]]
            frame["unreadable"] = unreadable
            return frame
        }
        await Self.emit(bridge, client, envID, part(0, last: false, unreadable: unreadable))
        await Self.emit(bridge, client, envID, part(1, last: true))
        XCTAssertEqual(client.inboxFeedGaps(environmentIDs: [envID]), [])
        await Self.emit(bridge, client, envID, part(0, last: false))
        await Self.emit(bridge, client, envID, part(1, last: true, unreadable: unreadable))
        XCTAssertEqual(client.inboxFeedGaps(environmentIDs: [envID]).first?.unreadableTotal, 1)
    }

    // MARK: I12: memory file editor

    @MainActor
    private func memoryRoute(_ client: LiveGoatCoreClient, _ envID: String) -> SettingsMemoryRouteViewModel {
        SettingsMemoryRouteViewModel(
            params: ["environmentId": envID], machines: [SettingsMachineRecord(id: envID, label: "Mac Studio", status: .online)], client: client
        )
    }

    private static func memoryFile(_ content: String, revision: String) -> String {
        LiveGoatCoreClientProjections.encodeJSON(["memoryFile": [
            "path": "work/plan.md", "kind": "page", "content": content, "revision": revision, "bytes": content.utf8.count,
            "updatedAt": "2026-12-22T00:00:00Z", "synced": true, "virtualMerged": false, "conflicts": [String](),
        ]])
    }

    @MainActor
    func testMemoryEditorAsksBeforeShrinkingAndKeepsBothSidesOfAConflict() async throws {
        let envID = "env-b23-mem"
        let (client, bridge) = await Self.makeLiveClient(envID: envID)
        let long = String(repeating: "a", count: 6000)
        let listed = LiveGoatCoreClientProjections.encodeJSON(["memoryFiles": [[
            "path": "work/plan.md", "kind": "page", "bytes": 6, "updatedAt": "2026-12-22T00:00:00Z", "revision": "r2", "synced": true, "virtualMerged": false, "hasConflict": false,
        ]]])
        bridge.rpcStructuredResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "memory_read_file": return (true, Self.memoryFile("theirs", revision: "r2"), nil, nil)
            case "memory_list_files": return (true, listed, nil, nil)
            case "memory_write_file" where params["baseRevision"] as? String == "r1": return (false, nil, "memory_conflict", "The file changed.")
            default:
                return (true, LiveGoatCoreClientProjections.encodeJSON(["memoryEdit": ["path": "work/plan.md", "revision": "r3", "bytes": 5, "created": false]]), nil, nil)
            }
        }
        let route = memoryRoute(client, envID)
        let model = SettingsMemoryFileEditorModel(
            path: "work/plan.md",
            load: { _ in SettingsMemoryFileText(kind: "page", content: long, revision: "r1") },
            save: { try await route.saveFileText(environmentID: envID, path: $0, content: $1, baseRevision: $2, allowShrink: $3) }
        )
        await model.load()
        XCTAssertFalse(model.canSave, "Nothing to save yet")
        model.draft = "mine"
        await model.save()
        XCTAssertTrue(model.confirmsShrink)
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "memory_write_file" })

        await model.save(allowShrink: true)
        XCTAssertEqual(model.conflict, SettingsMemoryFileText(kind: "page", content: "theirs", revision: "r2"))
        XCTAssertEqual(model.draft, "mine")
        XCTAssertFalse(model.isFinished)

        await model.keepMine()
        XCTAssertNil(model.errorMessage)
        XCTAssertTrue(model.isFinished)
        let writes = bridge.recordedRPCs.filter { $0.method == "memory_write_file" }.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) }
        XCTAssertEqual(writes.map { $0["baseRevision"] as? String }, ["r1", "r2"])
        XCTAssertEqual(writes.first?["allowShrink"] as? Bool, true)
        XCTAssertNil(writes.last?["allowShrink"])
    }

    @MainActor
    func testMemoryEditorEnforcesTheSizeLimitAndGuardsUnsavedText() async {
        let model = SettingsMemoryFileEditorModel(
            path: "USER.md", load: { _ in SettingsMemoryFileText(kind: "l1", content: "me", revision: "r1") }, save: { _, _, _, _ in .saved }
        )
        await model.load()
        model.draft = String(repeating: "가", count: 3000)
        XCTAssertTrue(model.isOverCap, "The limit counts bytes")
        XCTAssertFalse(model.canSave)
        model.requestClose()
        XCTAssertTrue(model.confirmsDiscard)
        XCTAssertFalse(model.isFinished)
        XCTAssertFalse(SettingsMemoryFileLimits.isEditable(.init(path: "episodic/2026-12-22.md", title: "", group: .episodic, bytes: 1, updatedAt: "", synced: true)))
    }

    // MARK: G3-12: unreadable usage

    func testUnreadableUsageShowsItsReasonAndNeverHidesAReading() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        func account(_ note: String?, windows: [UsageLimitWindow], age: TimeInterval) -> UsageLimitAccount {
            UsageLimitAccount(
                id: "acct", provider: .codex, name: "Codex", status: windows.isEmpty ? .unknown : .ready, note: note,
                windows: windows, checkedAt: now.addingTimeInterval(-age)
            )
        }
        func environment(_ id: String, _ account: UsageLimitAccount) -> UsageEnvironmentRecord {
            UsageEnvironmentRecord(id: id, label: id, enabled: true, connected: true, limits: [account])
        }
        let broken = environment("a", account("agy is too old", windows: [], age: 5))
        let good = environment("b", account(nil, windows: [UsageLimitWindow(id: "w", label: "5h", usedPercent: 10)], age: 60))
        XCTAssertEqual(pooledUsageAccounts([broken], now: now).first?.unreadableReason, "agy is too old")
        for order in [[broken, good], [good, broken]] {
            let pooled = pooledUsageAccounts(order, now: now)
            XCTAssertEqual(pooled.first?.windows.count, 1)
            XCTAssertNil(pooled.first?.unreadableReason)
        }
    }

    // MARK: B5: search

    func testSearchNamesTheComputersThatDidNotAnswer() async throws {
        let envID = "env-b23-search"
        let (client, bridge) = await Self.makeLiveClient(envID: envID)
        let body: [String: Any] = ["searchThreads": [
            "matches": [[String: Any]](), "total": 0, "hasMore": false, "nextOffset": NSNull(), "truncated": false, "indexComplete": true,
            "unavailableHosts": [["host": "mini", "name": "Mac mini", "reason": "timed_out"], ["host": "air", "name": "Air", "reason": "offline"]],
        ]]
        let reply = LiveGoatCoreClientProjections.encodeJSON(body)
        bridge.rpcResponder = { _, _ in (true, reply, nil) }
        let result = try await client.searchThreadHistory(environmentID: envID, threadID: "thr-1", query: "deploy", scope: .all)
        XCTAssertEqual(result.unavailableHosts.map(\.name), ["Mac mini", "Air"])
        XCTAssertEqual(result.unavailableHosts.map(\.timedOut), [true, false])
        _ = try await client.searchThreads(query: ThreadSearchQuery(query: "deploy", machineID: nil, cursor: nil, limit: 20))
        XCTAssertEqual(client.searchUnavailableHosts(query: " deploy ").map(\.host), ["mini", "air"])
        XCTAssertEqual(client.searchUnavailableHosts(query: "other"), [])
    }

    // MARK: G3-13: refresh providers

    func testRefreshProvidersChecksEveryProviderAndItsModels() async throws {
        let envID = "env-b23-providers"
        let (client, bridge) = await Self.makeLiveClient(envID: envID)
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        try await client.refreshAllProviders(environmentID: envID)
        let sent = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "refresh_providers" })
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sent.paramsJSON))
        XCTAssertEqual(params["refreshModels"] as? Bool, true)
        XCTAssertNil(params["instanceId"])
    }

    // MARK: TS-08: connection line

    func testConnectionLineNamesReconnectingAndSyncing() {
        let en = Locale(identifier: "en")
        func machine(_ status: MachineConnectionStatus) -> MachineSummary {
            MachineSummary(id: "m", name: "Mac Studio", transportLabel: "", status: status, activeThreadCount: 0)
        }
        XCTAssertEqual(ThreadsConnectionStatus.subtitle(active: machine(.connecting), isSyncing: false, locale: en), "Reconnecting to Mac Studio")
        XCTAssertEqual(ThreadsConnectionStatus.subtitle(active: machine(.online), isSyncing: true, locale: en), "Syncing…")
        XCTAssertNil(ThreadsConnectionStatus.subtitle(active: machine(.online), isSyncing: false, locale: en))
    }

    func testCatchUpEndsWithTheHostsMarkerAndRestartsOnANewConnection() async {
        let envID = "env-b23-sync"
        let (client, bridge) = await Self.makeLiveClient(envID: envID)
        XCTAssertTrue(client.isCatchingUp(environmentID: envID))
        await Self.emit(bridge, client, envID, ["type": "cards_caught_up", "cursor": [String: Any]()])
        XCTAssertFalse(client.isCatchingUp(environmentID: envID))
        client.frames.threadList.beginConnection(environmentID: envID, socketID: "sock-2")
        XCTAssertTrue(client.isCatchingUp(environmentID: envID))
    }

    // MARK: C-Gate round 1

    @MainActor
    func testRefreshProvidersIsOfferedOnlyForAPairedMachine() async {
        final class Machines: SettingsMachinesClienting {
            let record: SettingsMachineRecord
            init(record: SettingsMachineRecord) { self.record = record }
            func loadMachines() async throws -> [SettingsMachineRecord] { [record] }
            func removeMachine(id: String) async throws {}
            func reconnectMachine(id: String) async throws -> SettingsMachineRecord { record }
        }
        for paired in [false, true] {
            var record = SettingsMachineRecord(id: "synthetic-selected-tunnel", label: "Test hub", status: .online)
            if paired { record.directConnection = SettingsDirectConnectionInfo(symbol: "wifi", title: "", detail: "", activePathLabel: "") }
            let machine = record
            let model = SettingsMachineDetailViewModel(
                environmentID: machine.id, client: Machines(record: machine), canOpen: { _ in true },
                providerClient: PreviewGoatCoreClient(), scopeMachines: { [machine] }
            )
            await model.load()
            XCTAssertEqual(model.canRefreshProviders, paired)
        }
    }

    private static func memoryEntry(_ path: String, kind: String) -> SettingsMemoryV2FileItem {
        SettingsMemoryV2Builder.toFileItem(GoatCoreMemoryFileEntry(
            path: path, kind: kind, bytes: 1, revision: "r", updatedAt: "2026-12-22T00:00:00Z", synced: true, virtualMerged: false, hasConflict: false
        ))
    }

    func testReadOnlyAndBotMemoryFilesFollowTheHostsKind() {
        XCTAssertFalse(SettingsMemoryFileLimits.isEditable(Self.memoryEntry("bots/ops/episodic/2026-12-22/dev-a.md", kind: "episodic")))
        XCTAssertFalse(SettingsMemoryFileLimits.isEditable(Self.memoryEntry("external/docs/a.md", kind: "external")))
        XCTAssertTrue(SettingsMemoryFileLimits.isEditable(Self.memoryEntry("bots/ops/MEMORY.md", kind: "bot")))
        XCTAssertEqual(SettingsMemoryFileLimits.capBytes(path: "bots/ops/MEMORY.md", kind: "bot"), 8 * 1024)
        XCTAssertEqual(SettingsMemoryFileLimits.capBytes(path: "work/plan.md", kind: "page"), 64 * 1024)
    }

    @MainActor
    func testEditingIsOfferedOnlyWithMemoryWriteAccess() async throws {
        let file = Self.memoryEntry("work/plan.md", kind: "page")
        for (permissions, allowed) in [(["memory:read"], false), (["memory:read", "memory:write"], true)] {
            let machine = SettingsMachineRecord(id: "synthetic-selected-tunnel", label: "Test hub", status: .online)
            let client = PreviewGoatCoreClient()
            try client.setPreviewLegacyMemoryAccess(
                environmentID: machine.id,
                snapshot: .init(authenticated: true, permissions: permissions, proxiedByHub: false, isGoat2Pen: true)
            )
            let route = SettingsMemoryRouteViewModel(params: ["environmentId": machine.id], machines: [machine], client: client)
            await route.load()
            defer { route.stop() }
            XCTAssertTrue(route.v2.online)
            XCTAssertEqual(route.v2.canEdit(file), allowed)
            route.v2.beginEditing(file)
            XCTAssertEqual(route.v2.fileEditor?.path, allowed ? file.path : nil)
        }
    }

    @MainActor
    func testASnoozeDurationCountsFromThePick() throws {
        let menuBuilt = Date()
        let preset = try XCTUnwrap(ThreadsSnoozePresets.resolve([.after(minutes: 60)], now: menuBuilt).first)
        let entry = try XCTUnwrap(ThreadRowMenuEntry.snoozeChoices([preset]).first)
        let action = try XCTUnwrap(entry.action)
        XCTAssertNil(entry.subtitle, "A clock time from when the menu was built would be wrong by the pick")
        let fixed = ThreadListSnoozePreset(id: "at", label: "Tomorrow", whenLabel: "9:00", until: menuBuilt)
        XCTAssertEqual(ThreadRowMenuEntry.snoozeChoices([fixed]).first?.subtitle, "9:00")
        let picked = menuBuilt.addingTimeInterval(40 * 60)
        XCTAssertEqual(try XCTUnwrap(action.snoozeUntil(now: picked)).timeIntervalSince(picked), 3600, accuracy: 1)
    }

    func testSnoozeRowsFollowTheDayRules() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(identifier: "UTC"))
        let en = Locale(identifier: "en_US")
        func labels(_ iso: String, _ settings: [ThreadsSnoozePresetSetting]) throws -> [String] {
            let now = try XCTUnwrap(ISO8601DateFormatter().date(from: iso))
            return ThreadsSnoozePresets.resolve(settings, now: now, calendar: calendar, locale: en).map(\.label)
        }
        let monday = ThreadsSnoozePresetSetting.at(day: "monday", hour: 9, minute: 0)
        XCTAssertEqual(try labels("2026-12-20T12:00:00Z", [monday]), ["Tomorrow"], "Sunday")
        XCTAssertEqual(try labels("2026-12-21T12:00:00Z", [monday]), ["Next week"], "Monday")
        XCTAssertEqual(try labels("2026-12-22T19:00:00Z", ThreadsSnoozePresetSetting.hostDefaults), ["In 1 hour", "In 3 hours", "Tomorrow", "Next week"], "18:00 has passed")
        XCTAssertEqual(try labels("2026-12-22T17:00:00Z", ThreadsSnoozePresetSetting.hostDefaults).first, "In 1 hour", "One row per wake minute")
        XCTAssertEqual(try labels("2026-12-22T17:00:00Z", ThreadsSnoozePresetSetting.hostDefaults).count, 4)
    }

    func testRetryingDecisionsKeepsOneExtraSubscription() async {
        let envID = "env-b23-retry"
        let (client, bridge) = await Self.makeLiveClient(envID: envID)
        let before = bridge.rawFramesSent.count
        client.reloadInboxFeed(environmentIDs: [envID])
        client.reloadInboxFeed(environmentIDs: [envID])
        let frames = bridge.rawFramesSent.dropFirst(before).compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .filter { $0["type"] as? String == "subscribe_inbox" }
        XCTAssertEqual(frames.count, 2)
        XCTAssertEqual(Set(frames.compactMap { $0["subId"] as? String }).count, 1, "The host replaces a feed that has the same id")
        XCTAssertEqual(frames.first?["acceptParts"] as? Bool, true)
    }

    func testAnUndatedReadingStillReplacesAnUnreadableReport() {
        let window = UsageLimitWindow(id: "w", label: "5h", usedPercent: 10)
        func environment(_ id: String, _ account: UsageLimitAccount) -> UsageEnvironmentRecord {
            UsageEnvironmentRecord(id: id, label: id, enabled: true, connected: true, limits: [account])
        }
        let pooled = pooledUsageAccounts([
            environment("a", UsageLimitAccount(id: "acct", provider: .codex, name: "Codex", note: "too old", checkedAt: Date())),
            environment("b", UsageLimitAccount(id: "acct", provider: .codex, name: "Codex", status: .ready, windows: [window])),
        ])
        XCTAssertEqual(pooled.first?.windows.count, 1)
        XCTAssertNil(pooled.first?.unreadableReason)
    }

    @MainActor
    func testSyncingAppearsOnlyAfterItsDelay() async throws {
        let model = ThreadsSyncStatusModel()
        model.delay = .milliseconds(200)
        model.update(catchingUp: true)
        XCTAssertFalse(model.isSyncing)
        model.update(catchingUp: false)
        // discipline-allow: test-fixed-sleep Proves a cancelled in-process timer never fires; no child process.
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertFalse(model.isSyncing, "A fast catch-up never shows")
        model.delay = .zero
        model.update(catchingUp: true)
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !model.isSyncing && ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep Bounded polling of an in-process model; no child process.
            try await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertTrue(model.isSyncing)
        model.update(catchingUp: false)
        XCTAssertFalse(model.isSyncing)
    }
}
