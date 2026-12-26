import XCTest
@testable import GoatMobileiOSCore

/// B28-4 #2 and #3: SwiftUI runs a dialog button's action, then clears the prompt through the `isPresented` binding, and
/// only then runs a task that action started. Every confirm therefore carries the prompt it answers.
@MainActor
final class Build28ConfirmDialogTests: XCTestCase {
    /// One tap in SwiftUI's order: the action starts its task, the dialog clears the prompt, the task runs.
    private func tap(_ confirm: @escaping @MainActor () async -> Void, thenDismiss dismiss: @MainActor () -> Void) async {
        let task = Task { await confirm() }
        dismiss()
        await task.value
    }

    // MARK: - Settings > Machines

    func testRemoveMachineRunsAfterTheAlertClosed() async throws {
        let client = ConfirmMachines()
        var closed: [String] = []
        let model = SettingsMachineDetailViewModel(environmentID: "studio", client: client, onRemoved: { closed.append($0) })
        await model.load()
        model.requestRemove()
        let prompt = try XCTUnwrap(model.removePrompt)
        await tap({ await model.confirmRemove(prompt) }, thenDismiss: { model.cancelRemove() })
        XCTAssertEqual(client.removed, ["studio"])
        XCTAssertEqual(closed, ["studio"])
        XCTAssertNil(model.removePrompt)
    }

    // MARK: - Threads

    private let destinations = ThreadsTabDestinations(openMachines: {}, addConnection: {})

    private func threadRow(_ id: String, client: PreviewGoatCoreClient, model: ThreadsViewModel) async throws -> ThreadListRowModel {
        await ThreadListFixtures.loadHostPage(model, client)
        let threads = model.listedThreads(snapshot: nil)
        await model.loadLifecycle(threads: threads, client: client)
        for shelf in ThreadListShelf.allCases { model.toggleShelf(shelf) }
        return try XCTUnwrap(model.layout(threads: threads, selectedThreadID: nil).rows.first { $0.id == id })
    }

    func testRenameThreadRunsAfterTheAlertClosed() async throws {
        let client = PreviewGoatCoreClient()
        let model = ThreadListFixtures.viewModel()
        let row = try await threadRow("thr-pen-route", client: client, model: model)
        await model.perform(.rename, on: row, client: client, destinations: destinations, refresh: {})
        model.renameText = "Route table"
        let thread = try XCTUnwrap(model.renameTarget)
        let title = model.renameText
        await tap({ await model.commitRename(thread, title: title, client: client, refresh: {}) },
                  thenDismiss: { model.renameTarget = nil })
        let renamed = try await client.loadWorkspaceSnapshot().threads.first { $0.id == "thr-pen-route" }
        XCTAssertEqual(renamed?.title, "Route table")
    }

    func testDeleteThreadRunsAfterTheDialogClosed() async throws {
        let client = PreviewGoatCoreClient()
        let model = ThreadListFixtures.viewModel()
        let row = try await threadRow("thr-pen-route", client: client, model: model)
        await model.perform(.delete, on: row, client: client, destinations: destinations, refresh: {})
        let thread = try XCTUnwrap(model.deleteTarget)
        await tap({ await model.confirmDelete(thread, client: client, refresh: {}) }, thenDismiss: { model.deleteTarget = nil })
        let threads = try await client.loadWorkspaceSnapshot().threads
        XCTAssertFalse(threads.contains { $0.id == "thr-pen-route" })
    }

    // MARK: - Pull requests

