import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 22 lane I10: archived delete, prompt suggestions, fleet thread rows, environment edit and diagnosis,
/// machine provider status and update check, scheduled task dictation.
@MainActor
final class Build22SettingsFleetConnectionsTests: XCTestCase {
    private nonisolated static let hostID = "11111111-2222-3333-4444-555555555555"
    private nonisolated static let nodeID = "pennode26charbase32ident01"
    private nonisolated static let relay = "https://relay.example"

    private struct Failure: LocalizedError {
        var message = "Host unreachable"
        var errorDescription: String? { message }
    }

    private nonisolated static func json(_ value: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(value) }

    // MARK: - Live client on a scripted host

    private func record(
        name: String = "Studio", relays: [String] = [relay], direct: [String] = [], keyRef: String? = nil
    ) -> PersistedPairedMachineRecord {
        PersistedPairedMachineRecord(
            environmentID: Self.hostID, nodeID: Self.nodeID, displayName: name, remoteNoisePubB64: "bm9pc2VwdWI=",
            relays: relays, direct: direct, hostAddress: direct.first ?? relays.first ?? "",
            routeKindRaw: (direct.isEmpty ? ConnectionRouteKind.penRelay : .directLAN).rawValue, phoneKeyRef: keyRef
        )
    }

    private func liveClient(
        _ record: PersistedPairedMachineRecord? = nil, scopes: [String] = ["orchestration:read", "orchestration:operate", "settings:write"],
        online: Bool = true
    ) async -> (client: LiveGoatCoreClient, bridge: B22HostBridge, store: NativePairedMachineStore) {
        let bridge = B22HostBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.b22i10.\(UUID().uuidString)")
        store.savePairedMachines([record ?? self.record()])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        guard online else { return (client, bridge, store) }
        client.lock.withLock {
            client.socketIDByEnv[Self.hostID] = "sock-1"
            client.connectionStatusByEnv[Self.hostID] = .online
        }
        bridge.inner.emitInboundFrame(environmentID: Self.hostID, socketID: "sock-1", rawJSON: Self.json([
            "type": "phone_hello", "environmentId": Self.hostID, "label": "Studio", "trustLevel": "owner", "scopes": scopes,
        ]))
        bridge.inner.emitInboundFrame(environmentID: Self.hostID, socketID: "sock-1", rawJSON: Self.json([
            "type": "host_status", "subId": "hs", "thisMachine": ["nodeId": Self.hostID, "name": "Studio"], "softDeleteReceipts": true,
        ]))
        await client.waitForDrainIdle()
        return (client, bridge, store)
    }

    private func machine(_ status: MachineConnectionStatus = .online, id: String = hostID, label: String = "Studio") -> SettingsMachineRecord {
        SettingsMachineRecord(id: id, label: label, status: status)
    }

    // MARK: - P1-32 delete from Archived threads

    private final class ArchiveSource: SettingsArchivedThreadsSourcing {
        var threads: [SettingsArchivedThread]
        var facts = SettingsArchivedThreadDeletionFacts(softDeleteReceipts: true)
        var deleteError: (any Error)?
        var undoError: (any Error)?
        private(set) var deleted: [String] = []
        private(set) var restored: [String] = []
        private var receipts: [SettingsDeletedThreadReceipt] = []

        init(_ threads: [SettingsArchivedThread]) { self.threads = threads }

        let supportsDelete = true
        func load(query: String, machineID: String?) async throws -> [SettingsArchivedThread] { threads }
        func unarchive(threadID: String) async throws {}
        func deletionFacts(for thread: SettingsArchivedThread) async -> SettingsArchivedThreadDeletionFacts { facts }
        func delete(_ thread: SettingsArchivedThread) async throws {
            if let deleteError { throw deleteError }
            deleted.append(thread.id)
            threads.removeAll { $0.id == thread.id }
            guard facts.softDeleteReceipts == true else { return }
            receipts.append(SettingsDeletedThreadReceipt(
                receiptID: "rcpt-\(thread.id)", threadID: thread.id, title: thread.title,
                machineID: thread.machineID, machineLabel: thread.machineLabel, deletedAt: Date()
            ))
        }
        func loadDeleteReceipts(machineID: String?, machines: [SettingsMachineRecord]) async throws -> [SettingsDeletedThreadReceipt] { receipts }
        func restoreDeletedThread(receiptID: String, machineID: String) async throws {
            if let undoError { throw undoError }
            restored.append(receiptID)
            receipts.removeAll { $0.receiptID == receiptID }
            threads.append(Build22SettingsFleetConnectionsTests.archived("a"))
        }
    }

    private static func archived(_ id: String, remote: String? = nil) -> SettingsArchivedThread {
        SettingsArchivedThread(
            id: id, title: "Thread \(id)", projectTitle: "goat2", machineID: "studio", machineLabel: "Studio",
            branch: nil, archivedAt: Date(timeIntervalSince1970: 100), remoteMachineName: remote
        )
    }

    private func archive(_ source: ArchiveSource) async -> SettingsArchivedThreadsViewModel {
        let model = SettingsArchivedThreadsViewModel(source: source, machines: [machine(id: "studio")])
        await model.load()
        return model
    }

