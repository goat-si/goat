import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 11 focused red-first regression tests for Threads, Outbox, Board, Mention Spinner,
/// ComposerDraftStore MainActor disk I/O, Floating Control cancellation, and MobileWireFeedBridge NSNull.
final class Build11ThreadsFixesTests: XCTestCase {
    private static let hostEnvID = "11111111-2222-3333-4444-555555555555"
    private static let penNodeID = "pennode26charbase32ident01"

    private var tempDir: URL!

    override func setUpWithError() throws {
        tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("b11-threads-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        if let tempDir {
            try? FileManager.default.removeItem(at: tempDir)
        }
    }

    // MARK: - Helpers

    private func makeMachineStore() -> NativePairedMachineStore {
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.b11.threads.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hostEnvID,
                nodeID: Self.penNodeID,
                displayName: "Studio Mac",
                remoteNoisePubB64: "bm9pc2VwdWI=",
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "studio.local",
                routeKindRaw: "penRelay"
            ),
        ])
        return store
    }

    private func makeLiveClient(
        bridge: any NativeClientBridgeProtocol,
        store: NativePairedMachineStore? = nil,
        connected: Bool = true
    ) -> LiveGoatCoreClient {
        let machineStore = store ?? makeMachineStore()
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: machineStore,
            botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000,
            enableNetworkMonitor: false
        )
        if connected {
            client.lock.withLock {
                client.socketIDByEnv[Self.hostEnvID] = "sock-1"
                client.connectionStatusByEnv[Self.hostEnvID] = .online
            }
        }
        return client
    }

    // MARK: - P0-1: NewTaskPendingDraftList empty-cache short-circuit, debounce/throttle & cancellation

    @MainActor
    func testP01DeferredCutoverUnlockLoadsPendingCreationsAfterColdStart() async throws {
        let preview = PreviewGoatCoreClient()
        var ctx = preview.newTaskContext
        for i in ctx.environments.indices where ctx.environments[i].id == "macbookpro2" {
            ctx.environments[i].phase = .offline
            ctx.environments[i].canOperate = false
        }
        preview.newTaskContext = ctx
        _ = try await preview.enqueueNewThread(NewTaskEnqueueRequest(
            threadId: "thr-unlock-1",
            commandId: "cmd-unlock-1",
            messageId: "msg-unlock-1",
            createdAt: Date(timeIntervalSince1970: 1_700_000_000),
            environmentId: "macbookpro2",
            projectId: "proj-goat-mbp",
            cwd: "/Users/jun/src/goat",
            workspace: NewTaskWorkspaceSelection(),
            currentCheckoutBranch: "main",
            configuration: ComposerConfiguration(),
            text: "Survives cold start cutover",
            attachments: []
        ))
        let provider = MutableProtectedDataProvider(initial: false)
        let protectedGate = ProtectedDataGate(provider: provider)
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedGate
        )
        let gated = CutoverGatedGoatCoreClient(
            underlying: preview,
            cutoverGate: BootstrapCutoverGate(
                migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedGate)
            )
        )
        let store = NewTaskDraftStore(
            fileURL: tempDir.appendingPathComponent("unlock-drafts.json"),
            scheduler: { _, work in work() }
        )
        let list = NewTaskPendingDraftList(
            store: store,
            client: gated,
            environmentGate: { _ in (false, false) },
            refreshDebounceDuration: .milliseconds(15),
            refreshMinInterval: .milliseconds(30),
            open: { _ in }
        )

        // Cold-start refresh before cutover unlock must NOT permanently mark outbox confirmed empty.
        XCTAssertFalse(gated.servesPendingNewThreadCreations)
        await list.refreshSubmissionStates()
        XCTAssertTrue(list.drafts.isEmpty)

        // Once unlocked and cutover completes (e.g. initial workspace load), workspace change must query outbox.
        provider.unlock()
        _ = try await gated.loadWorkspaceSnapshot()
        XCTAssertTrue(gated.servesPendingNewThreadCreations)
        NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        let surfaced = await waitUntilPolled("pending creation surfaced after unlock", timeout: .seconds(2)) {
            list.drafts.count == 1
        }
        XCTAssertTrue(surfaced)
        XCTAssertEqual(list.drafts.first?.title, "Survives cold start cutover")
    }

    private final class Build11OutboxTestBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        var throwCancellationOnListOutbox = false
        var throwConflictOnAck = false
        var uploadedRequests: [PenHttpUploadRequest] = []

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
            try inner.openManagedSocket(environmentID: environmentID, request: request)
        }
        func closeManagedSocket(socketID: String, reason: String) {
            inner.closeManagedSocket(socketID: socketID, reason: reason)
        }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
            try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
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
            entryID: String, clientRequestID: String, environmentID: String, scopeID: String,
            kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
        ) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(
                entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
                scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths
            )
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
            if lock.withLock({ throwCancellationOnListOutbox }) {
                throw CancellationError()
            }
            return try inner.listOutbox(environmentID: environmentID, scopeID: scopeID)
        }
        func ackOutboxDelivered(clientRequestID: String) throws {
            if lock.withLock({ throwConflictOnAck }) {
                throw GoatCoreError.rpcFailure(message: "Conflict: lifetime_attempts == 0")
            }
            try inner.ackOutboxDelivered(clientRequestID: clientRequestID)
        }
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
        func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
            inner.setSocketCloseDetailHandler(handler)
        }
        func penHttpUpload(
            request: PenHttpUploadRequest,
            progress: @escaping @Sendable (UInt64, UInt64) -> Void
        ) async throws -> PenHttpUploadResponse {
            lock.withLock { uploadedRequests.append(request) }
            progress(12, 12)
            return PenHttpUploadResponse(
                status: 200,
                contentType: "application/json",
                body: #"{"type":"file","id":"att_uploaded_1","name":"notes.txt","mimeType":"text/plain","sizeBytes":12,"blob":{"path":"blobs/att_uploaded_1","sizeBytes":12}}"#
            )
        }
    }

    // MARK: - P1-5: Outbox attachments preserved & retryOutboxMessage succeeds after restart

    func testP15QueueOutboxPreservesAttachmentsAndRetrySucceedsAfterRestart() async throws {
        let fileURL = tempDir.appendingPathComponent("notes.txt")
        try Data("hello outbox".utf8).write(to: fileURL)
        let attachment = ComposerAttachmentItem(
            id: "att-local-1",
            fileName: "notes.txt",
            mimeType: "text/plain",
            sizeLabel: "12 B",
            localURI: fileURL.absoluteString
        )

        let bridge = Build11OutboxTestBridge()
        let store = makeMachineStore()
        let firstClient = makeLiveClient(bridge: bridge, store: store, connected: false)
        let scoped = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-att-1")

        // 1. Queue while offline with an attachment.
        let queued = try await firstClient.queueOutboxMessage(
            threadID: scoped,
            text: "Queued with file",
            attachments: [attachment]
        )

        // Persisted SQLite record must preserve attachment metadata for projection & restart.
        let persisted = try XCTUnwrap(bridge.listOutbox(environmentID: Self.hostEnvID, scopeID: "").first(where: { $0.entryID == queued.id }))
        let projected = LiveGoatCoreClientProjections.projectOutboxEntries([persisted])
        XCTAssertEqual(projected.first?.attachments.map(\.id), ["att-local-1"])
        XCTAssertEqual(projected.first?.attachments.first?.localURI, fileURL.absoluteString)

        // 2. Simulate cold restart: brand-new client instance (empty in-memory outboxScopeByEntryID) + ack Conflict.
        bridge.throwConflictOnAck = true
        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "create_attachment_upload_url":
                return (true, #"{"attachmentUpload":{"attachmentId":"att_uploaded_1","relativeUrl":"/api/attachments/upload/tok_1","expiresAt":9999999999999}}"#, nil)
            case "send_input":
                return (true, #"{"inputId":"inp_srv_restart_1"}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }
        let restartedClient = makeLiveClient(bridge: bridge, store: store, connected: true)

        let retried = try await restartedClient.retryOutboxMessage(entryID: queued.id)
        XCTAssertEqual(retried.id, "inp_srv_restart_1")
        XCTAssertEqual(retried.body, "Queued with file")
        XCTAssertEqual(retried.attachments.map(\.id), ["att_uploaded_1"])
        XCTAssertEqual(bridge.uploadedRequests.count, 1, "Local outbox attachment must be uploaded on retry")
        XCTAssertTrue(
            try bridge.listOutbox(environmentID: Self.hostEnvID, scopeID: "").isEmpty,
            "Delivered cold-restart outbox entry must be cleared even when ackOutboxDelivered throws Conflict"
        )
        let sendParams = try XCTUnwrap(bridge.inner.recordedRPCs.first(where: { $0.method == "send_input" })?.paramsJSON)
        let sendObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sendParams))
        let wireAtts = try XCTUnwrap(sendObj["attachments"] as? [[String: Any]])
        XCTAssertEqual(wireAtts.count, 1)
        XCTAssertEqual(wireAtts.first?["id"] as? String, "att_uploaded_1")

        // 3. Offline retry must throw environmentOffline and never delete staged attachment files.
        let offlineClient = makeLiveClient(bridge: bridge, store: store, connected: false)
        let offlineQueued = try await offlineClient.queueOutboxMessage(
            threadID: scoped,
            text: "Offline retry keeps file",
            attachments: [attachment]
        )
        do {
            _ = try await offlineClient.retryOutboxMessage(entryID: offlineQueued.id)
            XCTFail("Offline retryOutboxMessage must throw environmentOffline")
        } catch GoatCoreError.environmentOffline {
            // expected
        }
        XCTAssertTrue(FileManager.default.fileExists(atPath: fileURL.path))
    }

    // MARK: - P1-6: ComposerDraftStore moves sync disk I/O off MainActor

    @MainActor
    func testP16ComposerDraftStoreOffMainActorHydrationDurableCopyClearAndCorruptGuard() async throws {
        let draftsURL = tempDir.appendingPathComponent("async-drafts/drafts.json")
        try FileManager.default.createDirectory(at: draftsURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        let key = ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-io")
        let seededJSON = """
        {"drafts":{"\(key)":{"attachments":[],"text":"seeded from disk","updatedAt":"2026-12-20T00:00:00Z"}},"version":1}
        """
        try Data(seededJSON.utf8).write(to: draftsURL)

        // 1. Background hydration delivers persisted text to an already-mounted ThreadDetailViewModel.
        let store = ComposerDraftStore(fileURL: draftsURL)
        let vm = ThreadDetailViewModel(
            threadID: "thr-io",
            machineID: "mac-studio",
            client: PreviewGoatCoreClient(),
            draftStore: store
        )
        let hydrated = await waitUntilPolled("background hydration restores draft text in VM", timeout: .seconds(2)) {
            vm.draftText == "seeded from disk"
        }
        XCTAssertTrue(hydrated)

        // 2. Durable attachment copy survives staging purge across subsequent keystrokes.
        let staged = tempDir.appendingPathComponent("stage/doc.txt")
        try FileManager.default.createDirectory(at: staged.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("payload".utf8).write(to: staged)
        let att = ComposerAttachmentItem(
            id: "att-async-1", fileName: "doc.txt", mimeType: "text/plain", sizeLabel: "7 B", localURI: staged.absoluteString
        )
        store.setDraft("first edit", attachments: [att], for: key)
        let durableCopied = await waitUntilPolled("durable attachment copied on ioQueue", timeout: .seconds(2)) {
            guard let uri = store.draft(for: key)?.attachments.first?.localURI else { return false }
            return uri != staged.absoluteString && uri.contains("attachments")
        }
        XCTAssertTrue(durableCopied)
        let durableURI = try XCTUnwrap(store.draft(for: key)?.attachments.first?.localURI)
        try FileManager.default.removeItem(at: staged)

        // Next keystroke still passes original staging URI; store must retain durable URI.
        store.setDraft("second edit after purge", attachments: [att], for: key)
        XCTAssertEqual(store.draft(for: key)?.attachments.first?.localURI, durableURI)
        store.flushIfPending()

        let persisted = await waitUntilPolled("background flush persists updated draft", timeout: .seconds(2)) {
            guard let data = try? Data(contentsOf: draftsURL),
                  let text = String(data: data, encoding: .utf8) else { return false }
            return text.contains("second edit after purge") && text.contains("attachments")
        }
        XCTAssertTrue(persisted)

        // 3. Clearing a draft before hydration completes still flushes so it never resurrects.
        let clearStore = ComposerDraftStore(fileURL: draftsURL)
        clearStore.setDraft("", attachments: [], for: key)
        clearStore.flushIfPending()
        let clearedOnDisk = await waitUntilPolled("pre-hydration clear flushed to disk", timeout: .seconds(2)) {
            guard let data = try? Data(contentsOf: draftsURL),
                  let text = String(data: data, encoding: .utf8) else { return false }
            return !text.contains("second edit after purge")
        }
        XCTAssertTrue(clearedOnDisk)

        // 4. Corrupt drafts file sets hydrationFailed and refuses overwrite in backgroundIO mode.
        let corruptURL = tempDir.appendingPathComponent("corrupt-drafts/drafts.json")
        try FileManager.default.createDirectory(at: corruptURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("not-valid-json".utf8).write(to: corruptURL)
        let corruptStore = ComposerDraftStore(fileURL: corruptURL)
        let failedHydration = await waitUntilPolled("corrupt file sets hydrationFailed", timeout: .seconds(2)) {
            corruptStore.hydrationFailed
        }
        XCTAssertTrue(failedHydration)
        corruptStore.setDraft("must not overwrite", attachments: [], for: key)
        corruptStore.flush()
        let stillCorrupt = await waitUntilPolled("corrupt file preserved after flush", timeout: .seconds(2)) {
            corruptStore.lastWriteError?.contains("could not be read") == true
        }
        XCTAssertTrue(stillCorrupt)
        XCTAssertEqual(try String(contentsOf: corruptURL, encoding: .utf8), "not-valid-json")
    }

    // MARK: - P1-6 (Coordinator addition): MobileWireFeedBridge NSNull stall handling

    func testP16MobileWireFeedBridgeTreatsNSNullStallAsNil() throws {
        let nullStallJSON = #"{"seq":10,"type":"user.notified","kind":"result","text":"Status update","stall":null}"#
        let nullStall = try MobileWireFeedBridge.classifyLogLine(lineJSON: nullStallJSON)
        XCTAssertEqual(
            nullStall.role,
            "assistant",
            "JSON '\"stall\": null' decodes as NSNull and must not be treated as a stall notice"
        )

        let activeStallJSON = #"{"seq":11,"type":"user.notified","kind":"result","text":"Run stalled","stall":{"threadId":"thr_w1","runId":"run_w1","lastActivityAt":"2026-12-20T10:00:00Z"}}"#
        let activeStall = try MobileWireFeedBridge.classifyLogLine(lineJSON: activeStallJSON)
        XCTAssertEqual(activeStall.role, "system", "Non-null stall object must classify as system notice")
    }
}
