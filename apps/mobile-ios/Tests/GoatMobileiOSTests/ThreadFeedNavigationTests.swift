import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// P4S5-01 / P4S5-02 (U3-22, U3-23): the diff stat and child-agent rows open their RN destinations through the
/// navigator, and have no tap at all when no screen can open them.
@MainActor
final class ThreadFeedNavigationTests: XCTestCase {
    private func navigator(registering names: [GoatRouteName]) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        for name in names { registry.register(name) { _ in Text(name.rawValue) } }
        return GoatNavigator(
            registry: registry,
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { _ in }
        )
    }

    private let thread = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-1")
    private let checkpoint = ThreadFeedCheckpoint(runID: "r1", fileCount: 1, additions: 6, deletions: 2)

    func testNoTapWhenNoScreenCanOpenTheDestination() {
        XCTAssertNil(ThreadFeedNavigation.openTurnDiff(caller: nil, navigator: nil, thread: thread))
        XCTAssertNil(ThreadFeedNavigation.openThread(caller: nil, navigator: nil, environmentID: "mac-studio"))
        let bare = navigator(registering: [])
        XCTAssertNil(ThreadFeedNavigation.openTurnDiff(caller: nil, navigator: bare, thread: thread))
        XCTAssertNil(ThreadFeedNavigation.openThread(caller: nil, navigator: bare, environmentID: "mac-studio"))
    }

    func testTheDiffStatPushesTheThreadReview() throws {
        let nav = navigator(registering: [.threadReview])
        let open = try XCTUnwrap(ThreadFeedNavigation.openTurnDiff(caller: nil, navigator: nav, thread: thread))
        open(checkpoint)
        XCTAssertEqual(nav.path.last, .threadReview(thread))
    }

    /// P5A1-02: each diff stat opens its own turn's review section (RN ThreadFeed.tsx:159-170).
    func testTheDiffStatSelectsItsTurnsReviewSection() throws {
        let nav = navigator(registering: [.threadReview])
        let open = try XCTUnwrap(ThreadFeedNavigation.openTurnDiff(caller: nil, navigator: nav, thread: thread))
        open(ThreadFeedCheckpoint(runID: "r3", fileCount: 1, additions: 1, deletions: 0, turnCount: 3))
        XCTAssertEqual(ThreadReviewSelection.shared.selectedSectionID(for: thread), "turn:3")
        open(ThreadFeedCheckpoint(runID: "r7", fileCount: 2, additions: 4, deletions: 1, turnCount: 7))
        XCTAssertEqual(ThreadReviewSelection.shared.selectedSectionID(for: thread), "turn:7")
        XCTAssertEqual(nav.path.last, .threadReview(thread))
        // A checkpoint without its turn count opens its run's section, not turn 7.
        open(ThreadFeedCheckpoint(runID: "r8", fileCount: 1, additions: 1, deletions: 0))
        XCTAssertEqual(ThreadReviewSelection.shared.selectedSectionID(for: thread), "run:r8")
        // With no run either, the review opens at its default.
        open(ThreadFeedCheckpoint(runID: "", fileCount: 1, additions: 1, deletions: 0))
        XCTAssertNil(ThreadReviewSelection.shared.selectedSectionID(for: thread))
    }

    func testAChildAgentOpensItsThread() throws {
        let nav = navigator(registering: [.thread])
        let open = try XCTUnwrap(ThreadFeedNavigation.openThread(caller: nil, navigator: nav, environmentID: "mac-studio"))
        open("thr-child")
        XCTAssertEqual(nav.path.last, .thread(.existing(GoatThreadRef(environmentId: "mac-studio", threadId: "thr-child"))))
    }

    func testTheCallersClosureWins() throws {
        final class Opened: @unchecked Sendable { var ids: [String] = [] }
        let opened = Opened()
        let open = try XCTUnwrap(ThreadFeedNavigation.openThread(caller: { opened.ids.append($0) }, navigator: nil, environmentID: ""))
        open("thr-2")
        XCTAssertEqual(opened.ids, ["thr-2"])
    }
}