    func testArchivedDeleteAsksFirstThenRemovesTheRowAndOffersUndo() async throws {
        let source = ArchiveSource([Self.archived("a"), Self.archived("b")])
        let model = await archive(source)
        XCTAssertTrue(model.offersDelete)
        XCTAssertEqual(model.swipeTitles(for: "a"), ["Unarchive", "Delete"])

        await model.requestDelete("a", locale: Locale(identifier: "en"))
        let prompt = try XCTUnwrap(model.deletePrompt)
        XCTAssertEqual(prompt.title, "Delete thread?")
        XCTAssertTrue(prompt.message.contains("“Thread a” moves to Recently deleted"), prompt.message)
        XCTAssertEqual(source.deleted, [], "nothing is deleted before the confirmation")
        model.cancelDelete()
        XCTAssertNil(model.deletePrompt)

        await model.requestDelete("a", locale: Locale(identifier: "en"))
        await model.confirmDelete()
        XCTAssertEqual(source.deleted, ["a"])
        XCTAssertEqual(model.rows.map(\.id), ["b"])
        XCTAssertEqual(model.deletedRows.map(\.threadID), ["a"], "the Recently deleted list shows it at once")
        XCTAssertEqual(model.deleteUndo?.receiptID, "rcpt-a")

        await model.undoDelete()
        XCTAssertEqual(source.restored, ["rcpt-a"])
        XCTAssertNil(model.deleteUndo)
        XCTAssertEqual(Set(model.rows.map(\.id)), ["a", "b"])
        XCTAssertTrue(model.deletedRows.isEmpty)
    }

    func testArchivedDeleteFailureKeepsTheRowAndFailedUndoKeepsTheReceipt() async throws {
        let source = ArchiveSource([Self.archived("a")])
        source.deleteError = Failure()
        let model = await archive(source)
        await model.requestDelete("a")
        await model.confirmDelete()
        XCTAssertEqual(model.rows.map(\.id), ["a"])
        XCTAssertEqual(model.deleteFailure?.message, "Host unreachable")
        XCTAssertNil(model.errorTitle, "a failed delete is not an archive load error")
        XCTAssertNil(model.deleteUndo)
        model.dismissDeleteFailure()

        source.deleteError = nil
        source.undoError = Failure(message: "Receipt expired")
        await model.requestDelete("a")
        await model.confirmDelete()
        await model.undoDelete()
        XCTAssertEqual(model.deleteFailure?.message, "Receipt expired")
        XCTAssertEqual(model.deletedRows.map(\.receiptID), ["rcpt-a"])
    }

    func testArchivedDeleteNeverPromisesRecoveryTheHostDoesNotKeep() async throws {
        let source = ArchiveSource([Self.archived("a"), Self.archived("r", remote: "Mini")])
        source.facts = SettingsArchivedThreadDeletionFacts(softDeleteReceipts: false)
        let model = await archive(source)
        XCTAssertEqual(model.swipeTitles(for: "r"), [])
        await model.requestDelete("r")
        XCTAssertNil(model.deletePrompt)
        let en = Locale(identifier: "en")
        await model.requestDelete("a", locale: en)
        XCTAssertTrue(try XCTUnwrap(model.deletePrompt).message.contains("deleted permanently"))
        source.facts = SettingsArchivedThreadDeletionFacts(softDeleteReceipts: nil)
        await model.requestDelete("a", locale: en)
        XCTAssertTrue(try XCTUnwrap(model.deletePrompt).message.contains("may be deleted permanently"))
        source.facts = SettingsArchivedThreadDeletionFacts(softDeleteReceipts: nil, remoteMachineName: "Mini")
        await model.requestDelete("a", locale: en)
        XCTAssertTrue(try XCTUnwrap(model.deletePrompt).message.contains("Only Mini can restore it"))
        await model.confirmDelete()
        XCTAssertNil(model.deleteUndo, "no receipt, no Undo")
    }

