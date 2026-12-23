import XCTest
@testable import GoatMobileiOSCore

/// Regressions for the S8b C-Gate round 1 findings.
final class S8bReviewFixTests: XCTestCase {
    private var directory: URL!

    override func setUpWithError() throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8b-fix-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    /// P1: a saved draft keeps its attachments after the staging cache is purged.
    @MainActor
    func testDraftAttachmentsSurviveCachePurge() throws {
        let staged = directory.appendingPathComponent("cache/report.txt")
        try FileManager.default.createDirectory(at: staged.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("report".utf8).write(to: staged)
        let fileURL = directory.appendingPathComponent("drafts/composer-drafts/drafts.json")
        let store = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient(), draftStore: store)
        vm.stagedAttachments = [ComposerAttachmentItem(id: "r1", fileName: "report.txt", mimeType: "text/plain", sizeLabel: "6 B", localURI: staged.absoluteString)]
        store.flush()
        try FileManager.default.removeItem(at: staged.deletingLastPathComponent())

        let restarted = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        let reopened = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient(), draftStore: restarted)
        let restored = try XCTUnwrap(reopened.stagedAttachments.first)
        let url = try XCTUnwrap(URL(string: restored.localURI))
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), "report")
    }

    /// P1: a draft store failure is visible on the composer.
    @MainActor
    func testUnreadableDraftFileIsSurfaced() throws {
        let fileURL = directory.appendingPathComponent("composer-drafts/drafts.json")
        try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("{".utf8).write(to: fileURL)
        let vm = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold",
            client: PreviewGoatCoreClient(),
            draftStore: ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        )
        XCTAssertNotNil(vm.draftPersistenceError)
    }

    /// P1: without a way to open the side chat the menu does not offer /side or /btw.
    @MainActor
    func testSideCommandsNeedAnOpener() async {
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await vm.load()
        vm.draftText = "/"
        XCTAssertFalse(vm.autocompleteSuggestions.contains { $0.title == "/side" || $0.title == "/btw" })
    }

    /// P2: finishing a streamed message keeps side chat eligibility.
    @MainActor
    func testStreamingCompletionKeepsSideChatEligibility() async {
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient())
        vm.canOpenSideChat = true
        await vm.load()
        XCTAssertTrue(vm.sideChatAllowed)
        vm.appendStreamingChunk("partial", for: vm.messages.last?.id ?? "")
        vm.finalizeStreamingTail()
        XCTAssertTrue(vm.sideChatAllowed)
    }

    /// R2 P1 + P8B1-15: sending a restored draft keeps its saved attachment bytes readable while dispatch is
    /// in flight after the draft clears, and prunes the copy once the host's own is there (Build 27).
    @MainActor
    func testClearingOnSendKeepsSavedAttachmentBytes() async throws {
        let staged = directory.appendingPathComponent("cache/log.txt")
        try FileManager.default.createDirectory(at: staged.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("log".utf8).write(to: staged)
        let fileURL = directory.appendingPathComponent("drafts/composer-drafts/drafts.json")
        let store = ComposerDraftStore(fileURL: fileURL, scheduler: ManualDraftScheduler().schedule)
        let client = TestGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client, draftStore: store)
        await vm.load()
        vm.stagedAttachments = [ComposerAttachmentItem(id: "l1", fileName: "log.txt", mimeType: "text/plain", sizeLabel: "3 B", localURI: staged.absoluteString)]
        vm.draftText = "see log"
        let saved = try XCTUnwrap(URL(string: try XCTUnwrap(store.draft(for: vm.draftKey)?.attachments.first?.localURI)))

        client.pauseNextSend = true
        let send = Task { await vm.sendDraft() }
        await client.waitUntilSendPaused()
        XCTAssertNil(store.draft(for: vm.draftKey))
        XCTAssertTrue(FileManager.default.fileExists(atPath: saved.path), "Saved bytes stay readable while dispatch is in flight")

        client.resumePausedSend()
        _ = await send.value
        XCTAssertTrue(FileManager.default.fileExists(atPath: saved.path), "The bubble still reads it")
        vm.settleEchoedMessages(in: vm.messages)
        for _ in 0..<200 where FileManager.default.fileExists(atPath: saved.path) { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertFalse(FileManager.default.fileExists(atPath: saved.path), "Pruned with the host's copy")
    }

    /// R2 P1: a failed background write reaches the composer without another edit.
    @MainActor
    func testBackgroundWriteFailureReachesTheComposer() async throws {
        let blocker = directory.appendingPathComponent("blocker")
        try Data("file".utf8).write(to: blocker)
        let scheduler = ManualDraftScheduler()
        let store = ComposerDraftStore(fileURL: blocker.appendingPathComponent("drafts.json"), scheduler: scheduler.schedule)
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient(), draftStore: store)
        vm.draftText = "x"
        XCTAssertNil(vm.draftPersistenceError)
        scheduler.fireAll()
        await waitUntilPolled("draft persistence error") { vm.draftPersistenceError != nil }
        XCTAssertNotNil(vm.draftPersistenceError)
    }

    /// R2 P1: a typed /side without an opener is refused with the RN title, never sent into the parent thread.
    @MainActor
    func testTypedSideWithoutOpenerIsRefused() async {
        let client = PreviewGoatCoreClient().settlingPendingQuestions()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        vm.draftText = "/side hello"
        await vm.sendDraft()
        XCTAssertTrue(client.recordedDispatchModes.isEmpty)
        XCTAssertTrue(client.recordedSideChatPrompts.isEmpty)
        XCTAssertEqual(vm.sideChatAlert?.title, "Side chat unavailable")
        XCTAssertEqual(vm.draftText, "/side hello")
    }
}
