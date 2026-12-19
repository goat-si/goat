import XCTest
@testable import GoatMobileiOSCore

/// P14B-05: every Git action run from the thread screen changes the thread's Git status revision, so the header
/// reloads its chrome (RN refreshes the selected thread's Git status after each action,
/// use-selected-thread-git-actions.ts:294-295, ThreadRouteScreen.tsx:624-626).
@MainActor
final class ThreadGitStatusRevisionTests: XCTestCase {
    private let thread = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-revision")

    private func overview(_ store: ThreadGitActionFeedbackStore) async -> (GitOverviewViewModel, PreviewGoatCoreClient) {
        let client = PreviewGoatCoreClient()
        let vm = GitOverviewViewModel(thread: thread, client: client, feedbackStore: store)
        await vm.load()
        return (vm, client)
    }

    func testLinkUnlinkAndWatchChangeTheStatusRevision() async throws {
        let store = ThreadGitActionFeedbackStore()
        let (vm, _) = await overview(store)

        var revision = store.statusRevision(for: thread)
        let linked = await vm.linkPullRequest(reference: "https://github.com/goat-si/goat/pull/6599")
        XCTAssertTrue(linked)
        XCTAssertGreaterThan(store.statusRevision(for: thread), revision, "Link PR")

        let link = try XCTUnwrap(vm.linkedPullRequests.first { $0.url.hasSuffix("/6599") })
        revision = store.statusRevision(for: thread)
        let watched = await vm.toggleWatch(link)
        XCTAssertTrue(watched)
        XCTAssertGreaterThan(store.statusRevision(for: thread), revision, "Watch PR")

        revision = store.statusRevision(for: thread)
        let unlinked = await vm.unlinkPullRequest(link)
        XCTAssertTrue(unlinked)
        XCTAssertGreaterThan(store.statusRevision(for: thread), revision, "Unlink PR")
    }

    /// Commit, Push, Pull, the header quick actions and the default-branch confirmation all finish through
    /// `recordSuccess` (GitCommitViewModel, GitOverviewViewModel.pullLatest, ThreadGitChromeBridge, GitConfirmViewModel).
    func testAFinishedCommitPushOrPullChangesTheStatusRevision() {
        let store = ThreadGitActionFeedbackStore()
        let token = store.beginRunning(label: "Pulling latest changes", for: thread)
        let revision = store.statusRevision(for: thread)
        store.recordSuccess(title: "Pulled latest", for: thread, actionToken: token)
        XCTAssertGreaterThan(store.statusRevision(for: thread), revision)
    }

    func testBranchActionsChangeTheStatusRevision() async throws {
        let store = ThreadGitActionFeedbackStore()
        let (_, client) = await overview(store)
        let branches = GitBranchesViewModel(thread: thread, client: client, feedbackStore: store)
        await branches.load()
        branches.newBranchName = "feat/revision-test"
        let revision = store.statusRevision(for: thread)
        let created = await branches.createBranch()
        XCTAssertTrue(created)
        XCTAssertGreaterThan(store.statusRevision(for: thread), revision, "Create branch")
    }
}