    private func pullRequests() -> (PullRequestCoordinatorStore, PreviewGoatCoreClient) {
        let client = PreviewGoatCoreClient()
        let preferences = PullRequestPreferencesStore(
            storage: MemoryPullRequestStorage(), settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        return (PullRequestCoordinatorStore(client: client, preferences: preferences), client)
    }

    func testPullRequestListActionRunsAfterTheDialogClosed() async throws {
        let (coordinator, client) = pullRequests()
        let model = PullRequestsViewModel(coordinator: coordinator)
        await model.load()
        let entry = try XCTUnwrap(model.filteredEntries.first { $0.number == 6528 })
        model.requestMutationConfirmation(for: entry, mutation: .close)
        let pending = try XCTUnwrap(model.pendingConfirmation)
        await tap({ await model.confirmPendingAction(pending) }, thenDismiss: { model.cancelConfirmation() })
        let state = try await client.loadPullRequestDetailV2(target: entry.target).entry.state
        XCTAssertEqual(state, .closed)
    }

    func testPullRequestDetailActionRunsAfterTheDialogClosed() async throws {
        let (coordinator, client) = pullRequests()
        let list = PullRequestsViewModel(coordinator: coordinator)
        await list.load()
        let target = try XCTUnwrap(list.filteredEntries.first { $0.number == 6528 }).target
        let model = PullRequestDetailViewModel(target: target, coordinator: coordinator)
        await model.loadAll()
        model.requestConfirmation(for: .close)
        let pending = try XCTUnwrap(model.pendingConfirmation)
        await tap({ await model.confirmPendingAction(pending) }, thenDismiss: { model.pendingConfirmation = nil })
        let state = try await client.loadPullRequestDetailV2(target: target).entry.state
        XCTAssertEqual(state, .closed)
    }

    // MARK: - Settings > Account

    private func account() async -> (SettingsAccountViewModel, ConfirmAccount) {
        let service = ConfirmAccount()
        let model = SettingsAccountViewModel(
            machine: SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online),
            service: service, copier: ConfirmCopier(), onOpen: { _ in }
        )
        await model.load()
        return (model, service)
    }

    func testSignOutRunsAfterTheAlertClosed() async throws {
        let (model, service) = await account()
        model.requestSignOut()
        let prompt = try XCTUnwrap(model.signOutPrompt)
        await tap({ await model.confirmSignOut(prompt) }, thenDismiss: { model.cancelSignOut() })
        XCTAssertEqual(service.calls, ["logout studio"])
        XCTAssertFalse(model.showsProfile)
    }

    func testUnbindMeshRunsAfterTheAlertClosed() async throws {
        let (model, service) = await account()
        model.requestUnbind()
        let prompt = try XCTUnwrap(model.unbindPrompt)
        await tap({ await model.confirmUnbind(prompt) }, thenDismiss: { model.cancelUnbind() })
        XCTAssertEqual(service.calls, ["unbind studio"])
        XCTAssertFalse(model.showsProfile)
    }

    func testRevokeDeviceRunsAfterTheAlertClosed() async throws {
        let (model, service) = await account()
        model.requestRevokeMesh("ipad")
        let prompt = try XCTUnwrap(model.meshDevices?.confirm)
        await tap({ await model.confirmMeshRevoke(prompt) }, thenDismiss: { model.cancelMeshRevoke() })
        XCTAssertEqual(service.calls, ["revoke ipad"])
        XCTAssertEqual(model.meshDevices?.rows.map(\.id), ["phone"])
        XCTAssertEqual(model.meshDevices?.notice, "Revoked iPad.")
        XCTAssertNil(model.meshDevices?.confirm)
    }

    func testRevokeAllWebSessionsRunsAfterTheAlertClosed() async throws {
        let (model, service) = await account()
        XCTAssertEqual(model.webSessions?.showsRevokeAll, true)
        model.requestRevokeAllWebSessions()
        let prompt = try XCTUnwrap(model.webSessions?.confirm)
        XCTAssertEqual(prompt.title, "Revoke all web sessions?")
        XCTAssertTrue(service.calls.isEmpty, "The first tap only asks")
        await tap({ await model.confirmRevokeAllWebSessions(prompt) }, thenDismiss: { model.cancelRevokeAllWebSessions() })
        XCTAssertEqual(service.calls, ["revoke all studio"])
        XCTAssertEqual(model.webSessions?.rows.count, 0)
        XCTAssertNil(model.webSessions?.confirm)
    }

    // MARK: - Library

