import XCTest
@testable import GoatMobileiOSCore

/// P16N-02: with the keyboard up and a pending card, the floating band keeps its room above the card, so it stays
/// below the header (RN lifts the control above the card, ThreadDetailScreen.tsx:1186-1197; the column cap leaves the
/// reserve, ThreadComposerColumn).
@MainActor
final class ThreadBandReserveTests: XCTestCase {
    private func state(agents: Bool) -> FloatingControlState {
        var input = ThreadFloatingControlInput()
        input.isReady = true
        input.canOpenAgents = true
        if agents { input.agents = AgentPillSegment(label: "3/5", accessibilityLabel: "3 of 5 agents working") }
        return ThreadFloatingControlLogic.state(input)
    }

    func testTheBandReservesItsCoverageAboveThePendingCardWhileItShows() {
        XCTAssertEqual(ThreadFloatingControlLogic.pendingTopReserve(state(agents: true), hasStatus: false),
                       ThreadFloatingControlLogic.coverage)
        XCTAssertEqual(ThreadFloatingControlLogic.pendingTopReserve(state(agents: false), hasStatus: false), 0)
    }

    /// P18B-06: the scroll-to-end circle alone gives the feed no coverage (RN `showFloatingStatus`), but it still floats
    /// over the feed's bottom edge, so the card keeps room for it or the circle sits over the card title.
    func testTheScrollToEndCircleAloneKeepsItsRoomAboveTheCard() {
        var input = ThreadFloatingControlInput()
        input.isReady = true
        input.followsEnd = false
        let circleOnly = ThreadFloatingControlLogic.state(input)
        XCTAssertTrue(circleOnly.showsScrollToEnd)
        XCTAssertFalse(ThreadFloatingControlLogic.reservesCoverage(circleOnly, hasStatus: false), "RN: the feed keeps no coverage")
        XCTAssertEqual(ThreadFloatingControlLogic.pendingTopReserve(circleOnly, hasStatus: false),
                       ThreadFloatingControlLogic.coverage)
    }

    /// P18B-06: a larger Dynamic Type size grows the capsule past RN's 44 pt control, and the band's room grows with it,
    /// so neither the feed's last row nor the room above the card is short.
    func testALargerCapsuleWidensTheBandsRoom() {
        XCTAssertEqual(ThreadFloatingControlLogic.coverage(capsuleHeight: 44), ThreadFloatingControlLogic.coverage)
        XCTAssertEqual(ThreadFloatingControlLogic.coverage(capsuleHeight: 30), ThreadFloatingControlLogic.coverage)
        XCTAssertEqual(ThreadFloatingControlLogic.coverage(capsuleHeight: 60), ThreadFloatingControlLogic.coverage + 16)
        XCTAssertEqual(
            ThreadFloatingControlLogic.pendingTopReserve(state(agents: true), hasStatus: false, findBarHeight: 0, capsuleHeight: 60),
            ThreadFloatingControlLogic.coverage + 16
        )
    }

    /// A short column with the keyboard up: the card's cap leaves the band's room above it.
    func testAShortColumnKeepsTheBandBelowTheHeader() {
        let reserve = ThreadFloatingControlLogic.pendingTopReserve(state(agents: true), hasStatus: false)
        let available: CGFloat = 300, composer: CGFloat = 0
        let card = ThreadPendingRequestsLayout.cap(available: available, composerHeight: composer, topReserve: reserve)
        XCTAssertGreaterThanOrEqual(available - composer - card, ThreadFloatingControlLogic.coverage)
    }

    /// An open find bar sits at the feed's top edge, so the room above the card holds it and the band without overlap.
    func testAnOpenFindBarKeepsItsOwnRoomAboveTheBand() {
        XCTAssertEqual(ThreadFloatingControlLogic.pendingTopReserve(state(agents: true), hasStatus: false, findBarHeight: 52),
                       ThreadFloatingControlLogic.coverage + 52)
        XCTAssertEqual(ThreadFloatingControlLogic.pendingTopReserve(state(agents: false), hasStatus: false, findBarHeight: 52), 52)
    }

    /// RN composerPopoverLift (ThreadDetailScreen.tsx:1180-1184): an open '@' or '/' menu lifts the control by its
    /// height plus 8 pt, and nothing while the composer slot is hidden or no menu is open.
    func testAnOpenComposerMenuLiftsTheBandAboveIt() {
        XCTAssertEqual(ThreadFloatingControlLogic.popoverLift(popoverHeight: 220, composerHidden: false), 228)
        XCTAssertEqual(ThreadFloatingControlLogic.popoverLift(popoverHeight: 0, composerHidden: false), 0)
        XCTAssertEqual(ThreadFloatingControlLogic.popoverLift(popoverHeight: 220, composerHidden: true), 0)
    }

    /// P18B-07: RN lifts the control by the larger of the pending card and the menu lift
    /// (`ThreadDetailScreen.tsx:1186-1197`). The band already sits on the card's top edge, so a menu lifts it only by
    /// what the menu reaches above the card.
    func testAMenuOverAPendingCardLiftsTheBandOnlyPastTheCard() {
        XCTAssertEqual(ThreadFloatingControlLogic.popoverLift(popoverHeight: 220, composerHidden: false, pendingSlotHeight: 150), 78)
        XCTAssertEqual(ThreadFloatingControlLogic.popoverLift(popoverHeight: 220, composerHidden: false, pendingSlotHeight: 300), 0)
        XCTAssertEqual(ThreadFloatingControlLogic.popoverLift(popoverHeight: 220, composerHidden: false, pendingSlotHeight: 0), 228)
    }
}
