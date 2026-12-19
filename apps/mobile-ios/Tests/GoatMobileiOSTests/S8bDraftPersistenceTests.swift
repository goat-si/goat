import XCTest
@testable import GoatMobileiOSCore

/// P5B2-01 / U3-15: composer drafts persist per environment and thread (RN use-composer-drafts.ts:109-112,685-795).
final class S8bDraftPersistenceTests: XCTestCase {
    private var directory: URL!

    override func setUpWithError() throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8b-drafts-\(UUID().uuidString)", isDirectory: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private var fileURL: URL { directory.appendingPathComponent("composer-drafts/drafts.json") }

    @MainActor
    private func makeVM(_ store: ComposerDraftStore, thread: String = "thr-ios-scaffold", machine: String? = "mac-studio") -> ThreadDetailViewModel {
        ThreadDetailViewModel(threadID: thread, machineID: machine, client: PreviewGoatCoreClient(), draftStore: store)
    }

    @MainActor
    func testDraftSurvivesRestartInTheSameEnvironmentAndThreadOnly() {
        let scheduler = ManualDraftScheduler()
        let store = ComposerDraftStore(fileURL: fileURL, scheduler: scheduler.schedule)
        let vm = makeVM(store)
        vm.draftText = "unsent thought"
        store.flush()

        let restarted = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        XCTAssertEqual(makeVM(restarted).draftText, "unsent thought")
        XCTAssertEqual(makeVM(restarted, thread: "thr-keychain").draftText, "")
        XCTAssertEqual(makeVM(restarted, machine: "macbookpro2").draftText, "")
    }

    @MainActor
    func testWritesAreDebouncedAndTheLastValueWins() throws {
        let scheduler = ManualDraftScheduler()
        let store = ComposerDraftStore(fileURL: fileURL, scheduler: scheduler.schedule)
        let vm = makeVM(store)
        vm.draftText = "a"
        vm.draftText = "ab"
        vm.draftText = "abc"
        XCTAssertEqual(scheduler.pendingCount, 1, "One write is scheduled for a burst of edits")
        XCTAssertFalse(FileManager.default.fileExists(atPath: fileURL.path), "Nothing is written before the 200 ms debounce fires")
        XCTAssertEqual(scheduler.lastDelay, ComposerDraftStore.debounceSeconds)
        scheduler.fireAll()
        let restarted = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        XCTAssertEqual(restarted.draft(for: ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-ios-scaffold"))?.text, "abc")
    }

    @MainActor
    func testAttachmentsRestoreOnlyWhileTheirStagedFileExists() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let kept = directory.appendingPathComponent("kept.txt")
        try Data("x".utf8).write(to: kept)
        let store = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        let vm = makeVM(store)
        vm.stagedAttachments = [
            ComposerAttachmentItem(id: "a1", fileName: "kept.txt", mimeType: "text/plain", sizeLabel: "1 B", localURI: kept.absoluteString),
            ComposerAttachmentItem(id: "a2", fileName: "gone.txt", mimeType: "text/plain", sizeLabel: "1 B", localURI: directory.appendingPathComponent("gone.txt").absoluteString),
        ]
        store.flush()
        let restarted = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        XCTAssertEqual(makeVM(restarted).stagedAttachments.map(\.id), ["a1"])
    }

    @MainActor
    func testSendClearsTheDraftAndAFailedSendRestoresIt() async {
        let store = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        let key = ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-ios-scaffold")
        let client = PreviewGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client, draftStore: store)
        await vm.load()
        vm.draftText = "ship it"
        await vm.sendDraft()
        XCTAssertNil(store.draft(for: key), "A sent draft is cleared")

        vm.draftText = "will fail"
        client.forcedError = .rpcFailure(message: "down")
        await vm.sendDraft()
        XCTAssertEqual(store.draft(for: key)?.text, "will fail", "A failed send writes the draft back")
    }

    func testUnreadableDraftFileIsNeverOverwritten() throws {
        try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("not json".utf8).write(to: fileURL)
        let store = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        XCTAssertTrue(store.hydrationFailed)
        store.setDraft("new", attachments: [], for: "k")
        store.flush()
        XCTAssertEqual(try String(contentsOf: fileURL, encoding: .utf8), "not json")
        XCTAssertNotNil(store.lastWriteError)
    }
}

/// Test scheduler: captures debounced work and runs it only when the test says so (no sleeps).
final class ManualDraftScheduler: @unchecked Sendable {
    private let lock = NSLock()
    private var works: [@Sendable () -> Void] = []
    private(set) var lastDelay: TimeInterval?

    var pendingCount: Int { lock.withLock { works.count } }

    var schedule: ComposerDraftStore.Scheduler {
        { [self] delay, work in
            lock.withLock {
                lastDelay = delay
                works.append(work)
            }
        }
    }

    func fireAll() {
        let pending = lock.withLock { () -> [@Sendable () -> Void] in
            let current = works
            works = []
            return current
        }
        pending.forEach { $0() }
    }
}
