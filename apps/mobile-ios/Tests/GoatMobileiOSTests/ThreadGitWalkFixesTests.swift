import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadGitWalkFixesTests: XCTestCase {
    private let nightlyRef = GoatThreadRef(environmentId: "cc-linux-01", threadId: "thr-ci-nightly")
    private let penRouteRef = GoatThreadRef(environmentId: "macbookpro2", threadId: "thr-pen-route")

    // MARK: - Item 1: Header Git Chrome Refreshes After Action Completes

    func testNightlyBridgeCommitPushBumpsStatusRevisionNotifiesCallbackAndUpdatesChromeQuickAction() async throws {
        let client = PreviewGoatCoreClient()
        let store = ThreadGitActionFeedbackStore()
        let nav = GoatNavigator(registry: GoatDestinationRegistry())

        // Before Commit & push: chrome matches GitOverview (1 file changed, 1 ahead, PR #6540 open) -> quick action is Commit & push.
        let beforeChrome = try await client.loadThreadChrome(threadID: nightlyRef.threadId)
        XCTAssertEqual(beforeChrome.gitStatus?.hasWorkingTreeChanges, true)
        XCTAssertEqual(beforeChrome.gitStatus?.changedFileCount, 1)
        XCTAssertEqual(beforeChrome.gitStatus?.aheadCount, 1)
        XCTAssertEqual(beforeChrome.gitStatus?.openChangeRequest?.number, 6540)
        XCTAssertEqual(
            ThreadGitMenuLogic.quickAction(for: beforeChrome).kind,
            .runAction(.commitPush)
        )
        XCTAssertEqual(store.statusRevision(for: nightlyRef), 0)

        var statusChangeCallbacks = 0
        let actions = ThreadGitChromeBridge.actions(
            for: nightlyRef,
            projectId: beforeChrome.projectId,
            navigator: nav,
            client: client,
            feedbackStore: store,
            onStatusDidChange: { statusChangeCallbacks += 1 }
        )

        let runAction = try XCTUnwrap(actions.runGitAction)
        runAction(.commitPush)

        await waitUntil { store.statusRevision(for: self.nightlyRef) == 1 && statusChangeCallbacks == 1 }
        XCTAssertEqual(store.statusRevision(for: nightlyRef), 1)
        XCTAssertEqual(statusChangeCallbacks, 1)

        // Reloading chrome after the action now reflects Clean + PR #6540 open -> quick action flips to View PR.
        let afterChrome = try await client.loadThreadChrome(threadID: nightlyRef.threadId)
        XCTAssertEqual(afterChrome.gitStatus?.hasWorkingTreeChanges, false)
        XCTAssertEqual(afterChrome.gitStatus?.changedFileCount, 0)
        XCTAssertEqual(afterChrome.gitStatus?.aheadCount, 0)
        XCTAssertEqual(afterChrome.gitStatus?.openChangeRequest?.number, 6540)
        XCTAssertEqual(
            ThreadGitMenuLogic.quickAction(for: afterChrome).kind,
            .openChangeRequest
        )

        // Project ID and linked PRs survive the action on Git status.
        let afterStatus = try await client.loadThreadGitStatus(thread: nightlyRef)
        XCTAssertEqual(afterStatus.projectId, PreviewGoatCoreFixtures.unrecordedProjectID)
        XCTAssertEqual(afterStatus.repository, "goat-si/pen")
        XCTAssertFalse(afterStatus.linkedPullRequests.isEmpty)

        // Branch checkout in GitBranchesViewModel also bumps statusRevision for the thread header.
        let branchesVM = GitBranchesViewModel(thread: nightlyRef, client: client, feedbackStore: store)
        await branchesVM.load()
        let otherBranch = try XCTUnwrap(branchesVM.branches.first(where: { !branchesVM.isBranchDisabled($0) }))
        let switched = await branchesVM.checkoutBranch(otherBranch)
        XCTAssertTrue(switched)
        XCTAssertEqual(store.statusRevision(for: nightlyRef), 2)
    }

    // MARK: - Item 2: Preview Failure Path Uses Live Client Error For Simulator Walk

    func testPreviewPenRoutePushRejectionSurfacesUniformGitActionFailedInToastAndBanner() async throws {
        let client = PreviewGoatCoreClient()
        let store = ThreadGitActionFeedbackStore()
        let nav = GoatNavigator(registry: GoatDestinationRegistry())

        // Seeded demo thread starts clean, 2 commits ahead, with no PR yet: header quick action is
        // "Push & create PR" (.createPR), and GitOverview's "Push" row is also enabled.
        let chrome = try await client.loadThreadChrome(threadID: penRouteRef.threadId)
        XCTAssertEqual(chrome.gitStatus?.refName, "feat/tailscale-route-probe")
        XCTAssertEqual(chrome.gitStatus?.hasWorkingTreeChanges, false)
        XCTAssertEqual(chrome.gitStatus?.aheadCount, 2)
        XCTAssertEqual(chrome.gitStatus?.behindCount, 0)
        let quick = ThreadGitMenuLogic.quickAction(for: chrome)
        XCTAssertEqual(quick.kind, .runAction(.createPR))
        XCTAssertFalse(quick.disabled)

        // Running the header quick action triggers a live-equivalent rpcFailure -> uniform "Git action failed".
        let actions = ThreadGitChromeBridge.actions(
            for: penRouteRef,
            projectId: chrome.projectId,
            navigator: nav,
            client: client,
            feedbackStore: store
        )
        let runAction = try XCTUnwrap(actions.runGitAction)
        runAction(.createPR)

        await waitUntil { store.failure(for: self.penRouteRef) != nil }
        let bridgeFailure = try XCTUnwrap(store.failure(for: penRouteRef))
        XCTAssertEqual(bridgeFailure.title, ThreadGitActionFeedbackStore.defaultFailureTitle)
        XCTAssertTrue(bridgeFailure.description?.contains("Push rejected") == true)
        XCTAssertEqual(store.progress(for: penRouteRef), .failure(bridgeFailure))
        XCTAssertEqual(store.statusRevision(for: penRouteRef), 0)

        // Running Push from GitOverviewViewModel triggers the same banner failure.
        store.dismiss(for: penRouteRef)
        let overview = GitOverviewViewModel(thread: penRouteRef, client: client, feedbackStore: store)
        await overview.load()
        XCTAssertEqual(overview.status?.linkedPullRequests, [])
        let outcome = await overview.runAction(ThreadGitActionRequest(action: .push))
        XCTAssertNil(outcome)
        let sheetFailure = try XCTUnwrap(store.failure(for: penRouteRef))
        XCTAssertEqual(sheetFailure.title, ThreadGitActionFeedbackStore.defaultFailureTitle)
        XCTAssertTrue(sheetFailure.description?.contains("Push rejected") == true)
    }

    private func waitUntil(
        maxTicks: Int = 200,
        file: StaticString = #filePath,
        line: UInt = #line,
        condition: @MainActor () -> Bool
    ) async {
        for _ in 0..<maxTicks {
            if condition() { return }
            await Task.yield()
        }
        XCTAssertTrue(condition(), "Timed out waiting for expected state", file: file, line: line)
    }
}
