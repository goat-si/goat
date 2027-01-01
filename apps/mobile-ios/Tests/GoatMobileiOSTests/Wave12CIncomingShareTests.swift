// discipline-allow: test-bloat-ratio Lost words and lost shares in forms, whose production files are in navigation/ and App/.
import XCTest
@testable import GoatMobileiOSCore

final class Wave12CIncomingShareTests: XCTestCase {
    func testShareIDGoldenVectors() {
        let url = [IncomingSharePayload(shareType: .url, value: "https://x.dev/a?b=1")]
        let quoted = [IncomingSharePayload(shareType: .text, value: "say \u{0022}hi\u{0022}\u{000A}next")]
        let korean = [IncomingSharePayload(shareType: .text, value: "공유 텍스트")]
        let pair = [
            IncomingSharePayload(shareType: .text, value: "hello"),
            IncomingSharePayload(shareType: .image, value: "file://photos/a.png", mimeType: "image/png", sizeBytes: 12),
        ]
        XCTAssertEqual(incomingShareID(for: url), "share-4090525ef6ea3446957817cdf0b300a7c14c660edca66c60616d79f79c5472b3")
        XCTAssertEqual(incomingShareID(for: quoted), "share-e6e840dcae2e9d8ab4722ef860a4e0d2a7b1fddca7282beeda74be65fe499e26")
        XCTAssertEqual(incomingShareID(for: korean), "share-f98baf0f0382cdf505230eaa1005250f5e7317d1e091419cc037616f33c0f5aa")
        XCTAssertEqual(incomingShareID(for: pair), "share-c3fa965dc3db60b121bab1a9696104e766f08f300c86a97b0bd53315c1ef036f")
    }

    func testShareDraftDedupesTextAndAssignsAttachmentIDs() throws {
        let built = try buildIncomingShareDraft(id: "share-demo", createdAtMs: 5, payloads: [
            IncomingSharePayload(shareType: .text, value: " hello "),
            IncomingSharePayload(shareType: .text, value: "hello"),
            IncomingSharePayload(shareType: .url, value: "https://x.dev/a"),
            IncomingSharePayload(shareType: .image, value: "file://a.png", sizeBytes: 4),
            IncomingSharePayload(shareType: .file, value: "file://notes.txt", originalName: "notes.txt", sizeBytes: 8),
        ])
        XCTAssertEqual(built.text, "hello\n\nhttps://x.dev/a")
        XCTAssertEqual(built.attachments.map { $0.id }, ["share-demo-image-3", "share-demo-file-4"])
        XCTAssertEqual(built.attachments[0].mimeType, "image/png")
    }

    func testShareDraftWarnsOnOversizedAttachments() throws {
        let tooBig = try buildIncomingShareDraft(id: "share-big", createdAtMs: 1, payloads: [
            IncomingSharePayload(shareType: .text, value: "keep"),
            IncomingSharePayload(shareType: .image, value: "file://huge.png", mimeType: "image/png", originalName: "huge.png", sizeBytes: 10 * 1024 * 1024 + 1),
            IncomingSharePayload(shareType: .file, value: "file://huge.bin", originalName: "huge.bin", sizeBytes: 50 * 1024 * 1024 + 1),
        ])
        XCTAssertEqual(tooBig.warnings, [
            "'huge.png' exceeds the 10 MB attachment limit.",
            "'huge.bin' exceeds the 50 MB attachment limit.",
        ])
    }

    func testShareBlankPayloadIsUnsupported() {
        XCTAssertThrowsError(try buildIncomingShareDraft(id: "empty", createdAtMs: 1, payloads: [IncomingSharePayload(shareType: .text, value: "   ")])) { error in
            XCTAssertEqual((error as? IncomingShareError)?.errorDescription, "The shared content is not supported by the composer.")
        }
    }

