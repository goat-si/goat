import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build22NotesP0AndParityTests: XCTestCase {
    private static let env = "studio"

    // MARK: - P0-01: Cancel never deletes an unsynced draft

    func testCancelAfterReopeningAnUnsyncedDraftKeepsTheOnlyCopy() async throws {
        let client = PreviewGoatCoreClient()
        client.forcedError = GoatCoreError.rpcFailure(message: "offline")
        let outbox = GoatNotesOutboxStore(backend: nil)

        // A save fails while offline, so the outbox holds the only copy.
        let first = NoteDetailViewModel(environmentID: Self.env, path: "standup.md", client: client, outbox: outbox, startEditing: true)
        first.body = "Written on the train"
        first.status = .doing
        let saved = await first.save()
        XCTAssertFalse(saved)
        XCTAssertEqual(outbox.entry(environmentID: Self.env, path: "standup.md")?.body, "Written on the train")

        // The person reopens the note, taps Edit and then Cancel without typing.
        let reopened = NoteDetailViewModel(environmentID: Self.env, path: "standup.md", client: client, outbox: outbox)
        await reopened.load()
        reopened.isEditing = true
        XCTAssertFalse(reopened.isDirty)
        reopened.cancelEditing()

        XCTAssertFalse(reopened.isEditing)
        XCTAssertEqual(reopened.body, "Written on the train")
        let draft = try XCTUnwrap(outbox.entry(environmentID: Self.env, path: "standup.md"), "Cancel deleted the only unsynced copy")
        XCTAssertEqual(draft.body, "Written on the train")
        XCTAssertEqual(draft.status, .doing)
    }

    func testCancelWithNewTypingDropsOnlyTheTypingAndKeepsTheSavedDraft() async throws {
        let outbox = GoatNotesOutboxStore(backend: nil)
        _ = try outbox.enqueue(environmentID: Self.env, path: "standup.md", body: "Saved draft", status: .doing, baseRevision: "rev-1")
        let viewModel = NoteDetailViewModel(environmentID: Self.env, path: "standup.md", client: PreviewGoatCoreClient(), outbox: outbox, startEditing: true)
        viewModel.body = "Saved draft plus typing"
        XCTAssertTrue(viewModel.isDirty)

        viewModel.cancelEditing()

        XCTAssertEqual(viewModel.body, "Saved draft")
        XCTAssertFalse(viewModel.isEditing)
        XCTAssertEqual(outbox.entry(environmentID: Self.env, path: "standup.md")?.body, "Saved draft")
    }
}