    func testDeleteArchivedThreadRunsAfterTheDialogClosed() async throws {
        let client = ConfirmLibrary(archived: [
            ThreadListFixtures.thread("old", archived: true), ThreadListFixtures.thread("kept", archived: true),
        ])
        let model = LibraryArchivedThreadsModel(client: client, machineID: "mac-studio")
        await model.load()
        model.requestDelete(model.threads[0])
        let thread = try XCTUnwrap(model.pendingDelete)
        await tap({ await model.confirmDelete(thread, connected: true) }, thenDismiss: { model.cancelDelete() })
        let deleted = await client.deleted
        XCTAssertEqual(deleted, ["old"])
        XCTAssertEqual(model.threads.map(\.id), ["kept"])
    }

    // MARK: - Settings > Memory

    func testResetBotMemoryRunsAfterTheAlertClosed() async throws {
        var reset: [String] = []
        var actions = SettingsMemoryV2Actions()
        actions.onResetBotMemory = { reset.append($0) }
        let model = SettingsMemoryV2ViewModel(environmentID: "studio", actions: actions)
        model.resetBotTarget = "goat"
        let botID = try XCTUnwrap(model.resetBotTarget)
        await tap({ await model.confirmResetBotMemory(botID) }, thenDismiss: { model.resetBotTarget = nil })
        XCTAssertEqual(reset, ["goat"])
    }

    /// Found by the sweep: the shared memory confirmation clears `isPresented` before it calls `onConfirm`.
    func testForgetSelectedMemoriesRunsAfterTheAlertClosed() async throws {
        let client = PreviewGoatCoreClient()
        let environmentID = "synthetic-selected-tunnel"
        let listed = try await client.listLegacyMemory(environmentID: environmentID, input: .init(
            memorySpaceId: "00000000-0000-4000-8000-000000000001", limit: 20, scope: .user, includeQuarantined: false, includeScopeVersion: true
        ))
        let item = try XCTUnwrap(listed.items.first)
        var refreshes = 0
        let model = SettingsMemoryBatchViewModel(
            environmentID: environmentID, memorySpaceID: "00000000-0000-4000-8000-000000000001", allowed: true, client: client, refresh: { refreshes += 1 }
        )
        model.toggleSelecting()
        model.toggleSelection(memoryID: item.memoryId, item: item)
        model.requestConfirmation()
        XCTAssertTrue(model.showingConfirmation)
        let entries = Array(model.selected.values)
        await tap({ await model.confirmForget(entries) }, thenDismiss: { model.showingConfirmation = false })
        XCTAssertEqual(model.results.map(\.request.memoryId), [item.memoryId])
        XCTAssertEqual(refreshes, 1)
        XCTAssertEqual(model.selectedCount, 0)
    }

    // MARK: - The device alert shared by Settings pages

    private func storage() async -> (SettingsClientStorageViewModel, ScriptedStorage) {
        let service = ScriptedStorage(ClientStorageSnapshot(
            environments: [ClientStorageEnvironment(id: "a", label: "Alpha", payloadBytes: 1536, symbol: "laptopcomputer")],
            payloadBytes: 1536, recordCount: 1
        ))
        let model = SettingsClientStorageViewModel(service: service)
        await model.load()
        return (model, service)
    }

    func testClearAllCachesRunsAfterTheAlertClosed() async throws {
        let (model, service) = await storage()
        model.requestClearAll()
        let shown = try XCTUnwrap(model.alert)
        await tap({ await model.acceptAlert(shown) }, thenDismiss: { model.dismissAlert() })
        XCTAssertEqual(service.clearedAll, 1)
        XCTAssertEqual(service.clearedEnvironments, [])
    }

    func testClearOneCacheRunsAfterTheAlertClosed() async throws {
        let (model, service) = await storage()
        model.requestClear(environmentID: "a")
        let shown = try XCTUnwrap(model.alert)
        await tap({ await model.acceptAlert(shown) }, thenDismiss: { model.dismissAlert() })
        XCTAssertEqual(service.clearedEnvironments, ["a"])
        XCTAssertEqual(service.clearedAll, 0)
    }

    func testOpenSystemSettingsRunsAfterTheAlertClosed() async throws {
        var opened = 0
        let model = SettingsNotificationsViewModel(
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), notifications: ConfirmDeniedNotifications(),
            onOpenSystemSettings: { opened += 1 }
        )
        await model.load()
        await model.perform("bot-alerts")
        let shown = try XCTUnwrap(model.alert)
        await tap({ await model.acceptAlert(shown) }, thenDismiss: { model.dismissAlert() })
        XCTAssertEqual(opened, 1)
    }
}

