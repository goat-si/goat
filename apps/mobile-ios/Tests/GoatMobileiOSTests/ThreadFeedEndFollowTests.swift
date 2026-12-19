import XCTest
@testable import GoatMobileiOSCore

/// The live run opened threads partway up with Latest showing. RN opens at the newest row and follows the end while rows
/// arrive, including a second load step (ThreadFeed.tsx:330-334,381,407,808-825,855-856); only the user's own scroll away
/// from the end stops following.
final class ThreadFeedEndFollowTests: XCTestCase {
    func testOpeningLandsAtTheEndAndFollowsWhileTheWorkLogArrives() {
        var follow = ThreadFeedEndFollow()
        XCTAssertTrue(follow.begin(key: ThreadFeedEndFollow.landingKey(threadID: "t1", hasRows: false)))
        XCTAssertTrue(follow.begin(key: ThreadFeedEndFollow.landingKey(threadID: "t1", hasRows: true)), "filling the list lands again")
        XCTAssertTrue(follow.isSettling)
        // Messages first, then the work log: the content grows and the end moves away without a user scroll.
        follow.geometryChanged(nearBottom: false, userScrolling: false)
        XCTAssertTrue(follow.shouldScrollToEnd(nearBottom: false, disclosing: false))
        XCTAssertTrue(follow.isPinned(nearBottom: false), "no Latest button while the feed follows the end")
    }

    func testTheSameListDoesNotLandAgain() {
        var follow = ThreadFeedEndFollow()
        _ = follow.begin(key: "t1:filled")
        follow.settled()
        XCTAssertFalse(follow.begin(key: "t1:filled"))
        XCTAssertFalse(follow.isSettling)
    }

    func testScrollingUpStopsFollowingAndShowsLatest() {
        var follow = ThreadFeedEndFollow()
        _ = follow.begin(key: "t1:filled")
        follow.userScrollBegan()
        XCTAssertFalse(follow.isSettling, "the user's scroll ends the landing")
        follow.geometryChanged(nearBottom: false, userScrolling: true)
        XCTAssertFalse(follow.shouldScrollToEnd(nearBottom: false, disclosing: false))
        XCTAssertFalse(follow.isPinned(nearBottom: false))
        follow.geometryChanged(nearBottom: true, userScrolling: true)
        XCTAssertTrue(follow.shouldScrollToEnd(nearBottom: false, disclosing: false), "back at the end, it follows again")
    }

    func testOpeningAFoldKeepsTheRowInPlace() {
        var follow = ThreadFeedEndFollow()
        _ = follow.begin(key: "t1:filled")
        follow.settled()
        XCTAssertFalse(follow.shouldScrollToEnd(nearBottom: false, disclosing: true))
        follow.disclosed()
        XCTAssertFalse(follow.shouldScrollToEnd(nearBottom: false, disclosing: false), "the opened rows stay where the user put them")
    }

    func testFindRevealAndJumpToLatest() {
        var follow = ThreadFeedEndFollow()
        _ = follow.begin(key: "t1:filled")
        follow.revealed()
        XCTAssertFalse(follow.isSettling)
        XCTAssertFalse(follow.shouldScrollToEnd(nearBottom: false, disclosing: false))
        follow.jumpedToEnd()
        XCTAssertTrue(follow.shouldScrollToEnd(nearBottom: false, disclosing: false))
    }

    func testAnotherThreadLandsAtItsEnd() {
        var follow = ThreadFeedEndFollow()
        _ = follow.begin(key: "t1:filled")
        follow.geometryChanged(nearBottom: false, userScrolling: true)
        XCTAssertTrue(follow.begin(key: "t2:filled"))
        XCTAssertTrue(follow.shouldScrollToEnd(nearBottom: false, disclosing: false))
    }

    func testAtTheEndNoScrollIsNeeded() {
        var follow = ThreadFeedEndFollow()
        _ = follow.begin(key: "t1:filled")
        XCTAssertFalse(follow.shouldScrollToEnd(nearBottom: true, disclosing: false), "no scroll per streamed token while already at the end")
    }

    /// ThreadDetailView writes the scroll target for Latest, a send and find in thread, and the scroll view writes it as rows
    /// append. Latest and a send are told apart by the screen's jump, not by the row id (review P2 on #6667), so a find match
    /// on the newest message stays in view, and the view's own report among the last rows changes nothing.
    func testFindOnTheNewestMessageIsARevealAndLatestIsAJump() {
        var follow = ThreadFeedEndFollow()
        _ = follow.begin(key: "t1:filled")
        follow.settled()
        XCTAssertFalse(follow.screenMoved(to: "r9", jumped: false, tailRowIDs: ["r8", "r9", "r10"]), "own report while a row appends")
        XCTAssertTrue(follow.shouldScrollToEnd(nearBottom: false, disclosing: false), "still following")
        XCTAssertFalse(follow.screenMoved(to: "m-last", jumped: false, tailRowIDs: ["w1", "w2", "w3"]), "find on the newest message")
        XCTAssertFalse(follow.shouldScrollToEnd(nearBottom: false, disclosing: false))
        XCTAssertTrue(follow.screenMoved(to: "m-last", jumped: true, tailRowIDs: ["w1", "w2", "w3"]), "Latest")
        XCTAssertTrue(follow.shouldScrollToEnd(nearBottom: false, disclosing: false))
    }

    /// #6680 review P2: a find reveal near the end holds there; being near the bottom does not resume following until the
    /// user scrolls or jumps to the end (RN suspends following for a find jump, ThreadFeed.tsx:430-433).
    func testARevealNearTheEndHoldsUntilTheUserScrollsOrJumps() {
        var follow = ThreadFeedEndFollow()
        _ = follow.begin(key: "t1:filled")
        follow.settled()
        follow.revealed()
        follow.geometryChanged(nearBottom: true, userScrolling: false)
        XCTAssertFalse(follow.shouldScrollToEnd(nearBottom: false, disclosing: false), "the match stays in view")
        follow.userScrollBegan()
        follow.geometryChanged(nearBottom: true, userScrolling: true)
        XCTAssertTrue(follow.shouldScrollToEnd(nearBottom: false, disclosing: false), "the user's own return to the end follows again")
        follow.revealed()
        follow.jumpedToEnd()
        XCTAssertTrue(follow.shouldScrollToEnd(nearBottom: false, disclosing: false), "Latest follows again")
    }
}
