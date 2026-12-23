import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadGitPass15Tests: XCTestCase {
    private let thread = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-pass15")

    // MARK: - P15C-03 & P10T1-04: View PR & Linked PR Stay Visible and Fall Back to External Browser

    func testGitOverviewKeepsViewPRVisibleWhenProjectIDMissingUnsupportedForgeOrRouteUnregistered() async throws {
        let client = PreviewGoatCoreClient()
        let store = ThreadGitActionFeedbackStore()

        // 1. Missing projectId: RN keeps View PR visible (GitOverviewSheet.tsx:151-167, useOpenPullRequest.ts:32-36).
        let noProjectStatus = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/no-project",
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            pr: ThreadGitPullRequestInfo(
                number: 41,
                state: "open",
                url: "https://github.com/goat-si/goat/pull/41"
            ),
            projectId: nil
        )
        let vmNoProject = GitOverviewViewModel(
            thread: thread,
            client: client,
            feedbackStore: store,
            initialStatus: noProjectStatus
        )
        XCTAssertTrue(
            vmNoProject.visibleMenuRows(canOpenPullRequest: true).contains(where: { $0.item.kind == .openPR }),
            "P15C-03: View PR must stay visible when projectId is missing"
        )
        let noProjectRow = try XCTUnwrap(vmNoProject.visibleMenuRows(canOpenPullRequest: true).first(where: { $0.item.kind == .openPR }))
        XCTAssertEqual(
            vmNoProject.resolveSelection(for: noProjectRow, canOpenPullRequest: true),
            .openExternalURL(try XCTUnwrap(URL(string: "https://github.com/goat-si/goat/pull/41")))
        )

        // 2. Unsupported forge URL (P10T1-04): RN keeps View PR visible and opens externally.
        let bitbucketStatus = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/bitbucket",
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            pr: ThreadGitPullRequestInfo(
                number: 12,
                state: "open",
                url: "https://dev.azure.com/goat-si/goat/_git/goat/pullrequest/12"
            ),
            sourceControlProviderKind: .bitbucket,
            projectId: "proj-goat"
        )
        let vmBitbucket = GitOverviewViewModel(
            thread: thread,
            client: client,
            feedbackStore: store,
            initialStatus: bitbucketStatus
        )
        XCTAssertTrue(
            vmBitbucket.visibleMenuRows(canOpenPullRequest: true).contains(where: { $0.item.kind == .openPR }),
            "P10T1-04/P15C-03: View PR must stay visible for unsupported forge URLs"
        )
        let bitbucketRow = try XCTUnwrap(vmBitbucket.visibleMenuRows(canOpenPullRequest: true).first(where: { $0.item.kind == .openPR }))
        XCTAssertEqual(
            vmBitbucket.resolveSelection(for: bitbucketRow, canOpenPullRequest: true),
            .openExternalURL(try XCTUnwrap(URL(string: "https://dev.azure.com/goat-si/goat/_git/goat/pullrequest/12")))
        )

        // 3. Unregistered .pullRequest route: View PR stays visible and opens externally;
        //    when registered & parseable, in-app .pullRequest still wins (never Safari).
        let githubStatus = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/github",
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            pr: ThreadGitPullRequestInfo(
                number: 77,
                state: "open",
                url: "https://github.com/goat-si/goat/pull/77"
            ),
            projectId: "proj-goat"
        )
        let vmUnregistered = GitOverviewViewModel(
            thread: thread,
            client: client,
            feedbackStore: store,
            initialStatus: githubStatus
        )
        XCTAssertTrue(
            vmUnregistered.visibleMenuRows(canOpenPullRequest: false).contains(where: { $0.item.kind == .openPR }),
            "P15C-03: View PR must stay visible when .pullRequest route is unavailable"
        )
        let githubRow = try XCTUnwrap(vmUnregistered.visibleMenuRows(canOpenPullRequest: false).first(where: { $0.item.kind == .openPR }))
        XCTAssertEqual(
            vmUnregistered.resolveSelection(for: githubRow, canOpenPullRequest: false),
            .openExternalURL(try XCTUnwrap(URL(string: "https://github.com/goat-si/goat/pull/77")))
        )
        XCTAssertEqual(
            vmUnregistered.resolveSelection(for: githubRow, canOpenPullRequest: true),
            .replaceAndNavigate(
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
        )

        // 4. Disallowed scheme (fail-closed openExternalUrl.ts allowlist) -> Unable to open alert.
        let unsafeStatus = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/unsafe",
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            pr: ThreadGitPullRequestInfo(
                number: 99,
                state: "open",
                url: "javascript:alert(1)"
            ),
            projectId: "proj-goat"
        )
        let vmUnsafe = GitOverviewViewModel(
            thread: thread,
            client: client,
            feedbackStore: store,
            initialStatus: unsafeStatus
        )
        let unsafeRow = try XCTUnwrap(vmUnsafe.visibleMenuRows(canOpenPullRequest: true).first(where: { $0.item.kind == .openPR }))
        XCTAssertEqual(
            vmUnsafe.resolveSelection(for: unsafeRow, canOpenPullRequest: true),
            .showAlert(title: "Unable to open PR", message: "The pull request could not be opened.")
        )
    }

    func testLinkedPullRequestsAllowlistReviewAndBridgeExternalFallback() async throws {
        // Fail-closed external allowlist (RN openExternalUrl.ts:66-90).
        XCTAssertNotNil(ThreadGitPullRequestRouting.allowedExternalWebURL("https://bitbucket.org/a/b/pull-requests/1"))
        XCTAssertNotNil(ThreadGitPullRequestRouting.allowedExternalWebURL("http://git.internal/org/repo/pull/3"))
        XCTAssertNil(ThreadGitPullRequestRouting.allowedExternalWebURL("javascript:alert(1)"))
        XCTAssertNil(ThreadGitPullRequestRouting.allowedExternalWebURL("file:///etc/passwd"))
        XCTAssertNil(ThreadGitPullRequestRouting.allowedExternalWebURL("data:text/html,hi"))
        XCTAssertNil(ThreadGitPullRequestRouting.allowedExternalWebURL("mailto:dev@example.com"))
        XCTAssertNil(ThreadGitPullRequestRouting.allowedExternalWebURL("https://user:pass@github.com/a/b/pull/1"))
        XCTAssertNil(ThreadGitPullRequestRouting.allowedExternalWebURL(" https://github.com/a/b/pull/1"))
        XCTAssertNil(ThreadGitPullRequestRouting.allowedExternalWebURL("https://github.com/a/b/pull/1\n"))

        // Linked PR row resolves in-app when available, external when projectId/route/parser unavailable, nil when disallowed.
        let client = PreviewGoatCoreClient()
        let store = ThreadGitActionFeedbackStore()
        let bitbucketLink = ThreadGitLinkedPullRequest(
            repository: "goat-si/goat",
            number: 12,
            url: "https://dev.azure.com/goat-si/goat/_git/goat/pullrequest/12",
            title: "Bitbucket PR",
            state: "open"
        )
        let githubLink = ThreadGitLinkedPullRequest(
            repository: "goat-si/goat",
            number: 88,
            url: "https://github.com/goat-si/goat/pull/88",
            title: "GitHub PR",
            state: "open",
            projectId: "proj-goat"
        )
        let unsafeLink = ThreadGitLinkedPullRequest(
            repository: "goat-si/goat",
            number: 13,
            url: "javascript:void(0)",
            title: "Unsafe",
            state: "open"
        )
        let vm = GitOverviewViewModel(
            thread: thread,
            client: client,
            feedbackStore: store,
            initialStatus: ThreadGitStatusSnapshot(
                isRepo: true,
                refName: "feat/links",
                projectId: nil,
                linkedPullRequests: [bitbucketLink, githubLink, unsafeLink]
            )
        )
        XCTAssertEqual(
            vm.resolveLinkedPullRequestDestination(bitbucketLink, canOpenInApp: true),
            .externalBrowser(try XCTUnwrap(URL(string: bitbucketLink.url)))
        )
        XCTAssertEqual(
            vm.resolveLinkedPullRequestDestination(githubLink, canOpenInApp: false),
            .externalBrowser(try XCTUnwrap(URL(string: githubLink.url)))
        )
        XCTAssertEqual(
            vm.resolveLinkedPullRequestDestination(githubLink, canOpenInApp: true),
            .inApp(
                .pullRequest(
                    environmentId: thread.environmentId,
                    projectId: "proj-goat",
                    repository: "goat-si/goat",
                    number: 88,
                    host: "github.com",
                    threadId: thread.threadId,
                    navigationUrl: githubLink.url
                )
            )
        )
        XCTAssertNil(vm.resolveLinkedPullRequestDestination(unsafeLink, canOpenInApp: true))

        // ThreadGitChromeBridge with openExternalURL falls back cleanly for unsupported forge / missing projectId,
        // prefers in-app `.pullRequest` when registered & parseable, and rejects PR-shaped disallowed URLs.
        var openedExternally: [URL] = []
        let emptyNav = GoatNavigator(registry: GoatDestinationRegistry())
        let actions = ThreadGitChromeBridge.actions(
            for: thread,
            projectId: nil,
            navigator: emptyNav,
            client: client,
            feedbackStore: store,
            openExternalURL: { openedExternally.append($0) }
        )
        let openCR = try XCTUnwrap(actions.openChangeRequest)
        XCTAssertTrue(openCR("https://dev.azure.com/goat-si/goat/_git/goat/pullrequest/12"))
        XCTAssertFalse(openCR("javascript:alert(1)"))
        XCTAssertEqual(openedExternally.map(\.absoluteString), ["https://dev.azure.com/goat-si/goat/_git/goat/pullrequest/12"])

        // PR-shaped disallowed URLs must fail closed on BOTH in-app and external paths even when `.pullRequest` is registered.
        let prRegistry = GoatDestinationRegistry()
        prRegistry.register(.pullRequest) { _ in EmptyView() }
        let prNav = GoatNavigator(registry: prRegistry)
        openedExternally.removeAll()
        let registeredActions = ThreadGitChromeBridge.actions(
            for: thread,
            projectId: "proj-goat",
            navigator: prNav,
            client: client,
            feedbackStore: store,
            openExternalURL: { openedExternally.append($0) }
        )
        let registeredOpenCR = try XCTUnwrap(registeredActions.openChangeRequest)
        let prShapedDisallowed = [
            "javascript://github.com/goat-si/goat/pull/42",
            "file://github.com/goat-si/goat/pull/42",
            "itms-services://github.com/goat-si/goat/pull/42",
            "https://user:pass@github.com/goat-si/goat/pull/42",
        ]
        for unsafeURL in prShapedDisallowed {
            XCTAssertNil(ThreadGitPullRequestRouting.parseChangeRequestURL(unsafeURL), "Must reject \(unsafeURL)")
            XCTAssertNil(
                ThreadGitPullRequestRouting.destination(
                    thread: thread,
                    status: ThreadGitStatusSnapshot(
                        isRepo: true,
                        refName: "feat/unsafe",
                        pr: ThreadGitPullRequestInfo(number: 42, state: "open", url: unsafeURL),
                        projectId: "proj-goat"
                    ),
                    canOpenInApp: true
                ),
                "Destination must reject \(unsafeURL)"
            )
            XCTAssertFalse(registeredOpenCR(unsafeURL), "Bridge must reject \(unsafeURL)")
        }
        XCTAssertTrue(openedExternally.isEmpty)
        XCTAssertTrue(prNav.path.isEmpty)

        // Registered `.pullRequest` wins for parseable GitHub URLs (no external open); Bitbucket falls back externally.
        XCTAssertTrue(registeredOpenCR("https://github.com/goat-si/goat/pull/77"))
        XCTAssertTrue(openedExternally.isEmpty)
        XCTAssertEqual(
            prNav.path.last,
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
        XCTAssertTrue(registeredOpenCR("https://dev.azure.com/goat-si/goat/_git/goat/pullrequest/12"))
        XCTAssertEqual(openedExternally.map(\.absoluteString), ["https://dev.azure.com/goat-si/goat/_git/goat/pullrequest/12"])

        // ThreadReviewViewModel falls back to external browser for unsupported forge and rejects disallowed schemes.
        openedExternally.removeAll()
        client.configurePreviewGitStatus(
            ThreadGitStatusSnapshot(
                isRepo: true,
                refName: "feat/ship",
                isDefaultRef: false,
                hasPrimaryRemote: true,
                hasUpstream: true,
                pr: ThreadGitPullRequestInfo(number: 42, state: "open", url: "https://example.com/not-a-pr"),
                projectId: "proj-goat"
            ),
            for: thread.threadId
        )
        let reviewVM = ThreadReviewViewModel(thread: thread, client: client, feedbackStore: store)
        await reviewVM.load()
        XCTAssertNil(reviewVM.openPullRequestRoute)
        XCTAssertTrue(reviewVM.showsQuickGitAction(canOpenPullRequest: true))
        await reviewVM.runQuickGitAction(navigator: emptyNav, openExternalURL: { openedExternally.append($0) })
        XCTAssertEqual(openedExternally.map(\.absoluteString), ["https://example.com/not-a-pr"])

        client.configurePreviewGitStatus(
            ThreadGitStatusSnapshot(
                isRepo: true,
                refName: "feat/ship",
                isDefaultRef: false,
                hasPrimaryRemote: true,
                hasUpstream: true,
                pr: ThreadGitPullRequestInfo(number: 42, state: "open", url: "javascript:alert(1)"),
                projectId: "proj-goat"
            ),
            for: thread.threadId
        )
        await reviewVM.refresh()
        XCTAssertFalse(reviewVM.showsQuickGitAction(canOpenPullRequest: true))
    }

    // MARK: - P15C-04: Pull-to-Refresh Bumps Status Revision So Thread Chrome Reloads

    func testGitOverviewRefreshBumpsStatusRevisionOnSuccessAndNotOnFailure() async throws {
        let client = ControlledGitProgressClient()
        let store = ThreadGitActionFeedbackStore()
        let initial = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/external-change",
            hasWorkingTreeChanges: false,
            aheadCount: 1,
            projectId: "proj-goat"
        )
        client.statusResult = .success(initial)

        let vm = GitOverviewViewModel(
            thread: thread,
            client: client,
            feedbackStore: store,
            initialStatus: initial
        )
        XCTAssertEqual(store.statusRevision(for: thread), 0)

        // Successful pull-to-refresh must bump statusRevision so ThreadDetailView reloads chrome (P15C-04).
        await vm.refresh()
        XCTAssertEqual(
            store.statusRevision(for: thread),
            1,
            "P15C-04: GitOverviewViewModel.refresh() must call feedbackStore.recordStatusChange(for:)"
        )

        // Failed pull-to-refresh must NOT bump statusRevision.
        client.statusResult = .failure(GoatCoreError.rpcFailure(message: "Connection lost"))
        await vm.refresh()
        XCTAssertEqual(store.statusRevision(for: thread), 1)

        // Cancelled pull-to-refresh must NOT bump statusRevision.
        client.statusResult = .failure(CancellationError())
        await vm.refresh()
        XCTAssertEqual(store.statusRevision(for: thread), 1)
    }

    // MARK: - P17B-09: ThreadReviewScreen Checks openURL Acceptance and Shows Unable to Open Alert

    func testReviewScreenChecksOpenURLAcceptanceInsteadOfIgnoringRefusal() throws {
        let screenURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/DevTools/Diff/ThreadReviewScreen.swift")
        let source = try String(contentsOf: screenURL, encoding: .utf8)
        XCTAssertFalse(
            source.contains("openURL($0)"),
            "P17B-09: ThreadReviewScreen must not call openURL without checking accepted result"
        )
        XCTAssertTrue(
            source.contains("openURL(url) { accepted in"),
            "P17B-09: ThreadReviewScreen must check openURL acceptance like GitOverviewSheetView"
        )
        XCTAssertTrue(
            source.contains("viewModel.reportOpenPRFailed()"),
            "P17B-09: ThreadReviewScreen must present the Unable to open alert on OS refusal"
        )
    }

    func testReviewViewModelReportsUnableToOpenAlertOnExternalRefusalAndDisallowedURL() async {
        let client = PreviewGoatCoreClient()
        let store = ThreadGitActionFeedbackStore()
        let emptyNav = GoatNavigator(registry: GoatDestinationRegistry())

        // GitHub PR refused by OS openURL -> "Unable to open PR" / "The pull request could not be opened."
        client.configurePreviewGitStatus(
            ThreadGitStatusSnapshot(
                isRepo: true,
                refName: "feat/refused-pr",
                isDefaultRef: false,
                hasPrimaryRemote: true,
                hasUpstream: true,
                pr: ThreadGitPullRequestInfo(number: 55, state: "open", url: "https://dev.azure.com/goat-si/goat/_git/goat/pullrequest/55"),
                sourceControlProviderKind: .github,
                projectId: "proj-goat"
            ),
            for: thread.threadId
        )
        let vm = ThreadReviewViewModel(thread: thread, client: client, feedbackStore: store)
        await vm.load()
        XCTAssertFalse(vm.isAlertPresented)

        // Accepted external open leaves alert dismissed.
        await vm.runQuickGitAction(navigator: emptyNav, openExternalURL: { _ in })
        XCTAssertFalse(vm.isAlertPresented)

        // Refused external open (openURL completion receives accepted == false) presents RN alert.
        await vm.runQuickGitAction(navigator: emptyNav, openExternalURL: { _ in vm.reportOpenPRFailed() })
        XCTAssertTrue(vm.isAlertPresented)
        XCTAssertEqual(vm.alertTitle, "Unable to open PR")
        XCTAssertEqual(vm.alertMessage, "The pull request could not be opened.")

        // Missing external opener also fails closed into the alert.
        vm.isAlertPresented = false
        await vm.runQuickGitAction(navigator: emptyNav, openExternalURL: nil)
        XCTAssertTrue(vm.isAlertPresented)
        XCTAssertEqual(vm.alertTitle, "Unable to open PR")

        // GitLab MR uses MR terminology in the Unable to open alert.
        vm.isAlertPresented = false
        client.configurePreviewGitStatus(
            ThreadGitStatusSnapshot(
                isRepo: true,
                refName: "feat/gitlab-mr",
                isDefaultRef: false,
                hasPrimaryRemote: true,
                hasUpstream: true,
                pr: ThreadGitPullRequestInfo(number: 18, state: "open", url: "javascript:alert(1)"),
                sourceControlProviderKind: .gitlab,
                projectId: "proj-gl"
            ),
            for: thread.threadId
        )
        await vm.refresh()
        await vm.runQuickGitAction(navigator: emptyNav, openExternalURL: { _ in })
        XCTAssertTrue(vm.isAlertPresented)
        XCTAssertEqual(vm.alertTitle, "Unable to open MR")
        XCTAssertEqual(vm.alertMessage, "The merge request could not be opened.")
    }
}