    func testShareInboxKeepsNewestFirst() throws {
        var inbox = IncomingShareInbox()
        _ = try inbox.ingest(payloads: [IncomingSharePayload(shareType: .text, value: "older")], nowMs: 1)
        _ = try inbox.ingest(payloads: [IncomingSharePayload(shareType: .text, value: "newer")], nowMs: 2)
        XCTAssertEqual(inbox.drafts.map(\.text), ["newer", "older"])
    }

    func testShareInboxReplayReturnsExistingID() throws {
        var inbox = IncomingShareInbox()
        let first = try inbox.ingest(payloads: [IncomingSharePayload(shareType: .text, value: "older")], nowMs: 1)
        let replay = try inbox.ingest(payloads: [IncomingSharePayload(shareType: .text, value: "older")], nowMs: 3)
        if case .replayed(let id) = replay { XCTAssertEqual(id, first.id) } else { XCTFail("expected replay") }
        XCTAssertEqual(inbox.drafts.count, 1)
    }

    func testShareReserveAndReleaseErrors() throws {
        var inbox = IncomingShareInbox()
        _ = try inbox.ingest(payloads: [IncomingSharePayload(shareType: .text, value: "older")], nowMs: 1)
        let second = try inbox.ingest(payloads: [IncomingSharePayload(shareType: .text, value: "newer")], nowMs: 2)
        let dest = IncomingShareDestination(environmentId: "env", projectId: "proj")
        let other = IncomingShareDestination(environmentId: "env", projectId: "other")
        XCTAssertThrowsError(try inbox.reserve(id: "missing", destination: dest)) { error in
            XCTAssertEqual((error as? IncomingShareError)?.errorDescription, "The shared content is no longer available.")
        }
        try inbox.reserve(id: second.id, destination: dest)
        try inbox.reserve(id: second.id, destination: dest)
        XCTAssertThrowsError(try inbox.reserve(id: second.id, destination: other)) { error in
            XCTAssertEqual((error as? IncomingShareError)?.errorDescription, "The shared content is already reserved for another project draft.")
        }
        try inbox.release(id: "missing", destination: dest)
        XCTAssertThrowsError(try inbox.release(id: second.id, destination: other)) { error in
            XCTAssertEqual((error as? IncomingShareError)?.errorDescription, "The shared content reservation changed before it could be released.")
        }
        try inbox.release(id: second.id, destination: dest)
        XCTAssertNil(inbox.drafts.first { $0.id == second.id }?.destination)
    }

    func testSharePresentationDismissal() throws {
        var inbox = IncomingShareInbox()
        _ = try inbox.ingest(payloads: [IncomingSharePayload(shareType: .text, value: "older")], nowMs: 1)
        let second = try inbox.ingest(payloads: [IncomingSharePayload(shareType: .text, value: "newer")], nowMs: 2)
        let opened = nextIncomingSharePresentation(state: .empty, pendingShareID: second.id, isSheetOpen: false)
        XCTAssertEqual(opened.presentShareID, second.id)
        let showing = nextIncomingSharePresentation(state: opened.state, pendingShareID: second.id, isSheetOpen: true)
        XCTAssertNil(showing.presentShareID)
        let dismissed = nextIncomingSharePresentation(state: showing.state, pendingShareID: second.id, isSheetOpen: false)
        XCTAssertNil(dismissed.presentShareID)
        XCTAssertEqual(dismissed.state.dismissedShareID, second.id)
        XCTAssertNil(nextIncomingSharePresentation(state: dismissed.state, pendingShareID: second.id, isSheetOpen: false).presentShareID)
    }

    @MainActor
    func testShareReplayClearsNativeWithoutWrite() async {
        let replayStore = GateShareStore()
        let replayPayloads = [IncomingSharePayload(shareType: .text, value: "handed")]
        let replayID = incomingShareID(for: replayPayloads)
        await replayStore.seed([IncomingShareDraft(id: replayID, createdAtMs: 1, text: "handed")])
        let replayNative = RecNative(replayPayloads)
        let replayVM = IncomingShareInboxViewModel(store: replayStore, nativeSource: replayNative, fileReader: ShareReaderFake(), now: { 10 })
        await replayVM.refresh(ingestNative: true)
        let clears = await replayNative.clearCount
        XCTAssertEqual(clears, 1)
        let writes = await replayStore.writeCount
        XCTAssertEqual(writes, 0)
    }

