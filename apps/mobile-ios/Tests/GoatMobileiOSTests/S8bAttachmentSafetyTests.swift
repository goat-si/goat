import XCTest
@testable import GoatMobileiOSCore

/// Merge review findings on #6567: saved draft attachments survive a failed send and edits typed while a send is in
/// flight (P1); a late Retry never overwrites a newer @ search (P2); finishing a stream keeps the run state (P2).
@MainActor
final class S8bAttachmentSafetyTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8b-safety-\(UUID().uuidString)")

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func makeStore() -> ComposerDraftStore {
        ComposerDraftStore(fileURL: directory.appendingPathComponent("drafts/drafts.json"), scheduler: { _, work in work() })
    }

    private func stagedFile(_ name: String) throws -> ComposerAttachmentItem {
        let staging = directory.appendingPathComponent("staging", isDirectory: true)
        try FileManager.default.createDirectory(at: staging, withIntermediateDirectories: true)
        let url = staging.appendingPathComponent(name)
        try Data("bytes of \(name)".utf8).write(to: url)
        return ComposerAttachmentItem(id: "att-\(name)", fileName: name, mimeType: "text/plain", sizeLabel: "1 KB", localURI: url.absoluteString)
    }

    private func fileExists(_ item: ComposerAttachmentItem) -> Bool {
        guard let url = URL(string: item.localURI) else { return false }
        return FileManager.default.fileExists(atPath: url.path)
    }

    func testPinnedAttachmentsSurviveADraftSaveWithoutThem() throws {
        let store = makeStore()
        let key = ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-1")
        store.setDraft("hi", attachments: [try stagedFile("a.txt")], for: key)
        let durable = try XCTUnwrap(store.draft(for: key)?.attachmentItems.first)
        store.pinAttachments([durable.id], for: key)
        store.setDraft("new text typed during the send", attachments: [], for: key)
        XCTAssertTrue(fileExists(durable), "a pinned attachment is not pruned")
        store.unpinAttachments([durable.id], for: key)
        store.setDraft("later", attachments: [], for: key)
        XCTAssertFalse(fileExists(durable), "once unpinned it is pruned with the next save")
    }

    func testFailedSendOfARestoredDraftKeepsItsAttachmentBytes() async throws {
        let store = makeStore()
        let client = TestGoatCoreClient()
        let first = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client, draftStore: store)
        first.draftText = "with a file"
        first.stagedAttachments = [try stagedFile("b.txt")]

        // App restart: a new view model restores text and the durable copy.
        let restored = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client, draftStore: store)
        await restored.load()
        let saved = try XCTUnwrap(restored.stagedAttachments.first)
        XCTAssertTrue(fileExists(saved))
        client.forcedError = .rpcFailure(message: "boom")
        await restored.sendDraft()

        XCTAssertEqual(restored.draftText, "with a file")
        let back = try XCTUnwrap(restored.stagedAttachments.first)
        XCTAssertTrue(fileExists(back), "the restored attachment still points at its bytes")
        XCTAssertEqual(store.draft(for: ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-ios-scaffold"))?.attachments.count, 1)
    }

    func testTypingWhileASendIsInFlightKeepsTheSendingAttachment() async throws {
        let store = makeStore()
        let client = TestGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: client, draftStore: store)
        await vm.load()
        vm.draftText = "send this"
        vm.stagedAttachments = [try stagedFile("c.txt")]
        let durable = try XCTUnwrap(store.draft(for: ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-keychain"))?.attachmentItems.first)

        client.pauseNextSend = true
        let send = Task { await vm.sendDraft() }
        await client.waitUntilSendPaused()
        vm.draftText = "next thought"
        XCTAssertTrue(fileExists(durable), "the in-flight send still reads this file")
        client.resumePausedSend()
        _ = await send.value
    }

    func testALateRetryDoesNotOverwriteANewerSearch() async throws {
        final class Gate: @unchecked Sendable {
            let lock = NSLock()
            var pending: [String: CheckedContinuation<[FileSearchMatchItem], any Error>] = [:]
            func wait(_ query: String) async throws -> [FileSearchMatchItem] {
                try await withCheckedThrowingContinuation { continuation in lock.withLock { pending[query] = continuation } }
            }
            func finish(_ query: String, _ result: Result<[FileSearchMatchItem], any Error>) {
                let continuation = lock.withLock { pending.removeValue(forKey: query) }
                continuation?.resume(with: result)
            }
            func isWaiting(_ query: String) -> Bool { lock.withLock { pending[query] != nil } }
        }
        let gate = Gate()
        let search = ComposerMentionSearch { try await gate.wait($0) }
        let first = Task { await search.load("old") }
        while !gate.isWaiting("old") { await Task.yield() }
        gate.finish("old", .failure(GoatCoreError.rpcFailure(message: "boom")))
        await first.value
        XCTAssertTrue(search.canRetry)

        let retry = Task { await search.retry() }
        while !gate.isWaiting("old") { await Task.yield() }
        let newer = Task { await search.load("new") }
        while !gate.isWaiting("new") { await Task.yield() }
        gate.finish("new", .success([FileSearchMatchItem(path: "new.swift", name: "new.swift", kind: .file, score: 1)]))
        await newer.value
        gate.finish("old", .success([FileSearchMatchItem(path: "old.swift", name: "old.swift", kind: .file, score: 1)]))
        await retry.value
        XCTAssertEqual(search.candidates.map(\.title), ["new.swift"], "the newest search wins")
        XCTAssertFalse(search.isLoading)
    }

    func testFinishingAStreamKeepsTheSnapshotRunStateInStepWithTheViewModel() async throws {
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: TestGoatCoreClient())
        await vm.load()
        vm.appendStreamingChunk("partial", for: "msg-stream-1")
        vm.finalizeStreamingTail()
        guard case .loaded(let detail) = vm.loadState else { return XCTFail("not loaded") }
        XCTAssertEqual(detail.runState, vm.runState, "the snapshot and the view model agree after the stream ends")
    }

    func testQueuedOutboxAttachmentSurvivesARestartAndNewEdits() async throws {
        let store = makeStore()
        let client = TestGoatCoreClient()
        let key = ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-keychain")
        let first = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: client, draftStore: store)
        first.draftText = "queued with a file"
        first.stagedAttachments = [try stagedFile("d.txt")]
        let durable = try XCTUnwrap(store.draft(for: key)?.attachmentItems.first)
        // A persisted outbox entry that reads the saved copy (the outbox outlives the process).
        let entry = try await client.queueOutboxMessage(threadID: "thr-keychain", text: "queued with a file", attachments: [durable])

        // Restart: the pins of the old process are gone.
        let restarted = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: client, draftStore: makeStore())
        restarted.stagedAttachments = []
        restarted.draftText = "typed before the thread loaded"
        XCTAssertTrue(fileExists(durable), "no prune before the outbox is known")
        await restarted.load()
        restarted.draftText = "typed after the thread loaded"
        XCTAssertTrue(fileExists(durable), "the loaded outbox entry keeps its attachment")

        await restarted.cancelOutboxEntry(id: entry.id)
        restarted.draftText = "after the entry is gone"
        XCTAssertFalse(fileExists(durable), "released once no outbox entry reads it")
    }

    func testAStaleRefreshAfterQueueingKeepsTheEntryAndItsFile() async throws {
        let store = makeStore()
        let client = TestGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: client, draftStore: store)
        await vm.load()
        // A refresh read before the queue lands after it (fix-check P1).
        let stale = try await client.loadThreadDetail(threadID: "thr-keychain", machineID: "mac-studio")

        vm.draftText = "queue this"
        vm.stagedAttachments = [try stagedFile("e.txt")]
        let durable = try XCTUnwrap(store.draft(for: ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-keychain"))?.attachmentItems.first)
        vm.stagedAttachments = [durable]
        await vm.queueCurrentDraftToOutbox()
        let queuedID = try XCTUnwrap(vm.outboxEntries.last?.id)

        vm.applyLoadedDetail(stale)
        XCTAssertTrue(vm.outboxEntries.contains { $0.id == queuedID }, "the stale snapshot does not drop the queued entry")
        vm.draftText = "next draft"
        XCTAssertTrue(fileExists(durable), "the queued entry's file stays pinned")

        // A snapshot that lists the entry takes over; cancelling it releases the file.
        await vm.load()
        XCTAssertEqual(vm.outboxEntries.filter { $0.id == queuedID }.count, 1)
        await vm.cancelOutboxEntry(id: queuedID)
        vm.draftText = "after cancel"
        XCTAssertFalse(fileExists(durable))
    }

    func testAnOlderLoadLandingAfterANewerRefreshKeepsTheQueuedEntry() async throws {
        let store = makeStore()
        let client = TestGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: client, draftStore: store)
        await vm.load()
        // An explicit load reads the outbox before the queue and returns after a newer refresh (fix-check 2 P1).
        let older = try await client.loadThreadDetail(threadID: "thr-keychain", machineID: "mac-studio")

        vm.draftText = "queue this too"
        vm.stagedAttachments = [try stagedFile("f.txt")]
        let durable = try XCTUnwrap(store.draft(for: ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-keychain"))?.attachmentItems.first)
        vm.stagedAttachments = [durable]
        await vm.queueCurrentDraftToOutbox()
        let queuedID = try XCTUnwrap(vm.outboxEntries.last?.id)

        await vm.refreshSilently()
        XCTAssertTrue(vm.outboxEntries.contains { $0.id == queuedID })
        vm.applyLoadedDetail(older)
        XCTAssertTrue(vm.outboxEntries.contains { $0.id == queuedID }, "an older snapshot never drops an entry queued after it was read")
        vm.draftText = "keep typing"
        XCTAssertTrue(fileExists(durable))
    }

    /// P8B1-15: ThreadDetailViewModel retains its draft-store observer token and removes it in deinit.
    func testDraftStoreErrorObserverIsRemovedOnDeinit() {
        final class CountingNotificationCenter: NotificationCenter, @unchecked Sendable {
            private let countLock = NSLock()
            private var liveTokens: Set<ObjectIdentifier> = []
            private(set) var addedCount = 0

            var activeCount: Int { countLock.withLock { liveTokens.count } }

            override func addObserver(
                forName name: NSNotification.Name?,
                object obj: Any?,
                queue: OperationQueue?,
                using block: @escaping @Sendable (Notification) -> Void
            ) -> any NSObjectProtocol {
                let token = super.addObserver(forName: name, object: obj, queue: queue, using: block)
                countLock.withLock {
                    addedCount += 1
                    liveTokens.insert(ObjectIdentifier(token as AnyObject))
                }
                return token
            }

            override func removeObserver(_ observer: Any) {
                countLock.withLock {
                    _ = liveTokens.remove(ObjectIdentifier(observer as AnyObject))
                }
                super.removeObserver(observer)
            }
        }

        let center = CountingNotificationCenter()
        let store = makeStore()
        var vm: ThreadDetailViewModel? = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold",
            machineID: "mac-studio",
            client: TestGoatCoreClient(),
            draftStore: store,
            draftNotificationCenter: center
        )
        XCTAssertEqual(center.addedCount, 1)
        XCTAssertEqual(center.activeCount, 1)
        _ = vm
        vm = nil
        XCTAssertEqual(center.activeCount, 0, "deinit must remove the draft-store NotificationCenter observer")
    }

    /// P8B1-15: once a send succeeds and clears the draft, its durable attachment copies stay until the host's copy of the message is there (Build 27).
    func testASentMessageReleasesItsDurableAttachmentCopyWithTheHostsCopy() async throws {
        let store = makeStore()
        let client = TestGoatCoreClient()
        let key = ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-ios-scaffold")
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client, draftStore: store)
        await vm.load()
        vm.draftText = "send once"
        vm.stagedAttachments = [try stagedFile("sent.txt")]
        let durable = try XCTUnwrap(store.draft(for: key)?.attachmentItems.first)
        XCTAssertTrue(fileExists(durable))

        await vm.sendDraft()

        XCTAssertNil(store.draft(for: key))
        XCTAssertTrue(fileExists(durable), "the bubble still reads it")
        vm.settleEchoedMessages(in: vm.messages)
        for _ in 0..<200 where fileExists(durable) { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertFalse(fileExists(durable), "pruned with the host's copy, without another draft save")
    }

    /// P8B1-15: clearing an unpinned draft prunes its durable attachment copies immediately.
    func testClearingUnpinnedDraftPrunesDurableAttachmentCopyImmediately() throws {
        let store = makeStore()
        let key = ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-clear")
        store.setDraft("with file", attachments: [try stagedFile("clear.txt")], for: key)
        let durable = try XCTUnwrap(store.draft(for: key)?.attachmentItems.first)
        XCTAssertTrue(fileExists(durable))

        store.setDraft("", attachments: [], for: key, pruneUnlisted: true)

        XCTAssertNil(store.draft(for: key))
        XCTAssertFalse(fileExists(durable), "Clearing an unpinned draft must prune its saved attachment copy")
    }
}
