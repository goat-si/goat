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

    // MARK: - P2-62 environment edit and diagnosis

    private final class Machines: SettingsMachinesClienting {
        var records: [SettingsMachineRecord]
        init(_ records: [SettingsMachineRecord]) { self.records = records }
        func loadMachines() async throws -> [SettingsMachineRecord] { records }
        func removeMachine(id: String) async throws {}
        func reconnectMachine(id: String) async throws -> SettingsMachineRecord { records[0] }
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
