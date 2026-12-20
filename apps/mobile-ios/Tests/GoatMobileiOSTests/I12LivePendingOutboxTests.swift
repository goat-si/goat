import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class I12LivePendingOutboxTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("i12-\(UUID())")
    private let bridge = FakeNativeClientBridge()
    private let uploadError = "Attachment upload failed. Retry to send this message."

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func liveClient() -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.group")
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock { client.machineOrder = ["a", "b"] }
        return client
    }

    private func list(_ client: any GoatCoreClientProtocol) -> NewTaskPendingDraftList {
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        return NewTaskPendingDraftList(store: store, client: client, open: { _ in })
    }

    private func entry(
        _ id: String = "new-thread-m", _ status: String = "queued", env: String = "a",
        kind: NativeOutboxKind = .threadMessage, error: String? = nil
    ) -> NativeOutboxEntryRecord {
        NativeOutboxEntryRecord(
            entryID: id, clientRequestID: "cmd-\(id)", environmentID: env, scopeID: "t", kind: kind,
            payloadJSON: #"{"kind":"user","projectId":"p","text":"Hello","cwd":"/repo","workspaceStrategy":{"type":"worktree","baseRef":"topic"},"attachments":[{"name":"a.png"}]}"#,
            status: status, lastError: error, createdAtMs: 123456
        )
    }

    #if canImport(GoatClientCore)
    func testNativeOutboxWakeRefreshesEnqueueAndDeliveryWithoutWorkspaceEvents() async throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let native = try UniFFINativeClientBridge(
            conversationsDBPath: directory.appendingPathComponent("conversations.sqlite").path,
            shellStorePath: directory.appendingPathComponent("shell.sqlite").path
        )
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.group")
        let client = LiveGoatCoreClient(bridge: native, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock { client.machineOrder = ["a"] }
        let pending = list(client)
        await pending.refreshSubmissionStates()
        XCTAssertTrue(pending.drafts.isEmpty)
        let fixture = entry()
        _ = try native.enqueueOutbox(
            entryID: fixture.entryID, clientRequestID: fixture.clientRequestID, environmentID: "a",
            scopeID: "t", kind: .threadMessage, payloadJSON: fixture.payloadJSON, attachmentPaths: []
        )
        guard await waitUntilPolled("pending draft appears after enqueue", timeout: .seconds(2), { pending.drafts.count == 1 }) else { return }
        let outbox = native.composerOutbox
        let now = UInt64(Date().timeIntervalSince1970 * 1000)
        let dispatched = try outbox.takeReadyForDispatch(
            environmentId: "a", socketGeneration: 1, nowMs: now, maxEntries: 1
        )
        XCTAssertEqual(dispatched.map(\.clientRequestId), [fixture.clientRequestID])
        guard await waitUntilPolled("sending draft is hidden after dispatch", timeout: .seconds(2), { pending.drafts.isEmpty }) else { return }
        // Supply the exact RN failure to the real handle. The iOS uploader does not emit it yet.
        _ = try outbox.recordPermanentFailure(
            clientRequestId: fixture.clientRequestID, socketGeneration: 1, error: uploadError, nowMs: now
        )
        guard await waitUntilPolled("failed upload exposes retry", timeout: .seconds(2), { pending.drafts.first?.canRetryUpload == true }) else { return }
        let failed = try XCTUnwrap(pending.drafts.first)
        let retryError = await pending.retryUpload(failed)
        XCTAssertNil(retryError)
        let queued = try native.listOutbox(environmentID: "a", scopeID: "")
        XCTAssertEqual(queued.map(\.clientRequestID), [fixture.clientRequestID])
        XCTAssertEqual(queued.first?.status, "queued")
        XCTAssertNil(queued.first?.waitReason)
        XCTAssertEqual(pending.drafts.first?.canRetryUpload, false)
        try native.ackOutboxDelivered(clientRequestID: fixture.clientRequestID)
        guard await waitUntilPolled("pending draft clears after acknowledgement", timeout: .seconds(2), { pending.drafts.isEmpty }) else { return }
        XCTAssertTrue(try native.listOutbox(environmentID: "a", scopeID: "").isEmpty)
        XCTAssertEqual(try outbox.handleStats().outboxPendingChanges, 0)
        XCTAssertEqual(try outbox.handleStats().listenerFailures, 0)
    }
    #endif

    func testUnfilteredBridgeListingProjectsOnlyPendingCreationsAcrossMachines() async throws {
        let client: any GoatCoreClientProtocol = liveClient()
        XCTAssertTrue(client.servesPendingNewThreadCreations)
        bridge.outboxEntries = [
            entry(), entry(), entry("outbox-reply"), entry("new-thread-approval", kind: .offlineApproval),
            entry("new-thread-done", "delivered"), entry("new-thread-"), entry("new-thread-foreign", env: "c"),
            entry("new-thread-m-2", "sending", env: "b", error: uploadError)
        ]
        let rows = try await client.pendingNewThreadCreations()
        XCTAssertEqual(Set(rows.map(\.messageId)), ["m", "m-2"])
        XCTAssertEqual(rows.count, 2)
        let queued = try XCTUnwrap(rows.first { $0.messageId == "m" })
        XCTAssertEqual(queued.threadRef, GoatThreadRef(environmentId: "a", threadId: "t"))
        XCTAssertEqual(queued.outboxEntryID, "new-thread-m")
        XCTAssertEqual(queued.status, .queued)
        XCTAssertEqual(queued.projectId, "p")
        XCTAssertNil(queued.projectTitle)
        XCTAssertEqual(queued.branch, "topic")
        XCTAssertEqual(queued.cwd, "/repo")
        XCTAssertEqual(queued.text, "Hello")
        XCTAssertEqual(queued.attachmentCount, 1)
        XCTAssertEqual(queued.createdAt, Date(timeIntervalSince1970: 123.456))
        let sending = try XCTUnwrap(rows.first { $0.environmentId == "b" })
        XCTAssertEqual(sending.status, .sending)
        XCTAssertNil(sending.waitReason)
        XCTAssertEqual(NewTaskPendingDrafts.rows(from: [], pendingCreations: rows).map(\.messageId), ["m"])
        XCTAssertTrue(bridge.openedSockets.isEmpty)
    }

    func testOfflineEnqueueNotifiesOnceAndDeleteClearsStatusAndRefreshes() async throws {
        let client = liveClient()
        let pending = list(client)
        let changes = ChangeCount()
        let token = changes.observe(client)
        defer { NotificationCenter.default.removeObserver(token) }
        let request = NewTaskEnqueueRequest(
            threadId: "t", commandId: "cmd", messageId: "m", createdAt: Date(),
            environmentId: "a", projectId: "p", cwd: "/repo", workspace: .init(),
            currentCheckoutBranch: nil, configuration: .init(), text: "Hello", attachments: []
        )
        _ = try await client.enqueueNewThread(request)
        _ = try await client.enqueueNewThread(request)
        let reopened = liveClient()
        _ = try await reopened.enqueueNewThread(request)
        XCTAssertEqual(bridge.outboxEntries.count, 1)
        XCTAssertEqual(changes.count, 1)
        guard await waitUntilPolled("offline enqueue shows one pending draft", timeout: .seconds(2), { pending.drafts.count == 1 }) else { return }
        let row = try XCTUnwrap(pending.drafts.first)
        XCTAssertTrue(row.canDelete)
        let error = await pending.deletePendingTask(row)
        XCTAssertNil(error)
        XCTAssertEqual(changes.count, 2)
        XCTAssertTrue(bridge.outboxEntries.isEmpty)
        let status = try await client.newThreadEnqueueStatus(messageId: "m")
        XCTAssertNil(status)
        XCTAssertTrue(pending.drafts.isEmpty)
        XCTAssertTrue(bridge.recordedRPCs.isEmpty)
    }

    func testAttachmentOnlyCreationUsesPathCountAndScopedProjectMetadata() async throws {
        let client = liveClient()
        client.frames.catalog.updateProjects(from: ["projects": [["id": "p", "title": "Other"]]], environmentID: "a")
        client.frames.catalog.updateProjects(from: ["projects": [["id": "p", "title": "Project"]]], environmentID: "b")
        bridge.outboxEntries = [NativeOutboxEntryRecord(
            entryID: "new-thread-local", clientRequestID: "cmd", environmentID: "b", scopeID: "t",
            kind: .threadMessage,
            payloadJSON: #"{"kind":"user","projectId":"p","workspaceStrategy":{"type":"root","branch":"local"}}"#,
            status: "queued", lastError: "Host busy", createdAtMs: 42, attachmentPathCount: 2
        )]
        let rows = try await client.pendingNewThreadCreations()
        let row = try XCTUnwrap(rows.first)
        XCTAssertEqual(row.attachmentCount, 2)
        XCTAssertEqual(row.projectTitle, "Project")
        XCTAssertEqual(row.branch, "local")
        XCTAssertEqual(row.waitReason, .serverReason("Host busy"))
        let pending = NewTaskPendingDrafts.rows(from: [], pendingCreations: rows, environmentGate: { _ in (true, true) })
        XCTAssertEqual(pending.count, 1)
        XCTAssertFalse(try XCTUnwrap(pending.first).canRetryUpload)
    }

    func testUploadFailureRetryRequeuesSameEntryWithoutSendingInput() async throws {
        let client = liveClient()
        let pending = list(client)
        let changes = ChangeCount()
        let token = changes.observe(client)
        defer { NotificationCenter.default.removeObserver(token) }
        bridge.outboxEntries = [entry("new-thread-m", "failed", error: uploadError)]
        let rows = try await client.pendingNewThreadCreations()
        XCTAssertEqual(rows.first?.waitReason, .uploadRetryExhausted)
        XCTAssertEqual(rows.first?.status, .failed(uploadError))
        await pending.refreshSubmissionStates()
        let failed = try XCTUnwrap(pending.drafts.first)
        XCTAssertTrue(failed.canRetryUpload)
        let error = await pending.retryUpload(failed)
        XCTAssertNil(error)
        XCTAssertEqual(changes.count, 1)
        XCTAssertEqual(bridge.outboxEntries.map(\.clientRequestID), ["cmd-new-thread-m"])
        XCTAssertEqual(bridge.outboxEntries.first?.status, "queued")
        XCTAssertEqual(pending.drafts.map(\.outboxEntryID), ["new-thread-m"])
        XCTAssertFalse(try XCTUnwrap(pending.drafts.first).canRetryUpload)
        XCTAssertTrue(bridge.recordedRPCs.isEmpty)
    }

    func testCreationRetryReturnsTheActualQueuedMessageAndClearsTheWaitReason() async throws {
        let client = liveClient()
        let failed = entry("new-thread-m", "failed", error: uploadError)
        bridge.outboxEntries = [failed]
        let projected = LiveGoatCoreClientProjections.projectOutboxEntries([failed])
        XCTAssertEqual(projected.first?.waitReason, .uploadRetryExhausted)
        let message = try await client.retryOutboxMessage(entryID: failed.entryID)
        XCTAssertEqual(message.body, "Hello")
        XCTAssertEqual(message.createdAt, Date(timeIntervalSince1970: 123.456))
        guard case .queued(let queued) = message.localTime else { return XCTFail("Retry only requeues the entry") }
        XCTAssertEqual(queued.id, failed.entryID)
        XCTAssertEqual(queued.status, .queued)
        XCTAssertNil(queued.waitReason)
        XCTAssertTrue(bridge.recordedRPCs.isEmpty)
    }

    func testRefreshFromHiddenSendingThroughBackoffToDelivery() async throws {
        let client = liveClient()
        let pending = list(client)
        bridge.outboxEntries = [entry("new-thread-m", "sending")]
        await pending.refreshSubmissionStates()
        XCTAssertTrue(pending.drafts.isEmpty)
        bridge.outboxEntries = [entry(error: "socket reconnected before delivery ack")]
        NotificationCenter.default.post(name: .goatPendingOutboxDidChange, object: client)
        guard await waitUntilPolled("pending draft appears after notification refresh", timeout: .seconds(2), { pending.drafts.count == 1 }) else { return }
        let rows = try await client.pendingNewThreadCreations()
        XCTAssertEqual(rows.first?.waitReason, .deliveryUncertain)
        XCTAssertFalse(try XCTUnwrap(pending.drafts.first).canRetryUpload)
        try bridge.ackOutboxDelivered(clientRequestID: "cmd-new-thread-m")
        NotificationCenter.default.post(name: .goatPendingOutboxDidChange, object: client)
        guard await waitUntilPolled("pending draft clears after delivery", timeout: .seconds(2), { pending.drafts.isEmpty }) else { return }
    }

    func testListingErrorRetainsRowsAndRetryReadsAgain() async throws {
        let pending = list(liveClient())
        bridge.outboxEntries = [entry()]
        await pending.refreshSubmissionStates()
        bridge.outboxReadError = .rpcFailure(message: "Outbox busy")
        await pending.refreshSubmissionStates()
        XCTAssertEqual(pending.drafts.count, 1)
        XCTAssertTrue(pending.pendingCreationsError?.contains("Outbox busy") == true)
        bridge.outboxEntries = []
        bridge.outboxReadError = nil
        await pending.retryPendingCreations()
        XCTAssertNil(pending.pendingCreationsError)
        XCTAssertTrue(pending.drafts.isEmpty)
    }

    func testMissingEntryRefusesDeleteAndRetryWithoutSuccessNotification() async {
        let client = liveClient()
        let changes = ChangeCount()
        let token = changes.observe(client)
        defer { NotificationCenter.default.removeObserver(token) }
        do {
            try await client.cancelOutboxMessage(entryID: "new-thread-m")
            XCTFail("Missing entry reported as deleted")
        } catch { XCTAssertTrue(error is GoatCoreError) }
        do {
            _ = try await client.retryOutboxMessage(entryID: "new-thread-m")
            XCTFail("Missing entry reported as retried")
        } catch { XCTAssertTrue(error is GoatCoreError) }
        XCTAssertEqual(changes.count, 0)
    }

    func testUnavailableClientAndDeferredCutoverDoNotStartBeforeUnlock() async throws {
        let unavailable = UnconfiguredGoatCoreClient()
        XCTAssertFalse(unavailable.servesPendingNewThreadCreations)
        let pending = list(unavailable)
        await pending.refreshSubmissionStates()
        XCTAssertNil(pending.pendingCreationsError)
        let provider = MutableProtectedDataProvider(initial: false)
        let bridge = bridge
        let bootstrap = GoatAppBootstrap(
            identity: .preview, protectedDataGate: ProtectedDataGate(provider: provider),
            taskRunner: NoOpBgTaskRunner(), keychainBackend: InMemoryKeychainForRealHub(),
            cacheDirectoryOverride: directory, bridgeFactory: { _, _, _ in bridge }
        )
        let client = bootstrap.coreClient
        XCTAssertFalse(client.servesPendingNewThreadCreations)
        do {
            _ = try await client.pendingNewThreadCreations()
            XCTFail("Locked cutover must refuse listing")
        } catch {
            XCTAssertNil(bootstrap.existingLiveClientIfInitialized())
            XCTAssertNil(bridge.wakeCallback)
        }
        provider.unlock()
        _ = try await client.pendingNewThreadCreations()
        XCTAssertTrue(client.servesPendingNewThreadCreations)
        let live = try XCTUnwrap(bootstrap.existingLiveClientIfInitialized() as? LiveGoatCoreClient)
        live.lock.withLock { live.machineOrder = ["a"] }
        bridge.outboxEntries = [entry()]
        let forwarded = try await client.pendingNewThreadCreations()
        XCTAssertEqual(forwarded.map(\.messageId), ["m"])
    }
}

private final class ChangeCount: @unchecked Sendable {
    private let lock = NSLock()
    private var value = 0
    var count: Int { lock.withLock { value } }

    func observe(_ client: LiveGoatCoreClient) -> any NSObjectProtocol {
        NotificationCenter.default.addObserver(forName: .goatPendingOutboxDidChange, object: nil, queue: nil) { [self] note in
            guard note.object as? LiveGoatCoreClient === client else { return }
            lock.withLock { value += 1 }
        }
    }
}
