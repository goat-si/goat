import XCTest
@testable import GoatMobileiOSCore

final class PullRequestsViewModelTests: XCTestCase {
    @MainActor
    func testFiltersPrStatesDetailChecksWatchToggleAndMergeConfirmationGuards() async {
        let client = PreviewGoatCoreClient()
        let vm = PullRequestsViewModel(client: client)

        await vm.load()
        XCTAssertEqual(vm.snapshot?.items.count, 5)

        // Filter by every PR state (Open, Draft, Merged, Closed) + Watched + Search
        await vm.selectStateFilter(.open)
        XCTAssertEqual(vm.snapshot?.items.count, 2)
        await vm.selectStateFilter(.draft)
        XCTAssertEqual(vm.snapshot?.items.map(\.prID), ["pr-6437"])
        await vm.selectStateFilter(.merged)
        XCTAssertEqual(vm.snapshot?.items.map(\.prID), ["pr-6435"])
        await vm.selectStateFilter(.closed)
        XCTAssertEqual(vm.snapshot?.items.map(\.prID), ["pr-6421"])

        await vm.resetFilters()
        await vm.toggleWatchedOnly()
        XCTAssertEqual(vm.snapshot?.items.count, 2)
        await vm.updateSearchQuery("6436")
        XCTAssertEqual(vm.snapshot?.items.map(\.prID), ["pr-6436"])

        // Open detail for conflicting/failing PR -> merge guard MUST block confirmation
        await vm.openDetail(prID: "pr-6438")
        XCTAssertNotNil(vm.mergeGuardFailureReason(for: vm.activeDetail!))
        vm.requestMergeConfirmation()
        XCTAssertNil(vm.pendingConfirmation)

        // Request changes requires non-empty feedback
        vm.reviewFeedbackDraft = "   "
        vm.requestChangesConfirmation()
        XCTAssertNil(vm.pendingConfirmation)
        vm.reviewFeedbackDraft = "Please rebase and rerun soak test."
        vm.requestChangesConfirmation()
        XCTAssertNotNil(vm.pendingConfirmation)
        await vm.confirmPendingAction()
        XCTAssertEqual(vm.activeDetail?.reviewComments.last?.event, .requestChanges)

        // Open mergeable PR #6436 -> watch toggle, approve, then two-step merge confirmation
        await vm.openDetail(prID: "pr-6436")
        XCTAssertNil(vm.mergeGuardFailureReason(for: vm.activeDetail!))
        XCTAssertEqual(vm.activeDetail?.checks.count, 4)
        XCTAssertEqual(vm.activeDetail?.summary.changedFilesCount, 18)

        await vm.toggleWatch(prID: "pr-6436", currentlyWatched: true)
        XCTAssertEqual(vm.activeDetail?.summary.watched, false)
        XCTAssertEqual(vm.actionMessage, "Unwatched PR #6436.")
        await vm.toggleWatch(prID: "pr-6436", currentlyWatched: false)
        XCTAssertEqual(vm.activeDetail?.summary.watched, true)
        XCTAssertEqual(vm.actionMessage, "Watching PR #6436.")

        vm.selectedMergeMethod = .squash
        vm.requestMergeConfirmation()
        XCTAssertEqual(vm.pendingConfirmation?.shortSHA, "a1b2c3d")
        await vm.confirmPendingAction()
        XCTAssertEqual(vm.activeDetail?.summary.state, .merged)
        XCTAssertEqual(vm.actionMessage, "Updated PR #6436 (Merged).")

        // Closed PR supports reopen reverse state via confirmation guard
        await vm.openDetail(prID: "pr-6421")
        XCTAssertEqual(vm.activeDetail?.summary.state, .closed)
        vm.requestCloseOrReopenConfirmation()
        XCTAssertEqual(vm.pendingConfirmation?.confirmButtonTitle, "Confirm Reopen")
        await vm.confirmPendingAction()
        XCTAssertEqual(vm.activeDetail?.summary.state, .open)
    }

    @MainActor
    func testPrActionFailsClosedWhenExpectedHeadSHAMismatches() async {
        let client = PreviewGoatCoreClient()
        do {
            _ = try await client.performPullRequestAction(
                prID: "pr-6436",
                action: .merge(method: .squash, expectedHeadSHA: "stale0000000")
            )
            XCTFail("Expected head SHA mismatch rejection")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Head SHA changed"))
        }
    }
}