    func testArchivedDeleteSendsDeleteThreadAndReadsTheHostSoftDeleteSetting() async throws {
        let (client, bridge, _) = await liveClient()
        bridge.inner.rpcResponder = { method, _ in
            guard method == "list_delete_receipts" else { return (true, "{}", nil) }
            return (true, Self.json(["deleteReceipts": [["receiptId": "r1", "threadId": "thr-1", "title": "Old",
                                                         "deletedAt": "2026-12-22T10:00:00Z", "expiresAt": "2026-12-29T10:00:00Z"]]]), nil)
        }
        let source = GoatClientArchivedThreadsSource(client: client)
        XCTAssertTrue(source.supportsDelete)
        XCTAssertFalse(GoatClientArchivedThreadsSource(client: UnconfiguredGoatCoreClient()).supportsDelete)
        let scoped = HostScopedThreadID.format(environmentID: Self.hostID, threadID: "thr-1")
        let thread = SettingsArchivedThread(id: scoped, title: "Old", projectTitle: "", machineID: Self.hostID,
                                            machineLabel: "Studio", branch: nil, archivedAt: nil, remoteMachineName: nil)
        let facts = await source.deletionFacts(for: thread)
        XCTAssertEqual(facts.softDeleteReceipts, true)
        try await source.delete(thread)
        let call = try XCTUnwrap(bridge.inner.recordedRPCs.last { $0.method == "delete_thread" })
        XCTAssertEqual(call.environmentID, Self.hostID)
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON)?["threadId"] as? String, "thr-1")
    }

    // MARK: - P1-35 prompt suggestions

    func testPromptSuggestionsReadTheHostSwitchAndPersistAChange() async throws {
        let (client, bridge, _) = await liveClient()
        bridge.settings = #"{"promptSuggestions":false}"#
        bridge.inner.rpcResponder = { method, _ in method == "update_settings" ? (true, "{}", nil) : (true, "{}", nil) }
        let model = SettingsKeyboardPageModel(
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            promptSuggestionsServing: LivePromptSuggestionsService(client: client, machines: { [self.machine()] })
        )
        XCTAssertFalse(model.showsPromptSuggestions)
        await model.loadPromptSuggestions()
        XCTAssertEqual(model.promptSuggestions, SettingsPromptSuggestionsState(enabled: false, canWrite: true, error: nil))

        await model.setPromptSuggestions(true)
        let call = try XCTUnwrap(bridge.inner.recordedRPCs.last { $0.method == "update_settings" })
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON)?["promptSuggestions"] as? Bool, true)
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON)?.count, 1, "only this field changes")
        XCTAssertEqual(model.promptSuggestions, SettingsPromptSuggestionsState(enabled: true, canWrite: true, error: nil))

        bridge.inner.rpcResponder = { _, _ in (false, nil, "Settings file is locked") }
        await model.setPromptSuggestions(false)
        XCTAssertEqual(model.promptSuggestions?.enabled, true, "a refused change shows the saved value again")
        XCTAssertEqual(model.promptSuggestions?.error?.contains("Settings file is locked"), true)
    }

    func testPromptSuggestionsStayHiddenWithoutAHostAndReadOnlyWithoutTheScope() async {
        let (client, bridge, _) = await liveClient(scopes: ["orchestration:read"])
        bridge.settings = "{}"
        let offline = await LivePromptSuggestionsService(client: client, machines: { [self.machine(.offline)] }).load()
        XCTAssertNil(offline)
        let service = LivePromptSuggestionsService(client: client, machines: { [self.machine()] })
        let state = await service.load()
        XCTAssertEqual(state, SettingsPromptSuggestionsState(enabled: true, canWrite: false, error: nil), "the host default is on")
        let refused = await service.setEnabled(false)
        XCTAssertEqual(refused.enabled, true)
        XCTAssertNotNil(refused.error)
        XCTAssertFalse(bridge.inner.recordedRPCs.contains { $0.method == "update_settings" })
    }

    func testALatePromptSuggestionsWriteNeverPointsTheSwitchBackAtTheOldHost() async throws {
        let (client, bridge, _) = await liveClient()
        bridge.settings = #"{"promptSuggestions":true}"#
        let started = expectation(description: "the write reached the host")
        started.assertForOverFulfill = false
        let release = DispatchSemaphore(value: 0)
        bridge.inner.rpcResponder = { method, _ in
            if method == "update_settings" {
                started.fulfill()
                _ = release.wait(timeout: .now() + 10)
            }
            return (true, "{}", nil)
        }
        let machines = Machines([machine()])
        let service = LivePromptSuggestionsService(client: client, machines: { machines.records })
        _ = await service.load()
        let write = Task { await service.setEnabled(false) }
        await fulfillment(of: [started], timeout: 10)
        machines.records = []
        let reloaded = await service.load()
        XCTAssertNil(reloaded)
        release.signal()
        let late = await write.value
        XCTAssertFalse(late.canWrite, "the old host's answer cannot be changed again")
        _ = await service.setEnabled(true)
        XCTAssertEqual(bridge.inner.recordedRPCs.count { $0.method == "update_settings" }, 1, "nothing more goes to the old host")
    }

    func testTheRegistryGivesTheKeyboardPageALiveService() async {
        let (client, bridge, _) = await liveClient()
        bridge.settings = #"{"promptSuggestions":true}"#
        let context = SettingsPageContext(
            client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), identity: .preview,
            machines: { [self.machine()] }
        )
        let model = SettingsPageDestinations.keyboardModel(context, open: { _ in })
        await model.loadPromptSuggestions()
        XCTAssertTrue(model.showsPromptSuggestions)
        XCTAssertNotNil(SettingsKeyboardPage(model: model, promptSuggestionsHost: { Self.hostID }).promptSuggestions)
        XCTAssertNil(SettingsKeyboardPage(model: model, promptSuggestionsHost: { nil }).promptSuggestions, "no host, no switch")
    }

    // MARK: - P1-33 fleet thread rows

    private func thread(
        _ id: String, _ status: ThreadListStatus, machine: String = "studio", at: TimeInterval = 0,
        archived: Bool = false, sideChatOf: String? = nil
    ) -> ThreadSummary {
        ThreadSummary(
            id: id, title: "Thread \(id)", projectName: "goat2", machineName: "Studio", previewText: "", runState: status.runState,
            unreadCount: 0, isPinned: false, isArchived: archived, machineID: machine, status: status,
            updatedAt: Date(timeIntervalSince1970: at), providerID: "codex", sideChatOfThreadID: sideChatOf
        )
    }

    private func fleetSnapshot(_ threads: [ThreadSummary], status: MachineConnectionStatus = .online, running: Int? = nil) -> WorkspaceSnapshot {
        WorkspaceSnapshot(
            accountInitials: "J", activeMachine: nil,
            machines: [
                MachineSummary(id: "studio", name: "Studio", transportLabel: "LAN", status: status, activeThreadCount: 40, runningCount: running),
                MachineSummary(id: "mini", name: "Mini", transportLabel: "LAN", status: .online, activeThreadCount: 9),
            ],
            bots: [], threads: threads, inboxItems: [], librarySections: []
        )
    }

    func testFleetWorkListsRunningAndWaitingThreadsPerMachine() throws {
        let work = UsageFleetWork(snapshot: fleetSnapshot([
            thread("old", .working, at: 10), thread("new", .working, at: 20), thread("ask", .approval, at: 5),
            thread("idle", .ready), thread("failed", .failed), thread("gone", .working, archived: true),
            thread("side", .working, sideChatOf: "new"), thread("m", .input, machine: "mini"),
        ]))
        let studio = try XCTUnwrap(work.machines["studio"])
        XCTAssertEqual(studio.threads.map(\.id), ["ask", "new", "old"], "threads that need you come first, then the newest")
        XCTAssertEqual(studio.running, 2, "only running threads count, never every thread on the machine")
        XCTAssertEqual(studio.attention, 1)
        XCTAssertEqual(work.machines["mini"]?.attention, 1)
        XCTAssertEqual(work.machines["mini"]?.running, 0)
        XCTAssertEqual(studio.threads.first?.meta(locale: Locale(identifier: "en")), "Needs you · Codex")
    }

    func testFleetWorkCapsRowsReportsUnlistedThreadsAndSkipsOfflineMachines() throws {
        let many = (0..<5).map { thread("t\($0)", .working, at: TimeInterval($0)) }
        let work = try XCTUnwrap(UsageFleetWork(snapshot: fleetSnapshot(many, running: 7)).machines["studio"])
        XCTAssertEqual(work.visible(expanded: false).map(\.id), ["t4", "t3", "t2"])
        XCTAssertEqual(work.hiddenCount, 2)
        XCTAssertEqual(work.visible(expanded: true).count, 5)
        XCTAssertEqual(work.running, 7, "the host's own count wins when it knows more threads")
        XCTAssertEqual(work.unlistedCount, 2)
        let offline = try XCTUnwrap(UsageFleetWork(snapshot: fleetSnapshot(many, status: .offline, running: 3)).machines["studio"])
        XCTAssertTrue(offline.threads.isEmpty)
        XCTAssertEqual(offline.running, 0)
    }

    func testFleetThreadOpensItsThreadOnItsMachine() throws {
        let registry = GoatDestinationRegistry()
        registry.register(.thread) { _ in EmptyView() }
        let navigator = GoatNavigator(registry: registry, effects: .none, onUnregisteredRoute: { XCTFail("\($0)") })
        let row = try XCTUnwrap(UsageFleetWork(snapshot: fleetSnapshot([thread("a", .working)])).machines["studio"]?.threads.first)
        XCTAssertEqual(row.route, .thread(.existing(GoatThreadRef(environmentId: "studio", threadId: "a"))))
        XCTAssertTrue(navigator.openThreadPreservingBotOrigin(row.route))
        XCTAssertEqual(navigator.path, [row.route])
    }

    func testFleetQuotaSummaryUsesTheTightestWindowOfEachAccount() {
        let account = UsageLimitAccount(id: "c", provider: .codex, name: "dev@example.com", windows: [
            UsageLimitWindow(id: "day", label: "Daily", usedPercent: 20), UsageLimitWindow(id: "week", label: "Weekly", usedPercent: 63),
        ])
        let empty = UsageLimitAccount(id: "e", provider: .claude, name: "Claude")
        let model = UsageViewModel(initialSnapshot: UsageSnapshot(
            environments: [UsageEnvironmentRecord(id: "studio", label: "Studio", enabled: true, connected: true, limits: [account, empty])],
            peers: [UsagePeer(id: "mini", name: "Mini", viaEnvironmentID: "studio", online: true)],
            peerLimits: ["mini": [account]]
        ))
        let paired = model.fleetQuotaLines(for: "studio", feed: nil)
        XCTAssertEqual(paired.map(\.windowLabel), ["Weekly"])
        XCTAssertEqual(paired.first?.percentLeft, 37)
        XCTAssertFalse(paired.contains { $0.name.contains("dev@example.com") }, "account emails stay masked")
        XCTAssertEqual(model.fleetQuotaLines(for: "mini", feed: nil).map(\.percentLeft), [37])
        XCTAssertTrue(model.fleetQuotaLines(for: "other", feed: nil).isEmpty)
    }

    func testFleetSourceReadsTheLiveWorkspace() async throws {
        let client = PreviewGoatCoreClient(snapshot: fleetSnapshot([thread("a", .working)]), page2Threads: [])
        let work = try await UsageFleetSource(client: client).loadWork()
        XCTAssertEqual(work.machines["studio"]?.threads.map(\.id), ["a"])
    }

    // MARK: - P2-62 environment edit and diagnosis

    private final class Machines: SettingsMachinesClienting {
        var records: [SettingsMachineRecord]
        init(_ records: [SettingsMachineRecord]) { self.records = records }
        func loadMachines() async throws -> [SettingsMachineRecord] { records }
        func removeMachine(id: String) async throws {}
        func reconnectMachine(id: String) async throws -> SettingsMachineRecord { records[0] }
    }

    private func sheet(_ client: LiveGoatCoreClient, _ status: MachineConnectionStatus = .online) async -> ConnectionsSheetModel {
        let model = ConnectionsSheetModel(
            client: Machines([machine(status)]), editor: LiveConnectionsEnvironmentEditor(client: client), onAdd: {}
        )
        await model.load()
        model.toggle(Self.hostID)
        await model.loadDetails()
        return model
    }

    func testRenamingAnEnvironmentPersistsAndKeepsItsConnection() async throws {
        let (client, bridge, store) = await liveClient()
        let model = await sheet(client)
        XCTAssertTrue(model.canEditExpanded)
        XCTAssertEqual(model.labelDraft, "Studio")
        XCTAssertEqual(model.addressDraft, "")
        XCTAssertFalse(model.canSaveEdits, "nothing changed yet")
        model.labelDraft = "   "
        await model.saveEdits()
        XCTAssertEqual(model.editError, "Environment label cannot be empty.")
        model.labelDraft = " Desk Mac "
        XCTAssertTrue(model.canSaveEdits)
        await model.saveEdits()
        XCTAssertNil(model.editError)
        XCTAssertNil(model.expandedID, "a saved row closes, as in React Native")
        XCTAssertEqual(model.records.first?.label, "Desk Mac")
        let saved = try XCTUnwrap(store.loadPairedMachines().first)
        XCTAssertEqual(saved.displayName, "Desk Mac")
        XCTAssertEqual(saved.remoteNoisePubB64, "bm9pc2VwdWI=")
        XCTAssertEqual(saved.relays, [Self.relay])
        XCTAssertTrue(bridge.inner.openedSockets.isEmpty, "a rename does not reconnect")
        let machines = try await client.loadWorkspaceSnapshot().machines
        XCTAssertEqual(machines.first?.name, "Desk Mac")
    }

    func testEditingTheAddressValidatesSavesAndDialsIt() async throws {
        let (client, bridge, store) = await liveClient(record(direct: ["192.168.1.4:47021", "100.101.1.2:47021"]))
        let model = await sheet(client)
        XCTAssertEqual(model.addressDraft, "192.168.1.4:47021")
        for bad in ["studio.local", "tail1234.ts.net", "-a.tail1234.ts.net", "studio.tail1234.ts.net:0", "8.8.8.8", "192.168.1.4:0", "192.168.1.4:99999", "192.168.1.4/path", "a b"] {
            model.addressDraft = bad
            await model.saveEdits()
            XCTAssertNotNil(model.editError, bad)
            XCTAssertEqual(store.loadPairedMachines().first?.direct.first, "192.168.1.4:47021", bad)
        }
        model.addressDraft = " ws://192.168.1.9 "
        await model.saveEdits()
        XCTAssertNil(model.editError)
        let saved = try XCTUnwrap(store.loadPairedMachines().first)
        XCTAssertEqual(saved.direct, ["192.168.1.9:47021", "100.101.1.2:47021"], "only the edited address changes")
        XCTAssertEqual(saved.hostAddress, "192.168.1.9:47021")
        XCTAssertEqual(bridge.inner.openedSockets.last?.direct.first, "192.168.1.9:47021")

        // The transport resolves full MagicDNS names (goat2-mobile-transport client.rs parse_magicdns_hint).
        model.toggle(Self.hostID)
        await model.loadDetails()
        model.addressDraft = "Studio.Tail1234.ts.net."
        await model.saveEdits()
        XCTAssertNil(model.editError)
        XCTAssertEqual(store.loadPairedMachines().first?.direct.first, "studio.tail1234.ts.net:47021")
        XCTAssertEqual(store.loadPairedMachines().first?.routeKindRaw, ConnectionRouteKind.tailscaleDirect.rawValue)
        XCTAssertEqual(bridge.inner.openedSockets.last?.direct.first, "studio.tail1234.ts.net:47021")
    }

    func testClearingTheAddressNeedsARelay() async throws {
        let (client, _, store) = await liveClient(record(relays: [], direct: ["10.0.0.4:47021"]))
        let model = await sheet(client)
        model.addressDraft = ""
        await model.saveEdits()
        XCTAssertNotNil(model.editError)
        XCTAssertEqual(store.loadPairedMachines().first?.direct, ["10.0.0.4:47021"])

        let (relayed, _, relayedStore) = await liveClient(record(direct: ["10.0.0.4:47021"]))
        let second = await sheet(relayed)
        second.addressDraft = ""
        await second.saveEdits()
        XCTAssertNil(second.editError)
        let saved = try XCTUnwrap(relayedStore.loadPairedMachines().first)
        XCTAssertEqual(saved.direct, [])
        XCTAssertEqual(saved.hostAddress, Self.relay)
        XCTAssertEqual(saved.routeKindRaw, ConnectionRouteKind.penRelay.rawValue)
    }

    func testAnAccountManagedEnvironmentIsNotEditable() async {
        let (client, _, _) = await liveClient(record(keyRef: "goat.native.cloud.identity.x"))
        let model = await sheet(client)
        XCTAssertFalse(model.canEditExpanded)
        XCTAssertNotNil(model.managedNote)
    }

    func testAnOfflineEnvironmentShowsTheLastTransportFailure() async throws {
        let (client, bridge, _) = await liveClient(online: false)
        client.lock.withLock {
            client.socketGenerationByEnv[Self.hostID] = 3
            client.reconnectAttemptByEnv[Self.hostID] = 2
            client.connectionStatusByEnv[Self.hostID] = .offline
        }
        // The newest dial has no result yet: the diagnosis uses the last one that closed.
        bridge.setSocketInfo("pen-\(Self.hostID)-2", environmentID: Self.hostID, code: 4404, error: "node offline (4404) trace_id=abc12345def")
        let model = await sheet(client, .offline)
        let diagnosis = try XCTUnwrap(model.diagnosis)
        XCTAssertEqual(diagnosis.headline, "Studio is not connected to the relay")
        XCTAssertEqual(diagnosis.hops.map(\.result), [.ok, .ok, .failed])
        XCTAssertFalse(diagnosis.steps.isEmpty)
        let facts = Dictionary(uniqueKeysWithValues: diagnosis.facts.map { ($0.label, $0.value) })
        XCTAssertEqual(facts["Close code"], "4404")
        XCTAssertEqual(facts["Attempts"], "2")
        XCTAssertEqual(facts["Route"], "Relay")
        XCTAssertEqual(facts["Trace ID"], "abc12345def")
        XCTAssertTrue(diagnosis.reportText(host: "Studio").contains("FAILED"))
    }

    func testDiagnosisNamesTheFailedPartAndTheNextStep() throws {
        func diagnose(
            _ status: MachineConnectionStatus, code: UInt16? = nil, refusal: String? = nil, relays: Bool = true,
            address: String? = nil, offline: Bool = false
        ) -> ConnectionDiagnosis? {
            ConnectionDiagnosis.diagnose(
                host: "Studio", status: status,
                failure: ConnectionFailureReport(closeCode: code, refusalReason: refusal, error: nil, attempts: 0),
                usesRelay: relays, address: address, isPhoneOffline: offline, appVersion: "1.0"
            )
        }
        XCTAssertNil(diagnose(.online, code: 4404), "a working connection has no diagnosis")
        XCTAssertNil(diagnose(.connecting), "a first attempt has not failed")
        XCTAssertEqual(diagnose(.offline, offline: true)?.hops.first?.result, .failed)
        XCTAssertEqual(diagnose(.offline, offline: true)?.headline, "This phone is offline")
        let revoked = try XCTUnwrap(diagnose(.authExpired, code: 4401))
        XCTAssertEqual(revoked.headline, "GOAT on Studio did not accept this phone")
        XCTAssertTrue(revoked.steps.contains { $0.contains("pair") })
        XCTAssertEqual(diagnose(.offline, code: 4403)?.hops.map(\.result), [.ok, .failed, .unchecked])
        XCTAssertEqual(diagnose(.offline, code: 4408)?.headline, "Studio did not answer in time")
        let lan = try XCTUnwrap(diagnose(.offline, code: 1006, relays: false, address: "192.168.1.4:47021"))
        XCTAssertEqual(lan.hops.map(\.id), [.phone, .host], "a direct-only machine has no relay step")
        XCTAssertTrue(lan.suggestsLocalNetworkSettings)
        XCTAssertFalse(try XCTUnwrap(diagnose(.offline, code: 4404)).suggestsLocalNetworkSettings)
        let unknown = try XCTUnwrap(diagnose(.offline))
        XCTAssertEqual(unknown.hops.map(\.result), [.unchecked, .unchecked, .failed], "steps nobody checked are not called working")
    }

    func testTheAppGivesTheSheetAnEditor() async throws {
        let (client, _, _) = await liveClient()
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let workspace = WorkspaceViewModel(client: client, identity: .preview, navigator: navigator)
        await workspace.refresh()
        let model = GoatAppDestinations.connectionsModel(workspace: workspace)
        model.toggle(Self.hostID)
        await model.loadDetails()
        XCTAssertTrue(model.canEditExpanded)
    }

    // MARK: - P2-63 machine provider status and update check

    private func account(_ id: String, auth: String, status: String?, email: String? = nil, installed: Bool = true, enabled: Bool = true) -> SettingsProviderAccount {
        SettingsProviderAccount(
            instanceID: id, driver: id, displayName: nil, enabled: enabled, installed: installed, authStatus: auth, authType: nil,
            email: email, canLogout: nil, canAuthenticate: nil, documentationURL: nil, modelRoute: nil, status: status, authSourceInstanceID: id
        )
    }

    func testMachineDetailListsProviderSignInStates() async throws {
        let rows = SettingsMachineProviderStatusRow.rows([
            account("codex", auth: "authenticated", status: "ready"),
            // The host reports a signed-out or rejected provider with status error too (codex probe.rs:427, claude probe.rs:363).
            account("claudeAgent", auth: "unauthenticated", status: "error", email: "dev@example.com"),
            account("cursor", auth: "unauthenticated", status: "error"),
            account("grok", auth: "authenticated", status: "error"),
            account("pi", auth: "unknown", status: "warning", installed: false),
            account("muse", auth: "authenticated", status: "ready", enabled: false),
        ])
        XCTAssertEqual(rows.map(\.name), ["Codex", "Claude", "Cursor", "Grok", "Pi"], "providers turned off are not listed")
        XCTAssertEqual(rows.map(\.state), [.signedIn, .expired, .signedOut, .error, .notInstalled])
        XCTAssertFalse(rows.contains { $0.statusText(locale: Locale(identifier: "en")).contains("@") }, "account emails stay hidden")

        let client = PreviewGoatCoreClient()
        let machines = PreviewGoatCoreFixtures.sampleMachines.map(SettingsMachineRecord.init(summary:))
        let context = SettingsPageContext(client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
                                          identity: .preview, machines: { machines }, scope: SettingsScopeStore())
        let model = SettingsPageDestinations.machineDetailModel(context, environmentID: "mac-studio", open: { _ in })
        await model.load()
        XCTAssertFalse(model.providerStatusRows.isEmpty)
        XCTAssertTrue(model.showsProviderSection)
        XCTAssertFalse(model.providerSignInActions.isEmpty, "the sign-in action stays next to the status")
    }

    private func detail(_ client: LiveGoatCoreClient) async -> SettingsMachineDetailViewModel {
        let context = SettingsPageContext(client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
                                          identity: .preview, machines: { [self.machine()] }, scope: SettingsScopeStore())
        let model = SettingsPageDestinations.machineDetailModel(context, environmentID: Self.hostID, open: { _ in })
        await model.load()
        return model
    }

    func testCheckForUpdatesAsksThisMachineOnly() async throws {
        let (client, bridge, _) = await liveClient()
        bridge.inner.rpcResponder = { method, _ in
            guard method == "fleet_update_check" else { return (true, "{}", nil) }
            return (true, Self.json(["fleetUpdateCheck": [
                "checkedAt": "2026-12-22T10:00:00Z", "checkingMore": false, "timedOutHosts": [String](), "errors": [[String: Any]](),
                "appAndServers": [["id": "goat", "updateAvailable": true], ["id": "host", "updateAvailable": false]],
                "runtimes": [["id": "codex", "updateAvailable": true], ["id": "claude", "updateAvailable": true], ["id": "pi", "updateAvailable": false]],
            ]]), nil)
        }
        let model = await detail(client)
        XCTAssertTrue(model.canCheckForUpdates)
        XCTAssertNil(model.updateCheckText)
        await model.checkForUpdates()
        let call = try XCTUnwrap(bridge.inner.recordedRPCs.last { $0.method == "fleet_update_check" })
        let params = LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON)
        XCTAssertEqual(params?["hosts"] as? [String], ["local"], "a phone may only ask the machine itself")
        XCTAssertEqual(params?["force"] as? Bool, true)
        XCTAssertEqual(model.updateCheckText, "Server updates: 1 · Runtime updates: 2")
        XCTAssertFalse(model.isCheckingForUpdates)

        for check in [["errors": [["host": "local"]]], ["runtimes": [["updateAvailable": false, "reason": "latest_version_feed_unreachable"]]],
                      ["appAndServers": [["updateAvailable": false, "reason": "unable to determine latest release version"]]]].map({ Self.json(["fleetUpdateCheck": $0]) }) {
            bridge.inner.rpcResponder = { _, _ in (true, check, nil) }
            await model.checkForUpdates()
            XCTAssertEqual(model.updateCheckText, "Could not check every update source. Try again.", check)
        }
        bridge.inner.rpcResponder = { _, _ in (true, Self.json(["fleetUpdateCheck": [
            "checkedAt": "2026-12-22T10:00:00Z", "appAndServers": [["id": "goat", "updateAvailable": false]],
            "runtimes": [["id": "codex", "updateAvailable": false], ["id": "pi", "reason": "latest_version_no_feed"]],
        ]]), nil) }
        await model.checkForUpdates()
        XCTAssertEqual(model.updateCheckText, "Up to date")
        bridge.inner.rpcResponder = { _, _ in (false, nil, "Update server is unreachable") }
        await model.checkForUpdates()
        XCTAssertEqual(model.updateCheckText?.contains("Update server is unreachable"), true)
    }

    // MARK: - P2-24 dictation in the scheduled task prompt

    private actor Recorder: VoiceAudioRecording {
        private(set) var cancels = 0
        func prepareToRecord() async throws {}
        func startRecording(maxDurationSeconds: Int) async throws {}
        func stopRecording() async throws -> URL? {
            let url = FileManager.default.temporaryDirectory.appendingPathComponent("b22-\(UUID().uuidString).wav")
            try Data([0]).write(to: url)
            return url
        }
        func cancelRecording() async { cancels += 1 }
        func sampleDecibels() async -> Double? { nil }
    }

    private struct Transcriber: VoiceAudioTranscribing {
        let location: VoiceTranscriptionLocation = .thisDevice
        let locale = "en-US"
        let text: String
        func prepare() async throws {}
        func transcribe(audioURL: URL) async throws -> String { text }
    }

    private struct Granted: VoicePermissionAuthorizing {
        func requestMicrophonePermission() async -> VoicePermissionStatus { .granted }
    }

    private func editor(task: GoatScheduledTask? = nil, recorder: Recorder = Recorder(), transcript: String = "then post a summary")
        -> SettingsScheduledTaskEditorModel {
        let projects = [GoatScheduledTaskProject(id: "p1", title: "GOAT 2")]
        let environments = ["studio", "mini"].map {
            SettingsScheduledTaskEditorEnvironment(id: $0, label: $0, projects: projects, timeZone: "UTC")
        }
        return SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "studio", environmentLabel: "Studio", task: task, projects: projects, timeZone: "UTC",
                mobileRoutineCrud: true, canWrite: true, availableEnvironments: environments
            ),
            createTask: { _, _ in throw Failure() }, updateTask: { _, _ in throw Failure() }, rotateWebhookSecret: { _, _ in throw Failure() },
            voiceInput: VoiceInputViewModel(permissionAuthorizer: Granted(), recorder: recorder, transcriber: Transcriber(text: transcript))
        )
    }

    func testDictationAppendsToThePromptAndLocksItWhileRecording() async {
        let model = editor()
        model.draft.title = "Daily"
        model.draft.prompt = "Check the build"
        XCTAssertTrue(model.showsDictation)
        XCTAssertTrue(model.canSubmit)
        await model.startDictation()
        XCTAssertEqual(model.voice?.state.phase, .recording)
        XCTAssertTrue(model.isPromptLocked)
        XCTAssertFalse(model.canSubmit, "a task is not saved before its transcript arrives")
        await model.finishDictation()
        XCTAssertEqual(model.draft.prompt, "Check the build then post a summary")
        XCTAssertFalse(model.isPromptLocked)
        XCTAssertTrue(model.canSubmit)

        model.draft.prompt = ""
        await model.startDictation()
        await model.finishDictation()
        XCTAssertEqual(model.draft.prompt, "then post a summary")
    }

    func testDictationNeverOverwritesAPromptThatChangedAndStopsWithThePage() async {
        let recorder = Recorder()
        let model = editor(recorder: recorder)
        model.draft.prompt = "One"
        await model.startDictation()
        model.draft.prompt = "Two"
        await model.finishDictation()
        XCTAssertEqual(model.draft.prompt, "Two")
        XCTAssertEqual(model.voice?.state.phase, .error)
        model.voice?.dismissError()

        await model.startDictation()
        model.selectEnvironment("mini")
        await waitUntilPolled("dictation stops with its environment") { model.voice?.state.blocksSubmission == false }
        await model.startDictation()
        model.handleDisappear()
        await waitUntilPolled("dictation stops when the page closes") { model.voice?.state.blocksSubmission == false }
        await waitUntilPolled("the microphone is released") { await recorder.cancels >= 2 }
        XCTAssertEqual(model.draft.prompt, "Two")
    }

    func testDictationIsHiddenWithoutATranscriberAndForWebhookTasks() {
        let webhook = GoatScheduledTask(id: "w", projectID: "p1", title: "Hook", prompt: "Run", enabled: true, schedule: .webhook, notificationPolicy: "all_runs")
        XCTAssertFalse(editor(task: webhook).showsDictation)
        let silent = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "studio", environmentLabel: "Studio", task: nil, projects: [], timeZone: nil,
                mobileRoutineCrud: true, canWrite: true, availableEnvironments: []
            ),
            createTask: { _, _ in throw Failure() }, updateTask: { _, _ in throw Failure() }, rotateWebhookSecret: { _, _ in throw Failure() },
            voiceInput: VoiceInputViewModel(permissionAuthorizer: Granted(), recorder: Recorder(), transcriber: nil)
        )
        XCTAssertFalse(silent.showsDictation)
    }
}

