import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 lane L5: states that stayed stuck until the app was restarted (SL-01, SL-09, SL-10).
final class Build23ThreadDetailSteerSyncStuckStateTests: XCTestCase {
    private func makeClient(_ bridge: any NativeClientBridgeProtocol, inner: FakeNativeClientBridge) async throws -> (LiveGoatCoreClient, String) {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-1", nodeID: "node-1", displayName: "env-1",
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(inner.openedSockets.last?.socketID)
        await connect(inner, client, socket)
        return (client, socket)
    }

    private func connect(_ inner: FakeNativeClientBridge, _ client: LiveGoatCoreClient, _ socket: String) async {
        inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-1", socketID: socket, state: "connected", detail: nil)], hasMore: false
        ))
        await client.waitForDrainIdle()
    }

    private func waitUntil(_ timeout: TimeInterval = 5, _ condition: () -> Bool) async {
        let end = Date().addingTimeInterval(timeout)
        while !condition(), Date() < end {
            try? await Task.sleep(for: .milliseconds(20))  // discipline-allow: test-fixed-sleep bounded poll
        }
    }

    // MARK: SL-01

    func testAMessageThatFailedOnceIsRetriedOnTheSameSocket() async throws {
        let inner = FakeNativeClientBridge()
        let bridge = Build23RetryBridge(inner: inner)
        final class Attempts: @unchecked Sendable {
            private let lock = NSLock()
            private var count = 0
            func next() -> Int { lock.withLock { count += 1; return count } }
            var value: Int { lock.withLock { count } }
        }
        let attempts = Attempts()
        inner.rpcResponder = { method, _ in
            guard method == "send_input" else { return (true, "{}", nil) }
            return attempts.next() == 1 ? (false, nil, "The host is busy, try again") : (true, "{}", nil)
        }
        _ = try inner.enqueueOutbox(
            entryID: "outbox-1", clientRequestID: "req-1", environmentID: "env-1", scopeID: "thr-1",
            kind: .threadMessage, payloadJSON: "{\"threadId\":\"thr-1\",\"text\":\"Hi\"}", attachmentPaths: []
        )
        let (client, _) = try await makeClient(bridge, inner: inner)
        let dials = inner.openedSockets.count
        await waitUntil { attempts.value >= 2 }
        XCTAssertEqual(attempts.value, 2, "The retry must not wait for a new socket")
        XCTAssertEqual(inner.openedSockets.count, dials)
        try await Task.sleep(for: .milliseconds(400))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        XCTAssertEqual(attempts.value, 2, "Nothing is left to send")
        withExtendedLifetime(client) {}
    }

    // MARK: Editing a queued message

    /// A message whose first attempt failed, waiting a minute for its retry.
    private func attemptedMessage(_ sent: Sent) async throws -> (LiveGoatCoreClient, Build23RetryBridge) {
        let inner = FakeNativeClientBridge()
        let bridge = Build23RetryBridge(inner: inner)
        bridge.retryDelayMs = 60_000
        inner.rpcResponder = { method, params in
            if method == "read_page" { return (true, "{\"type\":\"page\",\"threadId\":\"thr-1\",\"lines\":[],\"hasMore\":false}", nil) }
            guard method == "send_input" else { return (true, "{}", nil) }
            return sent.add(params) == 1 ? (false, nil, "The host is busy, try again") : (true, "{}", nil)
        }
        _ = try inner.enqueueOutbox(
            entryID: "outbox-1", clientRequestID: "req-1", environmentID: "env-1", scopeID: "thr-1",
            kind: .threadMessage, payloadJSON: "{\"threadId\":\"thr-1\",\"text\":\"First words\"}", attachmentPaths: []
        )
        let (client, _) = try await makeClient(bridge, inner: inner)
        await waitUntil { inner.outboxEntries.first?.status == "retry_scheduled" }
        XCTAssertEqual(inner.outboxEntries.first?.status, "retry_scheduled")
        return (client, bridge)
    }

    private final class Sent: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [String] = []
        func add(_ params: String) -> Int {
            let text = LiveGoatCoreClientProjections.parseJSONObject(params)?["text"] as? String
            return lock.withLock { stored.append(text ?? ""); return stored.count }
        }
        var texts: [String] { lock.withLock { stored } }
    }

    func testEditingAMessageThatWasAlreadyTriedKeepsAndSendsIt() async throws {
        let sent = Sent()
        let (client, bridge) = try await attemptedMessage(sent)
        let edited = try await client.editQueuedMessage(threadID: "env-1::thr-1", entryID: "outbox-1", newText: "Better words")
        XCTAssertEqual(edited.text, "Better words")
        let kept = try XCTUnwrap(bridge.inner.outboxEntries.first, "The edited message must stay in the queue")
        XCTAssertTrue(kept.payloadJSON.contains("Better words"))
        XCTAssertNotEqual(kept.clientRequestID, "req-1")
        await waitUntil { sent.texts.count >= 2 }
        XCTAssertEqual(sent.texts, ["First words", "Better words"], "An edit goes out on the open connection")
    }

    func testAnEditThatCannotBeQueuedPutsTheOriginalBack() async throws {
        let sent = Sent()
        let (client, bridge) = try await attemptedMessage(sent)
        bridge.refusedEnqueues = 1
        do {
            _ = try await client.editQueuedMessage(threadID: "env-1::thr-1", entryID: "outbox-1", newText: "Better words")
            XCTFail("The edit was not saved")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("The outbox is full"), error.localizedDescription)
        }
        let kept = try XCTUnwrap(bridge.inner.outboxEntries.first, "The original must come back")
        XCTAssertEqual(kept.entryID, "outbox-1")
        XCTAssertTrue(kept.payloadJSON.contains("First words"))
        withExtendedLifetime(client) {}
    }

    func testAnEditWaitsForTheHostWhenTheMessageMayHaveArrived() async throws {
        let sent = Sent()
        let (client, bridge) = try await attemptedMessage(sent)
        let socket = try XCTUnwrap(client.liveSocketID(environmentID: "env-1"))
        bridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-1", socketID: socket, state: "disconnected", detail: "1006")], hasMore: false
        ))
        await client.waitForDrainIdle()
        do {
            _ = try await client.editQueuedMessage(threadID: "env-1::thr-1", entryID: "outbox-1", newText: "Better words")
            XCTFail("The host may already have the first text")
        } catch {}
        XCTAssertEqual(bridge.inner.outboxEntries.first?.clientRequestID, "req-1", "The message stays as it was")
    }

    func testAnEditOfAMessageTheHostAlreadyHasIsRefused() async throws {
        let sent = Sent()
        let (client, bridge) = try await attemptedMessage(sent)
        bridge.inner.rpcResponder = { method, params in
            if method == "send_input" { _ = sent.add(params) }
            return (true, LiveGoatCoreClientProjections.encodeJSON(["type": "page", "threadId": "thr-1", "hasMore": false, "lines": [
                ["seq": 1, "type": "input.accepted", "inputId": "in_1", "text": "First words", "clientRequestId": "req-1"],
            ]]), nil)
        }
        do {
            _ = try await client.editQueuedMessage(threadID: "env-1::thr-1", entryID: "outbox-1", newText: "Better words")
            XCTFail("The host has the message, although the phone's copy of the thread does not show it")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("already sent"), error.localizedDescription)
        }
        try await Task.sleep(for: .milliseconds(500))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        XCTAssertEqual(sent.texts, ["First words"])
    }

    func testEveryMessageOfAThreadGoesOutAfterAReconnect() async throws {
        let inner = FakeNativeClientBridge()
        let bridge = Build23RetryBridge(inner: inner)
        bridge.dispatchesNatively = true
        let sent = Sent()
        inner.rpcResponder = { method, params in
            if method == "send_input" { _ = sent.add(params) }
            return (true, "{}", nil)
        }
        for index in 1...6 {
            _ = try inner.enqueueOutbox(
                entryID: "outbox-\(index)", clientRequestID: "req-\(index)", environmentID: "env-1", scopeID: "thr-1",
                kind: .threadMessage, payloadJSON: "{\"threadId\":\"thr-1\",\"text\":\"Message \(index)\"}", attachmentPaths: []
            )
        }
        let (client, _) = try await makeClient(bridge, inner: inner)
        await waitUntil { sent.texts.count == 6 }
        XCTAssertEqual(sent.texts, (1...6).map { "Message \($0)" })
        withExtendedLifetime(client) {}
    }

    func testAMessageCutOffWhileSendingKeepsItsRequest() async throws {
        let inner = FakeNativeClientBridge()
        let (client, first) = try await makeClient(inner, inner: inner)
        func sends() -> [FakeNativeClientBridge.RecordedRPC] { inner.recordedRPCs.filter { $0.method == "send_input" } }
        let send = Task {
            try? await client.dispatchMessage(
                threadID: "env-1::thr-1", text: "Hello", attachments: [], configuration: nil, dispatchMode: .auto
            )
        }
        await waitUntil { sends().count == 1 }
        // The socket goes away before the host answers. It may have the message.
        inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-1", socketID: first, state: "disconnected", detail: "1006")], hasMore: false
        ))
        await client.waitForDrainIdle()
        _ = await send.value
        inner.rpcResponder = { _, _ in (true, "{}", nil) }
        await connect(inner, client, "sock-next")
        await waitUntil { sends().count == 2 }
        XCTAssertEqual(sends().count, 2)
        XCTAssertEqual(Set(sends().map(\.clientRequestID)).count, 1, "The host accepts one request ID only once")
    }

    // MARK: SL-09

    private func draftFile() throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b23-drafts-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appendingPathComponent("drafts.json")
        let seed = ComposerDraftStore(fileURL: file, scheduler: ManualDraftScheduler().schedule)
        seed.setDraft("Written before", attachments: [], for: "old")
        seed.setDraft("Replaced later", attachments: [], for: "both")
        seed.setDraft("Sent later", attachments: [], for: "cleared")
        seed.flush()
        return file
    }

    func testDraftsAreSavedAgainOnceTheFileCanBeRead() throws {
        let file = try draftFile()
        let saved = try Data(contentsOf: file)
        // A folder in the file's place fails to read, as a locked file does.
        try FileManager.default.removeItem(at: file)
        try FileManager.default.createDirectory(at: file, withIntermediateDirectories: false)
        let store = ComposerDraftStore(fileURL: file, scheduler: ManualDraftScheduler().schedule)
        XCTAssertTrue(store.hydrationFailed)
        store.setDraft("Typed while locked", attachments: [], for: "both")
        store.setDraft("", attachments: [], for: "cleared")
        store.flush()
        XCTAssertNotNil(store.lastWriteError)

        try FileManager.default.removeItem(at: file)
        try saved.write(to: file)
        store.setDraft("Typed after", attachments: [], for: "new")
        store.flush()
        XCTAssertFalse(store.hydrationFailed)
        XCTAssertNil(store.lastWriteError)
        let next = ComposerDraftStore(fileURL: file, scheduler: ManualDraftScheduler().schedule)
        XCTAssertEqual(next.draft(for: "old")?.text, "Written before")
        XCTAssertEqual(next.draft(for: "both")?.text, "Typed while locked", "What the person typed since wins over the file")
        XCTAssertEqual(next.draft(for: "new")?.text, "Typed after")
        XCTAssertNil(next.draft(for: "cleared"), "A draft cleared meanwhile does not come back")
    }

    func testAFailedDraftReadIsRetriedWithoutTyping() throws {
        let file = try draftFile()
        let saved = try Data(contentsOf: file)
        try FileManager.default.removeItem(at: file)
        try FileManager.default.createDirectory(at: file, withIntermediateDirectories: false)
        let scheduler = ManualDraftScheduler()
        let store = ComposerDraftStore(fileURL: file, scheduler: scheduler.schedule)
        XCTAssertNil(store.draft(for: "old"))
        try FileManager.default.removeItem(at: file)
        try saved.write(to: file)
        scheduler.fireAll()
        XCTAssertEqual(store.draft(for: "old")?.text, "Written before")
        XCTAssertFalse(store.hydrationFailed)
    }

    // MARK: SL-10

    private func subscribeFrames(_ inner: FakeNativeClientBridge, socket: String) -> [String] {
        inner.rawFramesSent.filter { $0.socketID == socket }.compactMap {
            let frame = LiveGoatCoreClientProjections.parseJSONObject($0.text)
            return frame?["type"] as? String == "subscribe_vcs_status" ? frame?["subId"] as? String : nil
        }
    }

    func testAnOpenSubscriptionFollowsTheMachineToItsNextSocket() async throws {
        let inner = FakeNativeClientBridge()
        let (client, first) = try await makeClient(inner, inner: inner)
        final class Revisions: @unchecked Sendable {
            private let lock = NSLock()
            private var stored: [UInt64] = []
            func add(_ value: UInt64) { lock.withLock { stored.append(value) } }
            var values: [UInt64] { lock.withLock { stored } }
        }
        let revisions = Revisions()
        let screen = Task {
            for await event in client.subscribeVcsStatus(environmentID: "env-1", cwd: "/repo", threadID: nil, includePR: nil, includeBranchChanges: nil) {
                revisions.add(event.revision)
            }
        }
        await waitUntil { !self.subscribeFrames(inner, socket: first).isEmpty }
        let subID = try XCTUnwrap(subscribeFrames(inner, socket: first).first)

        inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-1", socketID: first, state: "disconnected", detail: "1006")], hasMore: false
        ))
        await client.waitForDrainIdle()
        await connect(inner, client, "sock-next")
        XCTAssertEqual(subscribeFrames(inner, socket: "sock-next"), [subID], "The same subscription moves once")
        await connect(inner, client, "sock-next")
        XCTAssertEqual(subscribeFrames(inner, socket: "sock-next").count, 1)

        inner.emitInboundFrame(environmentID: "env-1", socketID: "sock-next", rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "vcs_status_changed", "subId": subID, "cwd": "/repo", "revision": 7, "status": ["branch": "main"],
        ]))
        await waitUntil { !revisions.values.isEmpty }
        XCTAssertEqual(revisions.values, [7])
        screen.cancel()
        await screen.value
        await waitUntil { inner.rawFramesSent.contains { $0.socketID == "sock-next" && $0.text.contains("unsubscribe") } }
        XCTAssertTrue(
            inner.rawFramesSent.contains { $0.socketID == "sock-next" && $0.text.contains("\"unsubscribe\"") && $0.text.contains(subID) },
            "Leaving the screen ends the subscription on the socket it moved to"
        )
    }

    func testAClosedScreenIsNotSubscribedAgain() async throws {
        let inner = FakeNativeClientBridge()
        let (client, first) = try await makeClient(inner, inner: inner)
        let reader = Task {
            for await _ in client.subscribeVcsStatus(environmentID: "env-1", cwd: "/repo", threadID: nil, includePR: nil, includeBranchChanges: nil) {}
        }
        await waitUntil { !self.subscribeFrames(inner, socket: first).isEmpty }
        reader.cancel()
        await reader.value
        await connect(inner, client, "sock-next")
        XCTAssertEqual(subscribeFrames(inner, socket: "sock-next"), [])
    }
}

