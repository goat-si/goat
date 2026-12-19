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

    /// A short column with the keyboard up: the card's cap leaves the band's room above it.
    func testAShortColumnKeepsTheBandBelowTheHeader() {
        let reserve = ThreadFloatingControlLogic.pendingTopReserve(state(agents: true), hasStatus: false)
        let available: CGFloat = 300, composer: CGFloat = 0
        let card = ThreadPendingRequestsLayout.cap(available: available, composerHeight: composer, topReserve: reserve)
        XCTAssertGreaterThanOrEqual(available - composer - card, ThreadFloatingControlLogic.coverage)
    }
}
