import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// PR B decision (coordinator, after review round 2): a client that does not serve the pending-creations listing
/// keeps Unsent as before the listing existed, with no note; a client that serves it and fails shows the error
/// with a retry, never a silent empty list. Also RN's 72 UTF-16 unit cap for the unsent title.
@MainActor
final class S8ThreadsPendingServedTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8-pending-served-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func makeList(client: PreviewGoatCoreClient) -> NewTaskPendingDraftList {
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        return NewTaskPendingDraftList(
            store: store,
            client: client,
            projectTitle: { _, _ in nil },
            project: { _, _ in nil },
            environmentGate: { _ in (true, true) },
            open: { _ in }
        )
    }

    func testAClientThatDoesNotServeTheListingIsNotAskedAndShowsNoError() async {
        let client = PreviewGoatCoreClient()
        client.setPendingNewThreadCreationsServed(false)
        let list = makeList(client: client)
        await list.refreshSubmissionStates()
        XCTAssertEqual(client.pendingNewThreadCreationsCallCount, 0, "a client that does not serve the listing is not asked")
        XCTAssertNil(list.pendingCreationsError, "and Unsent shows no note")
    }

    func testAServedListingThatFailsShowsTheErrorWithARetry() async {
        let client = PreviewGoatCoreClient()
        client.setPendingNewThreadCreationsError(.rpcFailure(message: "Outbox unavailable"))
        let list = makeList(client: client)
        await list.refreshSubmissionStates()
        let error = try? XCTUnwrap(list.pendingCreationsError, "the failure is shown, not an empty list")
        XCTAssertTrue(error?.contains("Outbox unavailable") == true, "\(String(describing: error))")
        let items = ThreadsListDisplayItems.build(items: [], pending: list.drafts, pendingError: list.pendingCreationsError)
        XCTAssertTrue(items.contains(.unsentHeader), "under Unsent")
        XCTAssertTrue(items.contains { if case .pendingLoadError = $0 { return true } else { return false } }, "with the retry row")

        client.setPendingNewThreadCreationsError(nil)
        await list.retryPendingCreations()
        XCTAssertNil(list.pendingCreationsError, "a retry that succeeds clears it")
    }

    /// P18B-04: the Unsent row's title follows the same RN rule (72 UTF-16 units), not a grapheme count.
    func testAnUnsentRowsTitleCapsAtRNs72UTF16Units() async {
        let client = PreviewGoatCoreClient()
        client.setPendingNewThreadCreationsServed(false)
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        store.update("emoji") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = String(repeating: "\u{1F600}", count: 40)
        }
        let list = NewTaskPendingDraftList(
            store: store, client: client, projectTitle: { _, _ in nil }, project: { _, _ in nil },
            environmentGate: { _ in (true, true) }, open: { _ in }
        )
        await list.refreshSubmissionStates()
        let title = try? XCTUnwrap(list.drafts.first { $0.draftId == "emoji" }?.title)
        XCTAssertLessThanOrEqual(title?.utf16.count ?? .max, 72, "Unsent title \(String(describing: title))")
    }

    func testTheUnsentTitleCapsAtRNs72UTF16Units() {
        let emoji = String(repeating: "\u{1F600}", count: 40)
        let title = ThreadUnsentTitle.derive(ThreadUnsentTitle.Prompt(text: emoji))
        XCTAssertLessThanOrEqual(title.utf16.count, 72, "RN truncates by UTF-16 length (projectThreadStartTurn.ts:91-96)")
        XCTAssertTrue(title.hasSuffix("..."))
        XCTAssertFalse(title.unicodeScalars.contains { $0.value == 0xFFFD }, "no split surrogate pair")
    }

    /// Parity pass 18 P18B-03: a failed pending listing with no threads and no drafts still draws the list, so its
    /// error and Retry show instead of the empty state.
    @MainActor
    func testAFailedListingWithNothingElseStillShowsTheList() {
        XCTAssertTrue(ThreadsTabView.showsList(hasThreads: false, hasPending: false, pendingError: "Outbox unavailable"))
        XCTAssertFalse(ThreadsTabView.showsList(hasThreads: false, hasPending: false, pendingError: nil), "otherwise the empty state")
        XCTAssertTrue(ThreadsTabView.showsList(hasThreads: true, hasPending: false, pendingError: nil))
    }
}

