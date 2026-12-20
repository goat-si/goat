import XCTest
@testable import GoatMobileiOSCore

/// Live run of #6568 round 4: the feed opened with Latest showing although its content fit, and after Submit the question
/// left no row. RN opens at the newest message with no button (ThreadFeed.tsx:855-856), and shows the answered question as
/// one row, "<question>: <answer>" (thread-work-log.tsx:1222).
@MainActor
final class ThreadFeedPass11Tests: XCTestCase {
    private func showsLatest(_ viewModel: ThreadDetailViewModel) -> Bool {
        var input = ThreadFloatingControlInput()
        input.isReady = true
        input.followsEnd = viewModel.scrollState.isPinnedToBottom
        return ThreadFloatingControlLogic.state(input).showsScrollToEnd
    }

    /// The live sequence: messages arrive, then work rows, the keyboard and the question card take room, then the question
    /// resolves and the pending slot shrinks. Latest follows the real distance from the end, and a feed that fits never shows it.
    func testLatestFollowsTheDistanceFromTheEndAndAFeedThatFitsNeverShowsIt() {
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        viewModel.updateFeedEnd(contentFits: true, nearEnd: true, following: true)       // the messages
        XCTAssertFalse(showsLatest(viewModel))
        viewModel.updateFeedEnd(contentFits: true, nearEnd: false, following: false)     // work rows; following stopped
        XCTAssertFalse(showsLatest(viewModel), "the content fits: there is nothing below to go to")
        viewModel.updateFeedEnd(contentFits: false, nearEnd: false, following: false)    // the card and keyboard; scrolled up
        XCTAssertTrue(showsLatest(viewModel))
        viewModel.updateFeedEnd(contentFits: true, nearEnd: false, following: false)     // resolved: the slot shrinks
        XCTAssertFalse(showsLatest(viewModel))
        viewModel.updateFeedEnd(contentFits: false, nearEnd: true, following: false)     // longer, read to the end
        XCTAssertFalse(showsLatest(viewModel))
    }

    /// The end is measured with the insets the feed scrolls under (the navigation bar above, the floating control band below).
    func testTheEndIsMeasuredWithTheInsets() {
        let fits = ThreadFeedScrollMetrics.measure(offsetY: -120, containerHeight: 800, contentHeight: 500, insetTop: 120, insetBottom: 116)
        XCTAssertTrue(fits.contentFits)
        XCTAssertTrue(fits.nearBottom)
        let tooTall = ThreadFeedScrollMetrics.measure(offsetY: -120, containerHeight: 800, contentHeight: 700, insetTop: 120, insetBottom: 116)
        XCTAssertFalse(tooTall.contentFits, "500 + 236 of insets fit in 800, 700 + 236 does not")
        XCTAssertFalse(tooTall.nearBottom)
        let atEnd = ThreadFeedScrollMetrics.measure(offsetY: 700 + 116 - 800, containerHeight: 800, contentHeight: 700, insetTop: 120, insetBottom: 116)
        XCTAssertTrue(atEnd.nearBottom, "scrolled to the end, the band's inset included")
        let justAbove = ThreadFeedScrollMetrics.measure(offsetY: 700 + 116 - 800 - 60, containerHeight: 800, contentHeight: 700, insetTop: 120, insetBottom: 116)
        XCTAssertFalse(justAbove.nearBottom, "60 pt from the end is more than the 48 pt allowance")
    }

    /// While the content fits, the scroll view's own report of a row is never a find reveal, so following does not stop.
    func testAScreenWriteWhileTheContentFitsIsNotAReveal() {
        var follow = ThreadFeedEndFollow()
        _ = follow.begin(key: "t1:filled")
        follow.settled()
        XCTAssertFalse(follow.screenMoved(to: "r1", jumped: false, tailRowIDs: ["r6", "r7", "r8"], contentFits: true))
        XCTAssertTrue(follow.isFollowing)
        XCTAssertFalse(follow.screenMoved(to: "r1", jumped: false, tailRowIDs: ["r6", "r7", "r8"], contentFits: false))
        XCTAssertFalse(follow.isFollowing, "a find match in a feed that does not fit still stops following")
    }

    /// Row 2: the answered question the client projects from request.resolved is one visible row in the settled turn.
    func testAnAnsweredQuestionIsOneRowOfQuestionAndAnswer() {
        let at = Date(timeIntervalSince1970: 1_800_000_000)
        let user = ThreadMessageItem(id: "u1", role: .user, authorLabel: "You", body: "Pick the release channel", timestampLabel: "",
                                     isStreaming: false, createdAt: at, updatedAt: at)
        let source = ThreadFeedSource(
            entries: [
                .message(ThreadFeedMessage(item: user, runID: "r1", createdAt: at)),
                .activity(ThreadFeedActivity(
                    id: "q1", createdAt: at.addingTimeInterval(5), runID: "r1", kind: .userInputRequest, lifecycle: .completed,
                    action: .other, label: "Which layout should be used?", questionAnswer: "Compact"
                )),
            ],
            latestRun: ThreadFeedRun(runID: "r1", status: .completed, startedAt: at, completedAt: at.addingTimeInterval(9), turnEnded: true)
        )
        let rows = ThreadFeedPresenter.rows(for: source, disclosure: ThreadFeedDisclosure())
        let text = String(describing: rows)
        XCTAssertTrue(text.contains("Which layout should be used?"))
        XCTAssertTrue(text.contains("Compact"))
    }

    /// The answered question carries RN's message icon (lib/threadActivityIcons.ts:77-80), not the generic tool icon.
    func testAnAnsweredQuestionUsesTheMessageIcon() {
        let activity = ThreadFeedActivity(
            id: "q1", createdAt: Date(), runID: "r1", kind: .userInputRequest, lifecycle: .completed, action: .other,
            label: "Which layout should be used?", questionAnswer: "Compact"
        )
        XCTAssertEqual(activity.rowGlyph, .symbol("bubble.left"))
    }
}
