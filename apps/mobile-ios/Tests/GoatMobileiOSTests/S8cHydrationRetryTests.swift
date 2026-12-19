import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// S8c fix-check P1-7: a draft file that could not be read is never overwritten by what the screen made while it was
/// unreadable. RN writes nothing before hydration (state/use-composer-drafts.ts:1047-1059, 1080-1095).
@MainActor
final class S8cHydrationRetryTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8c-hydration-\(UUID().uuidString)")

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    func testRetryAfterAnUnreadableFileRestoresTheSavedDraftAndItsAttachment() async throws {
        let fileURL = directory.appendingPathComponent("store/drafts.json")
        let source = directory.appendingPathComponent("notes.txt")
        try Data("hello".utf8).write(to: source)
        let first = NewTaskDraftStore(fileURL: fileURL, scheduler: { _, work in work() })
        first.update("D") { record in
            record.environmentId = "mac-studio"
            record.projectId = "proj-goat"
            record.text = "keep me"
            record.attachments = [ComposerDraftRecord.Attachment(ComposerAttachmentItem(
                id: "a", fileName: "notes.txt", mimeType: "text/plain", sizeLabel: "5 B", localURI: source.absoluteString
            ))]
        }
        try first.flushNow()
        let savedBytes = try Data(contentsOf: fileURL)
        let savedAttachment = try XCTUnwrap(first.record("D")?.attachments.first.flatMap { URL(string: $0.localURI) })
        XCTAssertTrue(FileManager.default.fileExists(atPath: savedAttachment.path))

        try Data("not json".utf8).write(to: fileURL)
        let store = NewTaskDraftStore(fileURL: fileURL, scheduler: { _, work in work() })
        let flow = NewTaskFlowStore(client: PreviewGoatCoreClient(), store: store)
        await flow.loadContext()
        flow.activate(GoatThreadDraft(requestId: "r", environmentId: "mac-studio", projectId: "proj-goat", extras: ["draftId": "D"]))
        let vm = NewTaskDraftViewModel(draftId: "D", flow: flow, onOpenThread: { _ in })
        XCTAssertTrue(vm.isInteractionLocked, "the composer is locked while the drafts cannot be read")
        vm.text = "typed while unreadable"

        try savedBytes.write(to: fileURL)
        vm.retryPersistence()

        XCTAssertFalse(store.hydrationFailed)
        XCTAssertEqual(store.record("D")?.text, "keep me", "the saved draft comes back")
        XCTAssertEqual(store.record("D")?.attachments.map(\.id), ["a"])
        XCTAssertTrue(FileManager.default.fileExists(atPath: savedAttachment.path), "its attachment is not pruned")
        let reread = NewTaskDraftStore(fileURL: fileURL, scheduler: { _, work in work() })
        XCTAssertEqual(reread.record("D")?.text, "keep me", "the file still holds the saved draft")
        XCTAssertFalse(vm.isInteractionLocked)
    }
}