/// Answers one-shot settings reads with the scripted host settings and reports how a socket closed.
private final class B22HostBridge: NativeClientBridgeProtocol, NativeShellStoreR18ABridge, @unchecked Sendable {
    let inner = FakeNativeClientBridge()
    private let lock = NSLock()
    private var settingsJSON = "{}"
    private var socketInfo: [String: NativeManagedSocketInfo] = [:]

    var settings: String {
        get { lock.withLock { settingsJSON } }
        set { lock.withLock { settingsJSON = newValue } }
    }

    func setSocketInfo(_ socketID: String, environmentID: String, code: UInt16, error: String?) {
        let info = NativeManagedSocketInfo(
            environmentID: environmentID, socketID: socketID, generation: 1, attachmentEpoch: 0, connected: false,
            isRelay: true, isDirect: false, closeCode: code, closeReason: nil, clean: false, refusalReason: nil,
            error: error, includeSchemaBinary: false
        )
        lock.withLock { socketInfo[socketID] = info }
    }

    func managedSocketInfo(socketID: String) throws -> NativeManagedSocketInfo? { lock.withLock { socketInfo[socketID] } }
    func queryRootCardsPageV3(_ query: NativeRootCardsPageQuery) throws -> NativeShellCardsPageV3 {
        NativeShellCardsPageV3(cards: [], rawPayloadJSONs: [], nextCursor: nil, hasMore: false)
    }
    func shellSummaryV3() throws -> NativeShellSummaryRecord { throw GoatCoreError.coreBindingNotAttached(operation: "shellSummary") }
    func hydrateCardIndexes() throws -> UInt64 { 0 }