@MainActor
private final class ConfirmDeniedNotifications: LocalNotificationControlling {
    func currentPermission() async -> SettingsNotificationPermission { .undetermined }
    func requestPermission() async -> LocalNotificationRequestOutcome { .denied }
    func sendTestNotification() async -> Bool { false }
}

@MainActor
private final class ConfirmMachines: SettingsMachinesClienting {
    private(set) var removed: [String] = []
    func loadMachines() async throws -> [SettingsMachineRecord] {
        [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)]
    }
    func removeMachine(id: String) async throws { removed.append(id) }
    func reconnectMachine(id: String) async throws -> SettingsMachineRecord {
        SettingsMachineRecord(id: id, label: id, status: .online)
    }
}

@MainActor
private final class ConfirmAccount: SettingsAccountServing {
    private(set) var calls: [String] = []

    private func status(signedIn: Bool) -> SettingsAccountStatus {
        SettingsAccountStatus(
            authenticated: signedIn,
            account: signedIn ? SettingsAccountIdentity(
                accountID: "acct_1234567890", email: "ada@example.com", displayName: "Ada", provider: "github"
            ) : nil,
            earlyAccessTier: nil, meshBound: signedIn, deletionPending: false, pendingDeletionEmail: nil,
            pendingDeletionAccountID: nil, deletionHold: false, activeRunsCount: 0
        )
    }

    func loadStatus(machineID: String) async throws -> SettingsAccountStatus { status(signedIn: true) }
    func logout(machineID: String) async throws -> SettingsAccountStatus {
        calls.append("logout \(machineID)")
        return status(signedIn: false)
    }
    func unbind(machineID: String) async throws -> SettingsAccountStatus {
        calls.append("unbind \(machineID)")
        return status(signedIn: false)
    }
    func deleteAccount(machineID: String, phrase: String, email: String?) async throws -> SettingsAccountDeleteOutcome {
        throw GoatCoreError.rpcFailure(message: "not used")
    }
    func loadWebSessions(machineID: String) async throws -> SettingsWebSessionsState {
        SettingsWebSessionsState(sessions: calls.contains("revoke all \(machineID)") ? [] : [
            SettingsWebSession(id: "web-1", origin: "https://app.goat.example", connected: true),
        ], pendingRevoke: false)
    }
    func revokeWebSession(machineID: String, sessionID: String) async throws -> SettingsWebSessionRevokeResult {
        throw GoatCoreError.rpcFailure(message: "not used")
    }
    func revokeAllWebSessions(machineID: String) async throws -> SettingsWebSessionRevokeResult {
        calls.append("revoke all \(machineID)")
        return SettingsWebSessionRevokeResult(pending: false)
    }
    func loadMeshDevices(machineID: String) async throws -> [SettingsMeshDevice] {
        [
            SettingsMeshDevice(id: "ipad", name: "iPad", kind: .phone, platform: "ios", connected: true),
            SettingsMeshDevice(id: "phone", name: "Phone", kind: .phone, platform: "ios", connected: true),
        ]
    }
    func revokeMeshDevice(machineID: String, deviceID: String) async throws { calls.append("revoke \(deviceID)") }
}

@MainActor
private final class ConfirmCopier: SettingsTextCopying {
    func copy(_ value: String) {}
}

private actor ConfirmLibrary: GoatLibraryClientProtocol {
    private var archived: [ThreadSummary]
    private(set) var deleted: [String] = []
    init(archived: [ThreadSummary]) { self.archived = archived }
    func loadLibraryProjects(machineID: String) async -> [LibraryProject] { [] }
    func loadPhoneCapabilities(machineID: String) async throws -> [String]? { [] }
    func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot { .unavailable }
    func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument {
        throw HostMemoryLocalError.readUnavailable
    }
    func loadArchivedThreads(machineID: String) async -> [ThreadSummary] { archived }
    func deleteArchivedThread(machineID: String, threadID: String) async throws {
        deleted.append(threadID)
        archived.removeAll { $0.id == threadID }
    }
}
