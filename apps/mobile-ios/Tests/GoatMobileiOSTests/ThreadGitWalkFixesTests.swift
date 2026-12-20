import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadGitWalkFixesTests: XCTestCase {
    private let nightlyRef = GoatThreadRef(environmentId: "cc-linux-01", threadId: "thr-ci-nightly")
    private let penRouteRef = GoatThreadRef(environmentId: "macbookpro2", threadId: "thr-pen-route")
    private let m3aRef = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")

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

    // MARK: - M3-A Create PR: View PR Row, Linked PR Row, and Live-Wire ProjectId Fallback

    func testM3ACommitPushPRShowsViewPRRowAndLinkedPullRequestInGitOverview() async throws {
        let client = PreviewGoatCoreClient()
        let store = ThreadGitActionFeedbackStore()
        let registry = GoatDestinationRegistry()
        registry.register(.pullRequest) { _ in EmptyView() }
        let nav = GoatNavigator(registry: registry)

        let outcome = try await client.runThreadGitAction(
            thread: m3aRef,
            input: ThreadGitActionRequest(action: .commitPushPR)
        )
        XCTAssertEqual(outcome.updatedStatus.projectId, PreviewGoatCoreFixtures.goatProjectID)
        XCTAssertEqual(outcome.updatedStatus.repository, "goat-si/goat")
        XCTAssertEqual(outcome.updatedStatus.pr?.number, 6599)
        XCTAssertEqual(outcome.updatedStatus.pr?.projectId, PreviewGoatCoreFixtures.goatProjectID)
        XCTAssertEqual(outcome.updatedStatus.pr?.repository, "goat-si/goat")

        let overview = GitOverviewViewModel(thread: m3aRef, client: client, feedbackStore: store)
        await overview.load()
        XCTAssertEqual(overview.statusSummary, "Clean · PR #6599 open")

        let canOpen = ThreadGitPullRequestRouting.canOpen(route: overview.openPullRequestRoute, navigator: nav)
        XCTAssertTrue(canOpen, "View PR must be openable after Commit, push & PR on M3-A")

        let rows = overview.visibleMenuRows(canOpenPullRequest: canOpen)
        let viewPRRow = try XCTUnwrap(rows.first(where: { $0.item.kind == .openPR }))
        XCTAssertEqual(viewPRRow.item.label, "View PR")
        XCTAssertFalse(viewPRRow.item.disabled)
        XCTAssertEqual(rows.first(where: { $0.item.id == .commit })?.item.disabled, true)
        XCTAssertEqual(rows.first(where: { $0.item.id == .push })?.item.disabled, true)

        let linked = try XCTUnwrap(overview.linkedPullRequests.first(where: { $0.number == 6599 }))
        XCTAssertEqual(linked.repository, "goat-si/goat")
        XCTAssertEqual(linked.projectId, PreviewGoatCoreFixtures.goatProjectID)
        XCTAssertEqual(linked.source, "branch")
        XCTAssertTrue(linked.isOpen)

        let linkedRoute = try XCTUnwrap(overview.resolveLinkedPullRequestRoute(linked))
        XCTAssertEqual(linkedRoute, overview.openPullRequestRoute)
        guard case .pullRequest(let envId, let projectId, let repo, let number, let host, let tid, let navUrl) = linkedRoute else {
            return XCTFail("Expected .pullRequest route for newly created PR #6599")
        }
        XCTAssertEqual(projectId, PreviewGoatCoreFixtures.goatProjectID)
        XCTAssertEqual(repo, "goat-si/goat")
        XCTAssertEqual(number, 6599)

        let detail = try await client.loadPullRequestDetailV2(
            target: GoatPullRequestTarget(
                environmentId: envId,
                projectId: projectId,
                repository: repo,
                number: number,
                host: host,
                threadId: tid,
                navigationUrl: navUrl
            )
        )
        XCTAssertEqual(detail.entry.number, 6599)
        XCTAssertEqual(detail.entry.projectId, PreviewGoatCoreFixtures.goatProjectID)
    }

    func testGitOverviewAndReviewResolveViewPRFromThreadChromeWhenStatusOmitsProjectId() async throws {
        let client = ControlledGitProgressClient()
        client.chromeProjectID = "proj-live-wire"
        client.statusResult = .success(
            ThreadGitStatusSnapshot(
                isRepo: true,
                refName: "feat/ios-review-git",
                isDefaultRef: false,
                hasPrimaryRemote: true,
                hasUpstream: true,
                hasWorkingTreeChanges: false,
                aheadCount: 0,
                behindCount: 0,
                pr: ThreadGitPullRequestInfo(
                    number: 6599,
                    state: "open",
                    url: "https://github.com/goat-si/goat/pull/6599",
                    title: "Updates on feat/ios-review-git",
                    repository: "goat-si/goat",
                    projectId: nil
                ),
                sourceControlProviderKind: .github,
                projectId: nil,
                repository: "goat-si/goat",
                linkedPullRequests: [
                    ThreadGitLinkedPullRequest(
                        repository: "goat-si/goat",
                        number: 6599,
                        url: "https://github.com/goat-si/goat/pull/6599",
                        title: "Updates on feat/ios-review-git",
                        state: "open",
                        source: "branch",
                        projectId: nil
                    ),
                ],
                capabilities: ThreadGitCapabilities()
            )
        )
        let store = ThreadGitActionFeedbackStore()
        let registry = GoatDestinationRegistry()
        registry.register(.pullRequest) { _ in EmptyView() }
        let nav = GoatNavigator(registry: registry)

        let overview = GitOverviewViewModel(thread: m3aRef, client: client, feedbackStore: store)
        await overview.load()

        let canOpen = ThreadGitPullRequestRouting.canOpen(route: overview.openPullRequestRoute, navigator: nav)
        XCTAssertTrue(canOpen, "GitOverview must fall back to thread chrome projectId like RN useOpenPullRequest")
        let viewPR = overview.visibleMenuRows(canOpenPullRequest: canOpen).first(where: { $0.item.kind == .openPR })
        XCTAssertEqual(viewPR?.item.label, "View PR")
        let expectedRoute = GoatRoute.pullRequest(
            environmentId: m3aRef.environmentId,
            projectId: "proj-live-wire",
            repository: "goat-si/goat",
            number: 6599,
            host: "github.com",
            threadId: m3aRef.threadId,
            navigationUrl: "https://github.com/goat-si/goat/pull/6599"
        )
        XCTAssertEqual(overview.openPullRequestRoute, expectedRoute)
        let link = try XCTUnwrap(overview.linkedPullRequests.first)
        XCTAssertEqual(overview.resolveLinkedPullRequestRoute(link), expectedRoute)

        let review = ThreadReviewViewModel(thread: m3aRef, client: client, feedbackStore: store)
        await review.load()
        XCTAssertEqual(review.openPullRequestRoute, expectedRoute)
    }

    // MARK: - P14B-06: Unseeded Preview Threads Agree Between Chrome And Git Overview

    func testUnseededPreviewThreadsAgreeBetweenThreadChromeAndGitOverview() async throws {
        let client = PreviewGoatCoreClient()
        let unseededThreads = [
            GoatThreadRef(environmentId: "mac-studio", threadId: "thr-page2-markdown"),
            GoatThreadRef(environmentId: "macbookpro2", threadId: "thr-page2-push"),
        ]

        for ref in unseededThreads {
            let chrome = try await client.loadThreadChrome(threadID: ref.threadId)
            let overviewStatus = try await client.loadThreadGitStatus(thread: ref)
            let chromeStatus = try XCTUnwrap(chrome.gitStatus)

            XCTAssertEqual(chrome.currentBranch, overviewStatus.refName, "Branch mismatch for \(ref.threadId)")
            XCTAssertEqual(chromeStatus.refName, overviewStatus.refName, "Git ref mismatch for \(ref.threadId)")
            XCTAssertEqual(chromeStatus.hasWorkingTreeChanges, overviewStatus.hasWorkingTreeChanges)
            XCTAssertEqual(chromeStatus.changedFileCount, overviewStatus.workingTreeFiles.count)
            XCTAssertEqual(chromeStatus.aheadCount, overviewStatus.aheadCount)
            XCTAssertEqual(chromeStatus.behindCount, overviewStatus.behindCount)
            XCTAssertEqual(chromeStatus.openChangeRequest?.number, overviewStatus.pr?.number)
            XCTAssertEqual(chrome.projectId, overviewStatus.projectId)
        }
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