    func sendRawText(socketID: String, text: String) throws {
        try inner.sendRawText(socketID: socketID, text: text)
        guard let frame = LiveGoatCoreClientProjections.parseJSONObject(text), frame["type"] as? String == "subscribe_settings",
              let subID = frame["subId"] as? String else { return }
        let reply = #"{"type":"settings","subId":"\#(subID)","settings":\#(settings)}"#
        Task { [inner] in
            inner.emitInboundFrame(environmentID: "11111111-2222-3333-4444-555555555555", socketID: socketID, rawJSON: reply)
        }
    }

    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
    func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
    func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
    func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
    func canonicalMethodName(_ method: String) -> String { method }
    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
        try inner.openManagedSocket(environmentID: environmentID, request: request)
    }
    func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
    func sendRpcRequest(
        socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?
    ) throws -> String {
        try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON,
                                 clientRequestID: clientRequestID, timeoutMs: timeoutMs)
    }
    func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
        try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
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
    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { [] }
    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { [] }
    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { nil }
    func enqueueOutbox(
        entryID: String, clientRequestID: String, environmentID: String, scopeID: String,
        kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
    ) throws -> NativeOutboxEntryRecord {
        try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID,
                                kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
    }
    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { [] }
    func ackOutboxDelivered(clientRequestID: String) throws {}
    func cancelOutbox(entryID: String) throws -> Bool { false }
    func retryOutbox(entryID: String) throws -> Bool { false }
    func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
        try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs)
    }
    func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
    func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
    func trimMemory() -> NativeTrimReport { inner.trimMemory() }
    func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
    func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
        inner.setSocketCloseDetailHandler(handler)
    }
}
