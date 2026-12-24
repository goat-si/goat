import CoreGraphics
import XCTest
@testable import GoatMobileiOSCore

/// #6702 fix round (relay Job 13 steps g and i, review item 1): a feed tap is a tap on the feed or between the pending
/// cards, never on the find bar, a trigger menu, the floating control or a card (RN `ThreadDetailScreen.tsx:1392-1446`,
/// composer overlay `pointerEvents="box-none"` at 1602-1603).
final class S8P11FeedTapRegionTests: XCTestCase {
    private let feed = CGRect(x: 0, y: 0, width: 400, height: 140)
    private let cardSlot = CGRect(x: 0, y: 140, width: 400, height: 360)

    func testFloatingPiecesOverTheFeedAreNotFeedTaps() {
        let findBar = CGRect(x: 12, y: 60, width: 376, height: 44)
        XCTAssertTrue(ThreadFeedTapRegions.accepts(location: CGPoint(x: 200, y: 20), areas: [feed, cardSlot], excluded: [findBar]))
        XCTAssertFalse(ThreadFeedTapRegions.accepts(location: CGPoint(x: 200, y: 80), areas: [feed, cardSlot], excluded: [findBar]),
                       "the find bar's field must keep its tap (relay step i)")
    }

    func testTheGapBetweenPendingCardsIsNotAFeedTapAndACardIsNot() {
        let approval = CGRect(x: 16, y: 150, width: 368, height: 140)
        let question = CGRect(x: 16, y: 302, width: 368, height: 180)
        XCTAssertFalse(ThreadFeedTapRegions.accepts(location: CGPoint(x: 200, y: 296), areas: [feed], excluded: [approval, question]),
                       "the card slot is not the feed: RN's card overlay is outside the feed's touch view (TDS:1441-1447, 1627-1631)")
        XCTAssertFalse(ThreadFeedTapRegions.accepts(location: CGPoint(x: 200, y: 200), areas: [feed, cardSlot], excluded: [approval, question]))
        XCTAssertFalse(ThreadFeedTapRegions.accepts(location: CGPoint(x: 200, y: 600), areas: [feed, cardSlot], excluded: []),
                       "outside both areas (the composer) is not a feed tap")
    }

    func testTheFloatingPiecesAndTheCardSlotAreMarked() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        func source(_ path: String) throws -> String { try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8) }
        let detail = try source("Sources/Features/Threads/Detail/ThreadDetailView.swift")
        XCTAssertGreaterThanOrEqual(detail.components(separatedBy: ".threadFeedTapExcluded()").count - 1, 2, "find bar and floating control")
        XCTAssertTrue(try source("Sources/Features/Threads/Detail/ComposerFloatingMenus.swift").contains(".threadFeedTapExcluded()"))
        XCTAssertEqual(try source("Sources/Features/Threads/Detail/ThreadPendingRequestsView.swift")
            .components(separatedBy: ".threadFeedTapExcluded()").count - 1, 5,
            "the usage limit, secret, handoff, approval and question cards")
        let regions = try source("Sources/Features/Threads/Detail/ThreadFeedTapRegions.swift")
        XCTAssertTrue(regions.contains("ThreadFeedTapRegionMarker"), "the markers report their frames to the recognizer")
    }
}
