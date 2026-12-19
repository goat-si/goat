import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadGitPass7Tests: XCTestCase {
    private let thread = GoatThreadRef(environmentId: "env-local", threadId: "thr-git-pass7")

    // MARK: - P7T2a-06 & P7T1b-05: Thread Chrome Git Bridge & Inert Menu Guard

    func testThreadGitChromeBridgeWiresConfirmRunPullAndInAppPullRequestOnly() async throws {
        let client = PreviewGoatCoreClient()
        let feedback = ThreadGitActionFeedbackStore()

        // Unregistered navigator -> confirmGitAction & openChangeRequest stay nil (no dead buttons).
        let emptyNav = GoatNavigator(registry: GoatDestinationRegistry())
        let emptyActions = ThreadGitChromeBridge.actions(
            for: thread,
            projectId: "proj-goat",
            navigator: emptyNav,
            client: client,
            feedbackStore: feedback
        )
        XCTAssertNil(emptyActions.confirmGitAction)
        XCTAssertNil(emptyActions.openChangeRequest)
        XCTAssertNotNil(emptyActions.runGitAction)
        XCTAssertNotNil(emptyActions.pullBranch)

        // Registered `.gitConfirm` & S12 `.pullRequest` -> routes cleanly to both, never Safari.
        let registry = GoatDestinationRegistry()
        registry.register(.gitConfirm) { _ in EmptyView() }
        let coordinator = PullRequestCoordinatorStore(
            client: client,
            preferences: PullRequestPreferencesStore(
                storage: MemoryPullRequestStorage(),
                settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
            )
        )
        PullRequestsDestinations.register(into: registry, coordinator: coordinator)
        let nav = GoatNavigator(registry: registry)
        let actions = ThreadGitChromeBridge.actions(
            for: thread,
            projectId: "proj-goat",
            navigator: nav,
            client: client,
            feedbackStore: feedback
        )

        let confirm = try XCTUnwrap(actions.confirmGitAction)
        confirm(.commitPushPR)
        XCTAssertEqual(nav.presentations.last?.root, .gitConfirm(thread, confirmAction: .commitPushPR))

        let openPR = try XCTUnwrap(actions.openChangeRequest)
        XCTAssertFalse(openPR("https://example.com/not-a-pr"))
        XCTAssertTrue(openPR("https://github.com/goat-si/goat/pull/77"))
        XCTAssertEqual(
            nav.presentations.last?.path.last,
            .pullRequest(
                environmentId: thread.environmentId,
                projectId: "proj-goat",
                repository: "goat-si/goat",
                number: 77,
                host: "github.com",
                threadId: thread.threadId,
                navigationUrl: "https://github.com/goat-si/goat/pull/77"
            )
        )

        // Inert Git toolbar guard (P7T1b-05)
        XCTAssertFalse(
            ThreadGitChromeBridge.hasActionableGitMenuEntry(
                isRepo: false,
                quickActionDisabled: true,
                canOpenQuickAction: false,
                canOpenReview: true,
                canOpenGitOverview: false,
                mergeBackAvailable: false,
                canMergeBack: false
            )
        )
        XCTAssertTrue(
            ThreadGitChromeBridge.hasActionableGitMenuEntry(
                isRepo: true,
                quickActionDisabled: true,
                canOpenQuickAction: false,
                canOpenReview: true,
                canOpenGitOverview: false,
                mergeBackAvailable: false,
                canMergeBack: false
            )
        )
    }

    // MARK: - P7T2a-07: GitOverview Link Pull Request & Linked Pull Requests Section

    func testGitOverviewLinkUnlinkWatchAndInAppRouteForLinkedPullRequests() async throws {
        let client = PreviewGoatCoreClient()
        let initial = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/pr-links",
            projectId: "proj-goat",
            repository: "goat-si/goat",
            linkedPullRequests: [
                ThreadGitLinkedPullRequest(
                    repository: "goat-si/goat",
                    number: 101,
                    url: "https://github.com/goat-si/goat/pull/101",
                    title: "Merged base PR",
                    state: "merged",
                    additions: 12,
                    deletions: 3
                ),
                ThreadGitLinkedPullRequest(
                    repository: "goat-si/goat",
                    number: 102,
                    url: "https://github.com/goat-si/goat/pull/102",
                    title: "Open child PR",
                    state: "open",
                    additions: 40,
                    deletions: 8,
                    isWatching: false
                ),
            ],
            capabilities: ThreadGitCapabilities(
                canLinkPullRequests: true,
                canWatchPullRequests: true
            )
        )
        client.configurePreviewGitStatus(initial, for: thread.threadId)
        let vm = GitOverviewViewModel(thread: thread, client: client, feedbackStore: ThreadGitActionFeedbackStore())
        await vm.load()

        XCTAssertTrue(vm.canLinkPullRequests)
        XCTAssertTrue(vm.canWatchPullRequests)
        // Open PRs sort ahead of merged/closed PRs (RN LinkedPullRequestList.tsx:42-44).
        XCTAssertEqual(vm.linkedPullRequests.map(\.number), [102, 101])

        let openLink = try XCTUnwrap(vm.linkedPullRequests.first)
        XCTAssertEqual(
            vm.resolveLinkedPullRequestRoute(openLink),
            .pullRequest(
                environmentId: thread.environmentId,
                projectId: "proj-goat",
                repository: "goat-si/goat",
                number: 102,
                host: "github.com",
                threadId: thread.threadId,
                navigationUrl: "https://github.com/goat-si/goat/pull/102"
            )
        )

        // Invalid link reference alerts with exact RN copy.
        let invalid = await vm.linkPullRequest(reference: "not a valid ref")
        XCTAssertFalse(invalid)
        XCTAssertEqual(vm.alertTitle, "Couldn't link this pull request")
        XCTAssertEqual(vm.alertMessage, "Use a pull request URL, 123, or #123.")

        // Valid #103 reference links cleanly.
        let linked = await vm.linkPullRequest(reference: "#103")
        XCTAssertTrue(linked)
        XCTAssertTrue(vm.linkedPullRequests.contains(where: { $0.number == 103 }))

        // Toggle watch & unlink.
        let watched = await vm.toggleWatch(openLink)
        XCTAssertTrue(watched)
        XCTAssertEqual(vm.linkedPullRequests.first(where: { $0.number == 102 })?.isWatching, true)

        let unlinked = await vm.unlinkPullRequest(openLink)
        XCTAssertTrue(unlinked)
        XCTAssertFalse(vm.linkedPullRequests.contains(where: { $0.number == 102 }))
    }

    // MARK: - P7T2a-08: Suppress Looping Retry When Core Binding Is Not Attached

    func testGitViewModelsSuppressRetryOnCoreBindingNotAttachedAndAllowRetryOnTransientError() async {
        let unattached = UnconfiguredGoatCoreClient()
        let feedback = ThreadGitActionFeedbackStore()

        let overview = GitOverviewViewModel(thread: thread, client: unattached, feedbackStore: feedback)
        await overview.load()
        XCTAssertFalse(overview.allowsLoadRetry)

        let commit = GitCommitViewModel(thread: thread, client: unattached, feedbackStore: feedback)
        await commit.load()
        XCTAssertFalse(commit.allowsLoadRetry)

        let branches = GitBranchesViewModel(thread: thread, client: unattached, feedbackStore: feedback)
        await branches.load()
        XCTAssertFalse(branches.allowsLoadRetry)

        let confirm = GitConfirmViewModel(thread: thread, confirmAction: .push, client: unattached, feedbackStore: feedback)
        await confirm.load()
        XCTAssertFalse(confirm.allowsLoadRetry)

        // Transient error keeps Retry available.
        let transient = PreviewGoatCoreClient()
        transient.forcedError = GoatCoreError.environmentOffline(environmentID: thread.environmentId)
        let overviewOffline = GitOverviewViewModel(thread: thread, client: transient, feedbackStore: feedback)
        await overviewOffline.load()
        XCTAssertTrue(overviewOffline.allowsLoadRetry)

        let commitOffline = GitCommitViewModel(thread: thread, client: transient, feedbackStore: feedback)
        await commitOffline.load()
        XCTAssertTrue(commitOffline.allowsLoadRetry)

        let branchesOffline = GitBranchesViewModel(thread: thread, client: transient, feedbackStore: feedback)
        await branchesOffline.load()
        XCTAssertTrue(branchesOffline.allowsLoadRetry)

        let confirmOffline = GitConfirmViewModel(thread: thread, confirmAction: .push, client: transient, feedbackStore: feedback)
        await confirmOffline.load()
        XCTAssertTrue(confirmOffline.allowsLoadRetry)
    }

    // MARK: - P7T2a-09: Native Glass Sheet Headers & Circular xmark Close on GitCommit

    func testGitSheetsUseNativeNavigationHeadersAndCircularXmarkOnGitCommit() throws {
        let gitDir = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Git", isDirectory: true)

        for filename in ["GitOverviewSheetView.swift", "GitCommitSheetView.swift", "GitBranchesSheetView.swift"] {
            let source = try String(contentsOf: gitDir.appendingPathComponent(filename), encoding: .utf8)
            XCTAssertFalse(
                source.contains(".toolbar(.hidden, for: .navigationBar)"),
                "\(filename) must use the native glass sheet navigation header instead of hiding .navigationBar"
            )
            XCTAssertTrue(
                source.contains("GitNativeSheetHeaderModifier"),
                "\(filename) should apply GitNativeSheetHeaderModifier"
            )
        }

        let commitSource = try String(
            contentsOf: gitDir.appendingPathComponent("GitCommitSheetView.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(commitSource.contains("leadingCancelTitle"))
    }

    func testRefreshSuppressesRetryWhenUnattachedHasThreadGateAndProviderURLParsing() async {
        let unattached = UnconfiguredGoatCoreClient()
        let overview = GitOverviewViewModel(thread: thread, client: unattached, feedbackStore: ThreadGitActionFeedbackStore())
        await overview.refresh()
        XCTAssertFalse(overview.allowsLoadRetry)

        XCTAssertFalse(
            ThreadGitChromeBridge.hasActionableGitMenuEntry(
                isRepo: true,
                hasThread: false,
                quickActionDisabled: true,
                canOpenQuickAction: false,
                canOpenReview: true,
                canOpenGitOverview: true,
                mergeBackAvailable: false,
                canMergeBack: false
            )
        )

        XCTAssertEqual(
            ThreadGitPullRequestRouting.parseChangeRequestURL("https://github.com/goat-si/goat/pull/42/files"),
            .init(repository: "goat-si/goat", number: 42)
        )
        XCTAssertEqual(
            ThreadGitPullRequestRouting.parseChangeRequestURL("https://forgejo.example.com/goat-si/goat/pulls/19"),
            .init(repository: "goat-si/goat", number: 19)
        )
        XCTAssertEqual(
            ThreadGitPullRequestRouting.parseChangeRequestURL("https://gitlab.example.com/org/sub/repo/-/merge_requests/15/diffs"),
            .init(repository: "org/sub/repo", number: 15)
        )
        XCTAssertNil(
            ThreadGitPullRequestRouting.parseChangeRequestURL("https://example.com/not-a-pr")
        )
    }

    // MARK: - P9T2-02: GitOverview Branches & Worktrees Row Glyph Matches RN

    func testGitOverviewBranchesAndWorktreesIconMatchesRN() throws {
        let overviewURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Git/GitOverviewSheetView.swift")
        let source = try String(contentsOf: overviewURL, encoding: .utf8)
        XCTAssertTrue(
            source.contains("point.topleft.down.curvedto.point.bottomright.up"),
            "GitOverview Branches & worktrees row must match RN GitOverviewSheet.tsx:329"
        )
        XCTAssertFalse(
            source.contains("arrow.triangle.branch"),
            "GitOverview must not use arrow.triangle.branch where RN uses point.topleft.down.curvedto.point.bottomright.up"
        )
    }
}