private final class Build23RetryBridge: NativeClientBridgeProtocol, NativeOutboxFailureRecordingBridge, @unchecked Sendable {
    struct RecordedFailure: Equatable {
        let entryID: String
        let clientRequestID: String
        let environmentID: String
        let socketGeneration: UInt64
        let error: String
        let permanent: Bool
    }

    let inner: FakeNativeClientBridge
    private let lock = NSLock()
    private var _recordedFailures: [RecordedFailure] = []
    var recordedFailures: [RecordedFailure] { lock.withLock { _recordedFailures } }

    /// When the store says the head of the queue may go again.
    func nextOutboxRetryDeadline(environmentID: String) throws -> UInt64? {
        inner.outboxEntries.contains { $0.status == "retry_scheduled" } ? LiveGoatCoreClient.outboxNowMs() + retryDelayMs : nil
    }

    nonisolated(unsafe) var retryDelayMs: UInt64 = 150
    /// Hands out messages as Rust does: the first of each thread, one at a time (outbox_delivery/dispatch.rs).
    nonisolated(unsafe) var dispatchesNatively = false
    var usesNativeOutboxDispatch: Bool { dispatchesNatively }

    func takeReadyOutboxEntries(environmentID: String, maxEntries: UInt32) throws -> (generation: UInt64, entries: [NativeOutboxEntryRecord])? {
        guard dispatchesNatively else { return nil }
        var threads = Set<String>()
        return (1, inner.outboxEntries.filter { threads.insert($0.scopeID).inserted && $0.status == "queued" })
    }