    @MainActor
    func testShareUnsupportedClearsNativeHandoffThenErrors() async {
        let native = RecNative([IncomingSharePayload(shareType: .text, value: "   ")])
        let store = GateShareStore()
        let vm = IncomingShareInboxViewModel(store: store, nativeSource: native, fileReader: ShareReaderFake(), now: { 10 })
        await vm.refresh(ingestNative: true)
        let clears = await native.clearCount
        XCTAssertEqual(clears, 1)
        let writes = await store.writeCount
        XCTAssertEqual(writes, 0)
        XCTAssertEqual(vm.importAlert?.title, "Could not import shared content")
        XCTAssertEqual(vm.importError, "The shared content is not supported by the composer.")
    }

    @MainActor
    func testShareWriteFailureDoesNotClearNative() async {
        let store = GateShareStore()
        let native = RecNative([IncomingSharePayload(shareType: .text, value: "fresh note")])
        await store.failNextWrite()
        let vm = IncomingShareInboxViewModel(store: store, nativeSource: native, fileReader: ShareReaderFake(), now: { 20 })
        let writing = Task { @MainActor in
            await vm.refresh(ingestNative: true)
            await store.markRefreshReturned()
        }
        let writeEntered = await store.waitUntilWriteEnteredOrReturned()
        if writeEntered {
            let clearsDuring = await native.clearCount
            XCTAssertEqual(clearsDuring, 0)
            await store.releaseWrite()
        }
        await writing.value
        let clears = await native.clearCount
        XCTAssertEqual(clears, 0)
        XCTAssertEqual(vm.importError, "disk full")
        XCTAssertTrue(writeEntered)
    }

    @MainActor
    func testPersistedDraftsStayNewestFirst() async {
        let ordered = GateShareStore()
        await ordered.seed([
            IncomingShareDraft(id: "share-older", createdAtMs: 1, text: "Older note"),
            IncomingShareDraft(id: "share-newer", createdAtMs: 2, text: "Newer note"),
        ])
        let vm = IncomingShareInboxViewModel(store: ordered, nativeSource: RecNative(), fileReader: ShareReaderFake(), now: { 0 })
        await vm.refresh(ingestNative: false)
        XCTAssertEqual(vm.drafts.map(\.id), ["share-newer", "share-older"])
        XCTAssertEqual(vm.shareIDToPresent, "share-newer")

        // A form with unsaved text is asked, and the person keeps editing. Pages change and the app comes back meanwhile.
        XCTAssertEqual(vm.shareToOpen(formsHoldText: true)?.id, "share-newer")
        vm.setSheetOpen(false)
        await vm.refresh(ingestNative: false)
        XCTAssertNil(vm.shareToOpen(formsHoldText: true), "asked once")
        XCTAssertEqual(vm.shareToOpen(formsHoldText: false)?.id, "share-newer", "it opens when the form is gone")
        XCTAssertTrue(vm.openOffered("share-newer") { true })
        XCTAssertFalse(vm.openOffered("share-newer") { true }, "and only once")
    }

    @MainActor
    func testPreviewShareDraftsAreNewestFirst() async {
        let share = IncomingShareInboxViewModel(store: PreviewIncomingShareStore(), nativeSource: PreviewIncomingShareNativeSource(), fileReader: PreviewIncomingShareFileReader(), now: { 0 })
        await share.refresh(ingestNative: false)
        XCTAssertEqual(share.drafts.count, 2)
        XCTAssertEqual(share.drafts.first?.createdAtMs, 2_000)
    }
}
