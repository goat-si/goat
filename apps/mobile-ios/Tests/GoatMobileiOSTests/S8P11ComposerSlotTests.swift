import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The question card takes its own input. A pending approval also needs its feedback composer.
final class S8P11ComposerSlotTests: XCTestCase {
    private func message(_ id: String, approval: ThreadInlineApprovalCard? = nil, ask: ThreadAskRequestCard? = nil) -> ThreadMessageItem {
        ThreadMessageItem(id: id, role: .assistant, authorLabel: "GOAT", body: "Needs a decision.", timestampLabel: "9:41",
                          isStreaming: false, inlineApproval: approval, askRequest: ask)
    }

    func testOnlyAQuestionWithoutAnApprovalHidesTheComposer() {
        let approval = ThreadInlineApprovalCard(decisionID: "a1", title: "Run a command", summary: "swift test", requiresBiometricApproval: false)
        let question = ThreadAskRequestCard(decisionID: "q1", question: "Pick one", options: ["A", "B"])
        let answered = ThreadAskRequestCard(decisionID: "q2", question: "Pick", options: ["A"], answeredText: "A")
        XCTAssertFalse(ThreadComposerSlot.isHidden(messages: []))
        XCTAssertFalse(ThreadComposerSlot.isHidden(messages: [message("m1", approval: approval)]), "approval alone keeps 'Decline with a message'")
        XCTAssertTrue(ThreadComposerSlot.isHidden(messages: [message("m2", ask: question)]))
        XCTAssertFalse(ThreadComposerSlot.isHidden(messages: [message("m1", approval: approval), message("m2", ask: question)]),
                       "the composer remains available for approval feedback when both cards are pending")
        XCTAssertFalse(ThreadComposerSlot.isHidden(messages: [message("m3", ask: answered)]), "an answered question does not")
    }

    @MainActor
    func testFindHidesTheComposerUntilAQuoteNeedsIt() {
        let thread = ThreadDetailViewModel(threadID: "t1", client: UnconfiguredGoatCoreClient())
        thread.draftText = "half a sentence"
        thread.isFindOpen = true
        XCTAssertTrue(thread.isComposerSlotHidden)
        thread.requestComposerFocus()
        XCTAssertFalse(thread.isComposerSlotHidden)
        XCTAssertNotNil(thread.composerFocusRequest)
        XCTAssertEqual(thread.draftText, "half a sentence")
    }

    func testTheThreadScreenDrawsTheComposerOnlyWhenTheSlotIsShown() throws {
        let source = try ComposerSourceScan.threadDetailFile("ThreadDetailView.swift")
        XCTAssertTrue(source.contains(".threadComposerSlotHidden(viewModel.isComposerSlotHidden)"))
        XCTAssertTrue(source.contains("ThreadPendingRequestsLayout.hasSimultaneousCards(messages: viewModel.messages)"))
        XCTAssertTrue(source.contains("ThreadPendingRequestsLayout.effectiveMaxHeight("))
    }

    func testSimultaneousCardsUseCombinedCapWhileSingleCardsKeepFullCap() {
        let approval = ThreadInlineApprovalCard(decisionID: "a1", title: "Run a command", summary: "swift test", requiresBiometricApproval: false)
        let resolvedApproval = ThreadInlineApprovalCard(decisionID: "a1", title: "Run a command", summary: "swift test", requiresBiometricApproval: false, resolutionLabel: "Approved")
        let question = ThreadAskRequestCard(decisionID: "q1", question: "Pick one", options: ["A", "B"])
        let answered = ThreadAskRequestCard(decisionID: "q1", question: "Pick one", options: ["A", "B"], answeredText: "A")

        XCTAssertFalse(ThreadPendingRequestsLayout.hasSimultaneousCards(messages: []))
        XCTAssertFalse(ThreadPendingRequestsLayout.hasSimultaneousCards(messages: [message("m1", approval: approval)]))
        XCTAssertFalse(ThreadPendingRequestsLayout.hasSimultaneousCards(messages: [message("m2", ask: question)]))
        XCTAssertTrue(ThreadPendingRequestsLayout.hasSimultaneousCards(messages: [message("m1", approval: approval), message("m2", ask: question)]))
        XCTAssertFalse(ThreadPendingRequestsLayout.hasSimultaneousCards(messages: [message("m1", approval: resolvedApproval), message("m2", ask: question)]))
        XCTAssertFalse(ThreadPendingRequestsLayout.hasSimultaneousCards(messages: [message("m1", approval: approval), message("m2", ask: answered)]))

        XCTAssertEqual(ThreadPendingRequestsLayout.effectiveMaxHeight(hasSimultaneousCards: false), 560)
        XCTAssertEqual(ThreadPendingRequestsLayout.effectiveMaxHeight(hasSimultaneousCards: true), 330)
        // iPhone 17e safe height (710 - 1 top barrier = 709) with 74pt composer: combined caps at 330pt (leaving ~305pt feed),
        // while a single card still gets the full 560pt cap.
        XCTAssertEqual(
            ThreadPendingRequestsLayout.cap(available: 709, composerHeight: 74, maxHeight: ThreadPendingRequestsLayout.combinedMaxHeight),
            330
        )
        XCTAssertEqual(
            ThreadPendingRequestsLayout.cap(available: 709, composerHeight: 74, maxHeight: ThreadPendingRequestsLayout.maxHeight),
            560
        )
        // A tight keyboard screen still never overflows above the composer, top reserve, or 12pt vertical gap:
        // 360 - 54 - 74 - 12 = 220.
        XCTAssertEqual(
            ThreadPendingRequestsLayout.cap(available: 360, composerHeight: 74, topReserve: 54, maxHeight: ThreadPendingRequestsLayout.combinedMaxHeight),
            220
        )
    }

    func testTheCardCapLeavesTheReserveAboveTheCard() {
        // A 520 pt column with the composer hidden: RN gives 520 - 12 = 508; a 54 pt band above the card takes 54 more.
        XCTAssertEqual(ThreadPendingRequestsLayout.cap(available: 520, composerHeight: 0), 508)
        XCTAssertEqual(ThreadPendingRequestsLayout.cap(available: 520, composerHeight: 0, topReserve: 54), 454)
        // Never taller than the room left by the composer and the reserve, even under RN's 160 pt floor.
        XCTAssertEqual(ThreadPendingRequestsLayout.cap(available: 180, composerHeight: 60, topReserve: 54), 66)
    }
}
