import SwiftUI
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
        let client = PreviewGoatCoreClient().settlingPendingQuestions()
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

    /// P8B1-12: leaving the thread composer flushes a pending debounced write immediately.
    @MainActor
    func testComposerDisappearFlushesPendingDebouncedWriteImmediately() {
        let scheduler = ManualDraftScheduler()
        let store = ComposerDraftStore(fileURL: fileURL, scheduler: scheduler.schedule)
        let vm = makeVM(store)
        vm.draftText = "typed right before popping"
        XCTAssertEqual(scheduler.pendingCount, 1)
        XCTAssertFalse(FileManager.default.fileExists(atPath: fileURL.path))

        ComposerDraftLifecycle.handleComposerDisappear(store: store)

        XCTAssertTrue(FileManager.default.fileExists(atPath: fileURL.path), "Disappear hook must write without waiting for debounce")
        let restarted = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        XCTAssertEqual(makeVM(restarted).draftText, "typed right before popping")
    }

    /// P8B1-12: app-root scenePhase leaving .active flushes a pending write even after the thread VM is gone.
    @MainActor
    func testAppRootScenePhaseLeavingActiveFlushesPendingWriteAfterLeavingThread() {
        let idleStore = ComposerDraftStore(
            fileURL: directory.appendingPathComponent("idle/drafts.json"),
            scheduler: ManualDraftScheduler().schedule
        )
        ComposerDraftLifecycle.handleScenePhaseChange(.background, store: idleStore)
        XCTAssertFalse(
            FileManager.default.fileExists(atPath: directory.appendingPathComponent("idle/drafts.json").path),
            "Backgrounding with no pending draft write should not touch disk"
        )

        let scheduler = ManualDraftScheduler()
        let store = ComposerDraftStore(fileURL: fileURL, scheduler: scheduler.schedule)
        do {
            let vm = makeVM(store)
            vm.draftText = "unsaved before background"
        }
        XCTAssertEqual(scheduler.pendingCount, 1)
        XCTAssertFalse(FileManager.default.fileExists(atPath: fileURL.path))

        ComposerDraftLifecycle.handleScenePhaseChange(.inactive, store: store)
        XCTAssertTrue(FileManager.default.fileExists(atPath: fileURL.path), "Leaving .active must flush pending writes without waiting")
        let restarted = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        XCTAssertEqual(makeVM(restarted).draftText, "unsaved before background")
    }

    /// P8B1-12: willResignActive flushes a pending write without waiting for the 200 ms debounce.
    @MainActor
    func testWillResignActiveObserverFlushesPendingWriteWithoutWaiting() {
        let scheduler = ManualDraftScheduler()
        let store = ComposerDraftStore(fileURL: fileURL, scheduler: scheduler.schedule)
        let center = NotificationCenter()
        let observer = ComposerDraftLifecycleObserver(store: store, notificationCenter: center)
        withExtendedLifetime(observer) {
            let vm = makeVM(store)
            vm.draftText = "resigning active"
            XCTAssertFalse(FileManager.default.fileExists(atPath: fileURL.path))

            center.post(name: ComposerDraftLifecycle.willResignActiveNotificationName, object: nil)
            XCTAssertTrue(FileManager.default.fileExists(atPath: fileURL.path), "willResignActive must flush pending writes immediately")
            let restarted = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
            XCTAssertEqual(makeVM(restarted).draftText, "resigning active")
        }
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
