import XCTest
@testable import GoatMobileiOSCore

/// The Git action toast under the thread header (RN `GitActionProgressOverlay.tsx`, `Toast.tsx`).
@MainActor
final class ThreadGitProgressOverlayTests: XCTestCase {
    private let start = Date(timeIntervalSince1970: 1_000)

    func testIdleShowsNothing() {
        XCTAssertNil(ThreadGitProgressPresentation.resolve(.idle))
    }

    func testRunningShowsTheLabelThenTheElapsedTimeOrTheLastOutputLine() throws {
        let early = try XCTUnwrap(ThreadGitProgressPresentation.resolve(
            .running(label: "Committing, pushing & creating PR", startedAt: start), now: start.addingTimeInterval(1)))
        XCTAssertEqual(early.tone, .running)
        XCTAssertEqual(early.line, "Committing, pushing & creating PR")
        XCTAssertFalse(early.showsDismiss, "a running action has no close button")
        XCTAssertFalse(early.escapeDismisses, "escape must not clear a running action")

        let later = try XCTUnwrap(ThreadGitProgressPresentation.resolve(
            .running(label: "Pushing", startedAt: start), now: start.addingTimeInterval(5)))
        XCTAssertEqual(later.line, "Pushing: Running for 5s")

        let output = try XCTUnwrap(ThreadGitProgressPresentation.resolve(
            .running(label: "Pushing", startedAt: start, lastOutputLine: "Writing objects: 100%"), now: start.addingTimeInterval(5)))
        XCTAssertEqual(output.line, "Pushing: Writing objects: 100%")
    }

    func testSuccessOffersTheChangeRequestInTheHostsWords() throws {
        let github = try XCTUnwrap(ThreadGitProgressPresentation.resolve(
            .success(title: "Pull request created", prUrl: "https://github.com/goat-si/goat/pull/6599")))
        XCTAssertEqual(github.tone, .success)
        XCTAssertEqual(github.openLabel, "Open PR")
        XCTAssertFalse(github.showsDismiss, "success dismisses itself")
        XCTAssertTrue(github.escapeDismisses)

        let gitlab = try XCTUnwrap(ThreadGitProgressPresentation.resolve(
            .success(title: "Pull request created", prUrl: "https://gitlab.com/goat/app/-/merge_requests/12")))
        XCTAssertEqual(gitlab.openLabel, "Open MR")

        let plain = try XCTUnwrap(ThreadGitProgressPresentation.resolve(.success(title: "Changes pushed")))
        XCTAssertNil(plain.openLabel)
    }

    func testFailureStaysWithACloseButton() throws {
        let failure = try XCTUnwrap(ThreadGitProgressPresentation.resolve(
            .failure(ThreadGitActionFailureMessage(title: "Pull failed", description: "Not a fast-forward"))))
        XCTAssertEqual(failure.tone, .failure)
        XCTAssertEqual(failure.line, "Pull failed: Not a fast-forward")
        XCTAssertEqual(failure.label, "Pull failed", "VoiceOver announces the label alone")
        XCTAssertTrue(failure.showsDismiss)
        XCTAssertTrue(failure.escapeDismisses)
    }

    func testHapticsOnlyWhenARunningActionFinishes() {
        let running = ThreadGitActionProgress.running(label: "Pushing", startedAt: start)
        let success = ThreadGitActionProgress.success(title: "Changes pushed")
        let failure = ThreadGitActionProgress.failure(ThreadGitActionFailureMessage(title: "Push failed"))
        XCTAssertEqual(ThreadGitProgressPresentation.haptic(from: running, to: success), .confirmAction)
        XCTAssertEqual(ThreadGitProgressPresentation.haptic(from: running, to: failure), .errorNotice)
        XCTAssertNil(ThreadGitProgressPresentation.haptic(from: .idle, to: success))
        XCTAssertNil(ThreadGitProgressPresentation.haptic(from: success, to: .idle))
        XCTAssertNil(ThreadGitProgressPresentation.haptic(from: .idle, to: running))
    }

    func testPreviewUsesTheHostsToastTitles() {
        XCTAssertEqual(PreviewGoatCoreClient.previewGitToastTitle(.commitPushPR, hadPullRequest: false), "Pull request created")
        XCTAssertEqual(PreviewGoatCoreClient.previewGitToastTitle(.createPR, hadPullRequest: true), "Pull request updated")
        XCTAssertEqual(PreviewGoatCoreClient.previewGitToastTitle(.commitPush, hadPullRequest: false), "Changes pushed")
        XCTAssertEqual(PreviewGoatCoreClient.previewGitToastTitle(.commit, hadPullRequest: false), "Changes committed")
    }

    func testHeaderQuickActionRunsThenFinishesWithAnOpenablePullRequest() async throws {
        let client = PreviewGoatCoreClient()
        let store = ThreadGitActionFeedbackStore()
        let thread = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")
        let nav = GoatNavigator(registry: GoatDestinationRegistry(), onUnregisteredRoute: { _ in })
        let actions = ThreadGitChromeBridge.actions(for: thread, projectId: nil, navigator: nav, client: client, feedbackStore: store)
        try XCTUnwrap(actions.runGitAction)(.commitPushPR)
        XCTAssertEqual(ThreadGitProgressPresentation.resolve(store.progress(for: thread))?.tone, .running)
        let deadline = Date().addingTimeInterval(5)
        // discipline-allow: test-fixed-sleep polls for the action's result with a deadline; it never reads a result after a fixed wait
        while store.isRunning(for: thread), Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        let finished = try XCTUnwrap(ThreadGitProgressPresentation.resolve(store.progress(for: thread)))
        XCTAssertEqual(finished.tone, .success)
        XCTAssertEqual(finished.label, "Pull request created")
        XCTAssertEqual(finished.openLabel, "Open PR")
    }

    func testAnOpenPRTheAppCannotShowSaysSoInTheToast() {
        let store = ThreadGitActionFeedbackStore()
        let thread = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")
        ThreadGitProgressPresentation.open("https://github.com/goat-si/goat/pull/6599", with: { _ in false }, store: store, thread: thread)
        XCTAssertEqual(store.failure(for: thread)?.title, "Unable to open PR")
        let opened = ThreadGitActionFeedbackStore()
        ThreadGitProgressPresentation.open("https://github.com/goat-si/goat/pull/6599", with: { _ in true }, store: opened, thread: thread)
        XCTAssertNil(opened.failure(for: thread))
    }

    func testTheDemoOffersOnlyThePullRequestTheActionMade() async throws {
        let client = PreviewGoatCoreClient()
        let keychain = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")
        let commit = try await client.runThreadGitAction(thread: keychain, input: ThreadGitActionRequest(action: .commit))
        XCTAssertNil(commit.prURL, "a commit on a branch with an open PR does not offer that PR")
        let created = try await client.runThreadGitAction(thread: keychain, input: ThreadGitActionRequest(action: .createPR))
        XCTAssertNotNil(created.prURL)
    }
}
