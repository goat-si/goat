import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 22 lane E: usage limits feed, phone-refused controls, notification privacy, deletion progress, New thread.
@MainActor
final class Build22SettingsUsageAccountTests: XCTestCase {
    private static let hostID = "11111111-2222-3333-4444-555555555555"

    // MARK: - I-11 fleet limits

    private static func machine(_ node: String, used: Double, state: String = "online", status: String? = nil) -> [String: Any] {
        var usage: [String: Any] = [
            "providerInstanceId": "codex-1", "checkedAt": "2026-12-05T10:00:00Z", "accountLabel": "d•••@example.com",
            "windows": [["id": "weekly", "kind": "weekly", "label": "Weekly", "usedPercent": used]],
        ]
        usage["status"] = status
        return [
            "machine": ["nodeId": node, "name": node], "state": state,
            "providers": [
                ["instanceId": "codex-1", "driver": "codex", "usage": usage],
                ["instanceId": "other", "driver": "codex", "usage": usage],
            ],
        ]
    }

    private static func json(_ value: Any) -> String {
        String(decoding: try! JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]), as: UTF8.self)
    }

    private static func snapshot(_ seq: UInt64, _ machines: [[String: Any]]) -> LiveFleetUsageSubscriptionEvent {
        .snapshot(environmentID: "h", subID: "s", seq: seq, rawMachinesJSON: json(machines))
    }

    private static func delta(_ seq: UInt64, _ updated: [[String: Any]] = [], removed: [String] = []) -> LiveFleetUsageSubscriptionEvent {
        .delta(environmentID: "h", subID: "s", seq: seq, rawUpdatedJSON: json(updated), removed: removed)
    }

    func testFleetUsageFoldAppliesDeltasInOrderAndKeepsReadingsOnAGap() throws {
        var early = UsageFleetUsageFold()
        early.apply(Self.delta(1))
        XCTAssertTrue(early.needsResync, "a delta before any snapshot asks for a new one")

        var fold = UsageFleetUsageFold()
        fold.apply(Self.snapshot(4, [Self.machine("a", used: 10), Self.machine("b", used: 100)]))
        let reading = try XCTUnwrap(fold.byNode["a"]?.first)
        XCTAssertEqual(fold.byNode["a"]?.count, 1, "a reading of another instance is dropped, as in RN")
        XCTAssertEqual(reading.account.windows.first?.usedPercent, 10)
        XCTAssertEqual(reading.account.name, "Codex")
        XCTAssertFalse(reading.isLastKnown)
        XCTAssertEqual(fold.byNode["b"]?.first?.account.status, .blocked)

        fold.apply(Self.delta(4, removed: ["a"]))
        XCTAssertNotNil(fold.byNode["a"], "a repeated seq changes nothing")
        fold.apply(Self.delta(5, [Self.machine("a", used: 25, state: "offline")], removed: ["b"]))
        XCTAssertEqual(fold.byNode["a"]?.first?.account.windows.first?.usedPercent, 25)
        XCTAssertEqual(fold.byNode["a"]?.first?.isLastKnown, true)
        XCTAssertNil(fold.byNode["b"])

        fold.apply(Self.delta(7, removed: ["a"]))
        XCTAssertTrue(fold.needsResync)
        XCTAssertNotNil(fold.byNode["a"])
        fold.apply(Self.snapshot(9, [Self.machine("c", used: 1, status: "stale")]))
        XCTAssertFalse(fold.needsResync)
        XCTAssertEqual(fold.byNode["c"]?.first?.isLastKnown, true)
    }

    private func liveClient() -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.b22e.\(UUID().uuidString)")
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: Self.hostID, nodeID: "pennode26charbase32ident01", displayName: "Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=", relays: ["https://relay.example"], direct: [],
            hostAddress: "studio.local", routeKindRaw: "penRelay"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        attach("sock-1", client, bridge)
        return (client, bridge)
    }

    private func attach(_ socket: String, _ client: LiveGoatCoreClient, _ bridge: FakeNativeClientBridge) {
        client.lock.withLock {
            client.socketIDByEnv[Self.hostID] = socket
            client.connectionStatusByEnv[Self.hostID] = .online
        }
        bridge.emitInboundFrame(environmentID: Self.hostID, socketID: socket, rawJSON: Self.json([
            "type": "phone_hello", "environmentId": Self.hostID, "label": "Studio", "trustLevel": "owner",
            "scopes": ["orchestration:read", "orchestration:operate", "settings:write"], "canManageAccount": true,
        ]))
        bridge.emitInboundFrame(environmentID: Self.hostID, socketID: socket, rawJSON: Self.json([
            "type": "host_status", "subId": "hs", "thisMachine": ["nodeId": Self.hostID, "name": "Studio"],
            "account": ["canManage": true],
        ]))
    }

    private func frames(_ bridge: FakeNativeClientBridge, _ type: String) -> [String] {
        bridge.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .filter { $0["type"] as? String == type }.compactMap { $0["subId"] as? String }
    }

    func testLimitsFeedSubscribesFoldsResyncsReconnectsAndUnsubscribes() async throws {
        let (client, bridge) = liveClient()
        let feed = try XCTUnwrap(UsageFleetLimitsFeed.live(client))
        let peer = UsagePeer(id: "node-b", name: "Mini", viaEnvironmentID: Self.hostID, online: true)
        let model = UsageViewModel(initialSnapshot: UsageSnapshot(peers: [peer]))
        XCTAssertEqual(model.fleetLimitHosts, [Self.hostID])
        let task = Task { await feed.follow(hosts: model.fleetLimitHosts) }

        func send(_ socket: String, _ body: [String: Any]) {
            bridge.emitInboundFrame(environmentID: Self.hostID, socketID: socket, rawJSON: Self.json(body))
        }
        func used() -> Double? { model.peerLimitSections(feed).first?.readings.first?.account.windows.first?.usedPercent }

        await waitUntilPolled("first subscribe") { frames(bridge, "subscribe_fleet_usage").count == 1 }
        let first = frames(bridge, "subscribe_fleet_usage")[0]
        send("sock-1", ["type": "fleet_usage", "subId": first, "seq": 1, "machines": [Self.machine("node-b", used: 40)]])
        await waitUntilPolled("snapshot") { used() == 40 }
        send("sock-1", ["type": "fleet_usage_delta", "subId": first, "seq": 2, "updated": [Self.machine("node-b", used: 55)]])
        await waitUntilPolled("delta") { used() == 55 }

        // A gap ends this subscription and starts another; the readings stay until its snapshot.
        send("sock-1", ["type": "fleet_usage_delta", "subId": first, "seq": 9, "removed": ["node-b"]])
        await waitUntilPolled("resubscribe") { frames(bridge, "subscribe_fleet_usage").count == 2 }
        XCTAssertEqual(frames(bridge, "unsubscribe"), [first])
        XCTAssertEqual(used(), 55)

        // A replaced socket never ends the hub stream, so the feed has to notice it.
        attach("sock-2", client, bridge)
        NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        await waitUntilPolled("subscribe on the new socket") { frames(bridge, "subscribe_fleet_usage").count == 3 }
        XCTAssertNil(used(), "readings of the old connection are cleared")
        let third = frames(bridge, "subscribe_fleet_usage")[2]
        send("sock-2", ["type": "fleet_usage", "subId": third, "seq": 1, "machines": [Self.machine("node-b", used: 60)]])
        await waitUntilPolled("snapshot on the new socket") { used() == 60 }

        task.cancel()
        await task.value
        await waitUntilPolled("unsubscribe") { frames(bridge, "unsubscribe").contains(third) }
    }

    func testLimitSectionsFollowTheFilterAndMarkOfflineMachines() {
        let online = UsagePeer(id: "a", name: "A", viaEnvironmentID: "h1", online: true)
        let offline = UsagePeer(id: "b", name: "B", viaEnvironmentID: "h2", online: false)
        let account = UsageLimitAccount(id: "x", provider: .codex, name: "Codex",
                                        windows: [UsageLimitWindow(id: "w", label: "Weekly", usedPercent: 10)])
        let model = UsageViewModel(initialSnapshot: UsageSnapshot(peers: [online, offline], peerLimits: ["b": [account]]))
        XCTAssertEqual(model.fleetLimitHosts, ["h1", "h2"])
        let sections = model.peerLimitSections(nil)
        XCTAssertEqual(sections.map(\.readings.count), [0, 1])
        XCTAssertEqual(sections[1].readings.first?.isLastKnown, true)
        model.selectPeer(online)
        XCTAssertEqual(model.fleetLimitHosts, ["h1"])
    }

    func testUsagePageStartsTheFeedOnlyForTheLimitsPane() throws {
        let pane = try source("Usage/UsageLimitsPane.swift")
        XCTAssertTrue(pane.contains(".task(id: followedHosts)"))
        XCTAssertTrue(pane.contains("viewModel.peerLimitSections(fleetLimits)"))
        for unfed in ["visibleLimitPeers", "emptyLimitPeers"] {
            XCTAssertFalse(pane.contains("viewModel.\(unfed)"), "\(unfed) reads only the snapshot, which has no fleet limits")
        }
        XCTAssertTrue(try source("Settings/SettingsPageRegistry.swift").contains("UsageFleetLimitsFeed.live(context.client)"))
    }

    // MARK: - I-12 phone-refused controls

    private func source(_ path: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/Features").appendingPathComponent(path), encoding: .utf8)
    }

    func testRefusedControlsAreGoneAndStopStays() throws {
        let refused: [(String, [String])] = [
            ("Settings/Memory/SettingsMemoryHistoryTab.swift", ["confirmRevert(", "\"Revert\""]),
            ("LiveView/RemoteBrowser/RemoteBrowserControlDock.swift", ["resumeComputerUse()", "resumeButtonTitle"]),
            ("LiveView/RemoteBrowser/RemoteBrowserScreenView.swift", ["resumeComputerUse()", "resumeButtonTitle"]),
            ("Settings/Pages/SettingsServerControlsAgentSections.swift", ["resumeComputerUse(", "Button(\"Resume\")"]),
        ]
        for (path, calls) in refused {
            let text = try source(path)
            for call in calls { XCTAssertFalse(text.contains(call), "\(path) still offers \(call)") }
        }
        // The view model in this file keeps its methods, so only its view is checked.
        let view = try XCTUnwrap(source("Settings/SecondaryOps/SettingsComputerUseAndSkillsViews.swift")
            .components(separatedBy: "public struct SettingsComputerUseAndSkillsView: View").last)
        XCTAssertFalse(view.contains("viewModel.resumeComputerUse"))
        XCTAssertFalse(view.contains("viewModel.revokeComputerUseApp"))
        let dock = try source("LiveView/RemoteBrowser/RemoteBrowserControlDock.swift")
        XCTAssertTrue(dock.contains("viewModel.emergencyStop()"))
        XCTAssertFalse(dock.contains("viewModel.stopDisclosure"), "that text says Tap Resume")
    }

    func testStoppedLiveViewPointsToTheComputerInsteadOfAResumeButton() async {
        for locale in [Locale(identifier: "en_US"), Locale(identifier: "ko_KR")] {
            for surface in [RemoteBrowserSurface.browser, .desktop] {
                let korean = locale.identifier.hasPrefix("ko")
                let stop = RemoteBrowserPhoneCopy.stopDisclosure(machineName: "Studio", locale: locale)
                let stopped = RemoteBrowserPhoneCopy.resumeOnComputer(surface: surface, locale: locale)
                for text in [stop, stopped] {
                    XCTAssertFalse(text.contains(korean ? "재개를 눌러" : "Tap Resume"), text)
                    XCTAssertTrue(text.contains(korean ? "컴퓨터" : "computer"), text)
                }
                XCTAssertTrue(stop.contains("Studio"))
            }
        }
        let service = PreviewRemoteBrowserService()
        let model = RemoteBrowserViewModel(service: service, threadId: "thr-b22e", surface: .desktop)
        await model.load()
        await waitUntilPolled("first frame") { model.frame != nil }
        XCTAssertTrue(model.showsStop)
        await model.emergencyStop()
        XCTAssertEqual(model.unavailableReason, .stopped)
        model.teardown()
    }

    // MARK: - I-13 Git URL clone

    func testCloneRowsOnAPhoneConnectionAreDisabledAndMarkedDesktopOnly() throws {
        let host = AddProjectEnvironment(
            id: "h", label: "Studio", isConnected: true, canOperate: true, canWriteSourceControl: true, isPenSocket: true,
            providers: [AddProjectProviderOption(id: "github", label: "GitHub", hint: "owner/repository", isReady: true)]
        )
        let rows = addProjectSourceRows(for: host)
        let git = try XCTUnwrap(rows.first { $0.kind == .gitURL })
        XCTAssertFalse(git.isEnabled)
        XCTAssertEqual(git.title, "Git URL (desktop only)")
        let provider = try XCTUnwrap(rows.first { $0.kind == .provider("github") })
        XCTAssertFalse(provider.isEnabled)
        XCTAssertEqual(provider.title, "GitHub repository (desktop only)")
        XCTAssertEqual(rows.first { $0.kind == .localFolder }?.title, "Local folder")
    }

    // MARK: - I-14 notification privacy

    @MainActor private final class Privacy {
        var sent: [NotificationPrivacyMode] = []
        var failures = 0
        func update(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
            if failures > 0 {
                failures -= 1
                throw GoatCoreError.rpcFailure(message: "locked")
            }
            sent.append(mode)
            return mode
        }
    }

    private final class NoNotifications: LocalNotificationControlling {
        func currentPermission() async -> SettingsNotificationPermission { .enabled }
        func requestPermission() async -> LocalNotificationRequestOutcome { .granted }
        func sendTestNotification() async -> Bool { true }
    }

    func testLockScreenToggleUpdatesTheClientAndLoadSendsTheSavedChoice() async {
        let storage = MemoryPreferenceStorage()
        let preferences = SettingsPreferences(storage: storage)
        preferences.update { $0.goatBotLockScreenPreview = .full }
        let privacy = Privacy()
        let model = SettingsNotificationsViewModel(
            preferences: preferences, notifications: NoNotifications(), updatePrivacy: { try await privacy.update($0) }, onOpenSystemSettings: {}
        )
        await model.load()
        XCTAssertEqual(privacy.sent, [.fullPreview])
        await model.perform("lock-screen-privacy")
        XCTAssertEqual(privacy.sent, [.fullPreview, .safeGeneric])
        XCTAssertEqual(preferences.document.goatBotLockScreenPreview, .safeGeneric)

        privacy.failures = 1
        await model.perform("lock-screen-privacy")
        XCTAssertEqual(preferences.document.goatBotLockScreenPreview, .safeGeneric, "a refused change is put back")
        XCTAssertNotNil(model.alert)
    }

    func testSavedFullPreviewIsRestoredAtStartEvenWhenTheClientIsNotReadyYet() async {
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        let privacy = Privacy()
        let center = NotificationCenter()
        // Hidden is sent too: the notification extension hides the content only until it is told, in both directions.
        preferences.update { $0.goatBotLockScreenPreview = .safeGeneric }
        await SettingsNotificationPrivacySync.restore(preferences, center: center, update: { try await privacy.update($0) }).value
        XCTAssertEqual(privacy.sent, [.safeGeneric])
        privacy.sent = []

        preferences.update { $0.goatBotLockScreenPreview = .full }
        privacy.failures = 1
        let restore = SettingsNotificationPrivacySync.restore(preferences, center: center, update: { try await privacy.update($0) })
        await waitUntilPolled("the refused try") { privacy.failures == 0 }
        XCTAssertEqual(privacy.sent, [])
        await waitUntilPolled("the retry") {
            center.post(name: .goatLiveWorkspaceDidChange, object: nil)
            return !privacy.sent.isEmpty
        }
        await restore.value
        XCTAssertEqual(privacy.sent, [.fullPreview])
    }

    func testAppStartPagesRestoreTheSavedPrivacyOnTheClient() async {
        let client = PreviewGoatCoreClient()
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        preferences.update { $0.goatBotLockScreenPreview = .full }
        _ = SettingsPageDestinations.live(SettingsPageContext(
            client: client, preferences: preferences, identity: .preview, machines: { [] }
        ))
        var mode: NotificationPrivacyMode?
        let deadline = ContinuousClock.now + .seconds(10)
        while mode != .fullPreview, ContinuousClock.now < deadline {
            mode = try? await client.loadLibrarySettings(identity: .preview).notificationPrivacy
        }
        XCTAssertEqual(mode, .fullPreview)
    }

    // MARK: - I-15 account deletion

    private static let pendingBody: [String: Any] = [
        "deleted": false, "completed": false, "deletionPending": true, "error": "account_deletion_incomplete",
        "message": "Cloud account deletion did not finish. Retry to complete deletion.",
        "steps": [["step": "delete_remote", "status": "done"], ["step": "revoke_relay", "status": "failed", "detail": "Timeout"]],
        "partialWarnings": [["step": "revoke_relay", "status": "failed", "detail": "Timeout"]],
        "status": ["authenticated": false, "meshBound": true, "deletionPending": true],
    ]
    private nonisolated static let signedIn = #"{"authenticated":true,"meshBound":true,"account":{"accountId":"acct_1234567890","email":"ada@trygoat.ai","displayName":"Ada"}}"#

    private func accountService(deleteStatus: Int, _ body: [String: Any], statusFails: Bool = false) async throws -> LiveSettingsAccountService {
        let (client, bridge) = liveClient()
        let service = LiveSettingsAccountService(client, pollInterval: .milliseconds(1))
        let deleteBody = Self.json(body)
        bridge.penHttpRequestHandler = { request in
            if request.path == "/api/account/delete" {
                return PenHttpUploadResponse(status: deleteStatus, contentType: "application/json", body: deleteBody)
            }
            return PenHttpUploadResponse(status: 200, contentType: "application/json", body: Self.signedIn)
        }
        _ = try await service.loadStatus(machineID: Self.hostID)
        if statusFails {
            bridge.penHttpRequestHandler = { request in
                request.path == "/api/account/delete"
                    ? PenHttpUploadResponse(status: deleteStatus, contentType: "application/json", body: deleteBody)
                    : PenHttpUploadResponse(status: 502, contentType: "application/json", body: #"{"message":"Pen is down"}"#)
            }
        }
        return service
    }

    private func delete(_ service: any SettingsAccountServing) async throws -> SettingsAccountDeleteOutcome {
        try await service.deleteAccount(machineID: Self.hostID, phrase: "DELETE ACCOUNT", email: "ada@trygoat.ai")
    }

    func testARefusedDeletionKeepsItsStepsMessageAndStatus() async throws {
        let pending = try await delete(accountService(deleteStatus: 502, Self.pendingBody))
        XCTAssertFalse(pending.deleted)
        XCTAssertFalse(pending.inFlight)
        XCTAssertEqual(pending.steps.map(\.status), ["done", "failed"])
        XCTAssertEqual(pending.message, "Cloud account deletion did not finish. Retry to complete deletion.")
        XCTAssertEqual(pending.status?.deletionPending, true)

        var blocked = Self.pendingBody
        blocked["deletionPending"] = false
        blocked["error"] = "account_deletion_blocked"
        blocked["status"] = ["authenticated": false, "meshBound": true]
        let refused = try await delete(accountService(deleteStatus: 503, blocked))
        XCTAssertEqual(refused.steps.count, 2)
        XCTAssertEqual(refused.status?.meshBound, true)
    }

    func testAValidationRefusalStillThrowsItsMessage() async throws {
        let service = try await accountService(deleteStatus: 400, [
            "error": "confirmation_email_mismatch", "message": "Entered email does not match the signed-in account.",
        ])
        do {
            _ = try await delete(service)
            XCTFail("expected a refusal")
        } catch {
            XCTAssertEqual(error.localizedDescription, "Entered email does not match the signed-in account.")
        }
    }

    func testStepsSurviveWhenTheStatusReadAfterATimeoutFails() async throws {
        let outcome = try await delete(accountService(deleteStatus: 504, [
            "error": "account_deletion_status_unknown", "inFlight": true, "message": "Checking status…",
            "steps": [["step": "delete_remote", "status": "done"]],
        ], statusFails: true))
        XCTAssertTrue(outcome.inFlight)
        XCTAssertEqual(outcome.steps.map(\.step), ["delete_remote"])
    }

    private final class Account: SettingsAccountServing {
        var status: SettingsAccountStatus
        var outcome: SettingsAccountDeleteOutcome?
        var gate: CheckedContinuation<Void, Never>?
        var holds = false
        var deleteCalls = 0
        init(_ status: SettingsAccountStatus) { self.status = status }
        func loadStatus(machineID: String) async throws -> SettingsAccountStatus { status }
        func logout(machineID: String) async throws -> SettingsAccountStatus { status }
        func unbind(machineID: String) async throws -> SettingsAccountStatus { status }
        func deleteAccount(machineID: String, phrase: String, email: String?) async throws -> SettingsAccountDeleteOutcome {
            deleteCalls += 1
            if holds { await withCheckedContinuation { gate = $0 } }
            guard let outcome else { throw GoatCoreError.rpcFailure(message: "refused") }
            return outcome
        }
        func loadWebSessions(machineID: String) async throws -> SettingsWebSessionsState { SettingsWebSessionsState() }
        func revokeWebSession(machineID: String, sessionID: String) async throws -> SettingsWebSessionRevokeResult { .init(pending: false) }
        func revokeAllWebSessions(machineID: String) async throws -> SettingsWebSessionRevokeResult { .init(pending: false) }
        func loadMeshDevices(machineID: String) async throws -> [SettingsMeshDevice] { [] }
        func revokeMeshDevice(machineID: String, deviceID: String) async throws {}
    }

    private func status(authenticated: Bool = false, meshBound: Bool = false, pending: Bool = false) -> SettingsAccountStatus {
        SettingsAccountStatus(
            authenticated: authenticated,
            account: authenticated ? SettingsAccountIdentity(accountID: "acct_1234567890", email: nil, displayName: "Ada", provider: "google") : nil,
            earlyAccessTier: nil, meshBound: meshBound, deletionPending: pending, pendingDeletionEmail: nil,
            pendingDeletionAccountID: nil, deletionHold: false, activeRunsCount: nil
        )
    }

    private struct Pages {
        let account: SettingsAccountViewModel
        let delete: SettingsAccountDeleteViewModel
    }

    private func pages(_ service: Account) -> Pages {
        let machine = SettingsMachineRecord(id: Self.hostID, label: "Studio", status: .online)
        let store = SettingsAccountDeletionStore()
        let delete = SettingsPageDestinations.accountDeleteModel(machine: machine, status: service.status, service: service, store: store)
        delete.acknowledged = true
        delete.typedPhrase = "DELETE ACCOUNT"
        return Pages(
            account: SettingsAccountViewModel(
                machine: machine, service: service, copier: SettingsPasteboardCopier(), onOpen: { _ in }, deletionStore: store
            ),
            delete: delete
        )
    }

    func testDeletionProgressReachesTheAccountPage() async {
        let service = Account(status(authenticated: true))
        let pages = pages(service)
        await pages.account.load()
        service.holds = true
        let steps = [SettingsAccountStep(step: "revoke_relay", status: "failed", detail: "Timeout")]
        service.outcome = SettingsAccountDeleteOutcome(
            deleted: false, inFlight: false, message: "Did not finish", steps: steps, partialWarnings: steps, status: status(pending: true)
        )
        let submit = Task { await pages.delete.submit() }
        await waitUntilPolled("the request") { service.gate != nil }
        XCTAssertTrue(pages.account.pendingDeletionInFlight)
        await pages.account.refresh()
        XCTAssertTrue(pages.account.pendingDeletionInFlight, "a status read must not end a request that still runs")

        service.status = status(pending: true)
        service.gate?.resume()
        await submit.value
        await pages.account.refresh()
        XCTAssertTrue(pages.account.showsPendingDeletion)
        XCTAssertFalse(pages.account.pendingDeletionInFlight, "Retry must be possible again")
        XCTAssertEqual(pages.account.pendingDeletionSteps, steps)
        XCTAssertEqual(pages.account.pendingDeletionError, "Did not finish")
    }

    func testAnAccountPageLeftOpenReadsTheStatusAgainWhenTheDeletionEnds() async throws {
        let service = Account(status(authenticated: true))
        let pages = pages(service)
        await pages.account.load()
        XCTAssertTrue(pages.account.showsProfile)
        service.outcome = SettingsAccountDeleteOutcome(
            deleted: true, inFlight: false, message: nil, steps: [], partialWarnings: [], status: status()
        )
        service.status = status()
        await pages.delete.submit()
        await waitUntilPolled("the signed-out status") { !pages.account.showsProfile }
        XCTAssertNotNil(pages.account.deletedNotice)
        XCTAssertFalse(pages.account.showsDelete)
        XCTAssertTrue(try source("Settings/SettingsPageRegistry.swift").contains("deletionStore: deletionStore"))
    }

    func testCompletionReachesTheAccountPageAndClearsOnTheNextSignIn() async {
        let service = Account(status(authenticated: true, meshBound: true))
        let pages = pages(service)
        let warning = SettingsAccountStep(step: "local_cleanup", status: "failed", detail: nil)
        service.outcome = SettingsAccountDeleteOutcome(
            deleted: true, inFlight: false, message: nil, steps: [warning], partialWarnings: [warning], status: status(meshBound: true)
        )
        await pages.delete.submit()
        service.status = status(meshBound: true)
        await pages.account.load()
        XCTAssertEqual(pages.account.deletedNotice, SettingsAccountDeletedNotice(partialWarnings: [warning], meshStillBound: true))
        XCTAssertFalse(pages.account.showsPendingDeletion)
        XCTAssertEqual(pages.account.unbindLabel, "Finish unbinding mesh")

        service.status = status(authenticated: true)
        await pages.account.refresh()
        XCTAssertNil(pages.account.deletedNotice)
    }

    func testASecondDeletePageCannotStartAnotherDeleteWhileOneRuns() async {
        let service = Account(status(authenticated: true))
        let store = SettingsAccountDeletionStore()
        let recording = SettingsAccountDeletionRecordingService(base: service, store: store)
        service.holds = true
        let running = Task { try? await self.delete(recording) }
        await waitUntilPolled("the request") { service.gate != nil }
        do {
            _ = try await delete(recording)
            XCTFail("a second delete was sent")
        } catch {
            XCTAssertEqual(error.localizedDescription, SettingsAccountCopy.stillFinishing)
        }
        XCTAssertTrue(store.progress(for: Self.hostID).inFlight)
        XCTAssertEqual(service.deleteCalls, 1)
        service.gate?.resume()
        _ = await running.value
        XCTAssertFalse(store.hasOpenRequest(Self.hostID))
    }

    func testARequestThatFailsLeavesNoProgressBehind() async {
        let service = Account(status(authenticated: true))
        let pages = pages(service)
        await pages.delete.submit()
        XCTAssertEqual(pages.delete.error, "refused")
        XCTAssertFalse(pages.account.pendingDeletionInFlight)
        XCTAssertTrue(pages.account.pendingDeletionSteps.isEmpty)
    }

    func testALostDeleteAnswerMakesTheOpenAccountPageReadTheStatusAgain() async {
        let service = Account(status(authenticated: true))
        let pages = pages(service)
        await pages.account.load()
        // The computer deleted the account, but its answer never arrived.
        service.status = status()
        await pages.delete.submit()
        await waitUntilPolled("the signed-out status", timeout: .seconds(3)) { !pages.account.showsProfile }
    }

    // MARK: - I-26 New thread

    private func navigator(_ names: [GoatRouteName]) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        for name in names { registry.register(name) { _ in EmptyView() } }
        return GoatNavigator(
            registry: registry, effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}), onUnregisteredRoute: { _ in }
        )
    }

    func testNewThreadInTheEmptyFleetPaneOpensADraft() throws {
        let full = navigator([.thread, .newTaskProject])
        startThreadFromUsage(full)
        guard case .thread(.draft(let draft))? = full.path.last else { return XCTFail("opened \(full.path)") }
        XCTAssertNil(draft.projectId, "a bare draft takes the workspace's New thread destination")

        let pickerOnly = navigator([.newTaskProject])
        startThreadFromUsage(pickerOnly)
        XCTAssertTrue(pickerOnly.path.last == .newTaskProject(defaultMachine: true)
            || pickerOnly.presentations.last?.root == .newTaskProject(defaultMachine: true))
        XCTAssertTrue(try source("Usage/UsageAccountPage.swift").contains("onStartThread: { startThreadFromUsage(navigator) }"))
    }
}