    nonisolated(unsafe) var refusedEnqueues = 0
    private var retiredRequestIDs: Set<String> = []

    init(inner: FakeNativeClientBridge) {
        self.inner = inner
    }

    func recordOutboxFailure(
        entryID: String,
        clientRequestID: String,
        environmentID: String,
        socketGeneration: UInt64,
        error: String,
        permanent: Bool
    ) throws {
        lock.withLock {
            _recordedFailures.append(RecordedFailure(
                entryID: entryID,
                clientRequestID: clientRequestID,
                environmentID: environmentID,
                socketGeneration: socketGeneration,
                error: error,
                permanent: permanent
            ))
        }
        inner.outboxEntries = inner.outboxEntries.map { rec in
            guard rec.entryID == entryID else { return rec }
            return NativeOutboxEntryRecord(
                entryID: rec.entryID,
                clientRequestID: rec.clientRequestID,
                environmentID: rec.environmentID,
                scopeID: rec.scopeID,
                kind: rec.kind,
                payloadJSON: rec.payloadJSON,
                status: permanent ? "failed_permanent" : "retry_scheduled",
                lastError: error,
                createdAtMs: rec.createdAtMs,
                attachmentPathCount: rec.attachmentPathCount
            )
        }
    }

    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
    func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
    func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
    func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
    func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try inner.openManagedSocket(environmentID: environmentID, request: request) }
    func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
    func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
    func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
        try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
    }
    func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
        try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
    }
    func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
    func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
    func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
    func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
    }
    func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { try inner.queryShellCards(environmentID: environmentID, limit: limit) }
    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try inner.listActivityItems(environmentID: environmentID) }
    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID) }
    func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
        // Rust refuses the request ID of a message that was ever attempted (outbox_delivery/mutations.rs, cancel_entry).
        if lock.withLock({ retiredRequestIDs.contains(clientRequestID) }) {
            throw GoatCoreError.rpcFailure(message: "client request ID was already attempted")
        }
        if refusedEnqueues > 0 {
            refusedEnqueues -= 1
            throw GoatCoreError.rpcFailure(message: "The outbox is full")
        }
        return try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
    }
    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try inner.listOutbox(environmentID: environmentID, scopeID: scopeID) }
    func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
    func cancelOutbox(entryID: String) throws -> Bool {
        let attempted = inner.outboxEntries.first { $0.entryID == entryID && $0.status != "queued" }
        if let attempted { lock.withLock { _ = retiredRequestIDs.insert(attempted.clientRequestID) } }
        return try inner.cancelOutbox(entryID: entryID)
    }
    func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
    func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
    func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
    func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
    func trimMemory() -> NativeTrimReport { inner.trimMemory() }
    func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
    func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) { inner.setSocketCloseDetailHandler(handler) }
}

// MARK: - G3-09 A thread link's prompt

@MainActor
final class Build23ThreadDetailSteerSyncLinkedPromptTests: XCTestCase {
    private func makeStore() -> ComposerDraftStore {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b23-link-\(UUID().uuidString)", isDirectory: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        return ComposerDraftStore(fileURL: folder.appendingPathComponent("drafts.json"), scheduler: ManualDraftScheduler().schedule)
    }

    func testALinkedPromptFillsAnEmptyDraftAndSaysWhereItCameFrom() async {
        let store = makeStore(), notices = ThreadLinkedPromptNotices()
        await store.applyLinkedPrompt(.success(LinkedPrompt(text: "Fix it", hiddenCharacters: 2)), for: "k", notices: notices).value
        XCTAssertEqual(store.draft(for: "k")?.text, "Fix it")
        XCTAssertEqual(notices.byDraftKey["k"], .added(hiddenCharacters: 2))
        XCTAssertTrue(ThreadLinkedPromptNoticeView.warning(hiddenCharacters: 2, isKorean: false).contains("hidden characters"))
        XCTAssertFalse(ThreadLinkedPromptNoticeView.warning(hiddenCharacters: 0, isKorean: false).contains("hidden characters"))
    }

    func testALinkedPromptAsksBeforeItReplacesADraft() async {
        let store = makeStore(), notices = ThreadLinkedPromptNotices()
        let viewModel = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient(), draftStore: store
        )
        await viewModel.load()
        viewModel.draftText = "My own words"
        let prompt = LinkedPrompt(text: "Fix it", hiddenCharacters: 0)
        await store.applyLinkedPrompt(.success(prompt), for: viewModel.draftKey, notices: notices).value
        XCTAssertEqual(viewModel.draftText, "My own words")
        XCTAssertEqual(notices.byDraftKey[viewModel.draftKey], .replaces(prompt))
        ThreadLinkedPromptNoticeView.replaceDraft(of: viewModel, with: prompt, notices: notices)
        XCTAssertEqual(viewModel.draftText, "Fix it")
        XCTAssertEqual(store.draft(for: viewModel.draftKey)?.text, "Fix it")
    }

    func testARefusedPromptSaysWhy() async {
        let store = makeStore(), notices = ThreadLinkedPromptNotices()
        await store.applyLinkedPrompt(.failure(PromptLinkError("Too long")), for: "k", notices: notices).value
        XCTAssertNil(store.draft(for: "k"))
        XCTAssertEqual(notices.byDraftKey["k"], .refused("Too long"))
    }
}
