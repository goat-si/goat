import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// #6702 fix round (coordinator, RN reading): while a user-input question is pending RN hides the composer slot
/// (`ThreadDetailScreen.tsx:944-947`, used at :1595, :1860, :1985); an approval alone keeps it ('Decline with a
/// message'). The card cap leaves room for a reserve above the card (the floating control, S6).
final class S8P11ComposerSlotTests: XCTestCase {
    private func message(_ id: String, approval: ThreadInlineApprovalCard? = nil, ask: ThreadAskRequestCard? = nil) -> ThreadMessageItem {
        ThreadMessageItem(id: id, role: .assistant, authorLabel: "GOAT", body: "Needs a decision.", timestampLabel: "9:41",
                          isStreaming: false, inlineApproval: approval, askRequest: ask)
    }

    func testAPendingQuestionHidesTheComposerAndAnApprovalAloneDoesNot() {
        let approval = ThreadInlineApprovalCard(decisionID: "a1", title: "Run a command", summary: "swift test", requiresBiometricApproval: false)
        let question = ThreadAskRequestCard(decisionID: "q1", question: "Pick one", options: ["A", "B"])
        let answered = ThreadAskRequestCard(decisionID: "q2", question: "Pick", options: ["A"], answeredText: "A")
        XCTAssertFalse(ThreadComposerSlot.isHidden(messages: []))
        XCTAssertFalse(ThreadComposerSlot.isHidden(messages: [message("m1", approval: approval)]), "approval alone keeps 'Decline with a message'")
        XCTAssertTrue(ThreadComposerSlot.isHidden(messages: [message("m2", ask: question)]))
        XCTAssertTrue(ThreadComposerSlot.isHidden(messages: [message("m1", approval: approval), message("m2", ask: question)]),
                      "both cards pending: the question hides the composer")
        XCTAssertFalse(ThreadComposerSlot.isHidden(messages: [message("m3", ask: answered)]), "an answered question does not")
    }

    func testTheThreadScreenDrawsTheComposerOnlyWhenTheSlotIsShown() throws {
        let source = try String(
            contentsOf: URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
                .deletingLastPathComponent().appendingPathComponent("Sources/Features/Thread/ThreadDetailView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(source.contains(".threadComposerSlotHidden(viewModel.isComposerSlotHidden)"))
    }

    func testTheCardCapLeavesTheReserveAboveTheCard() {
        // A 520 pt column with the composer hidden: RN gives 520 - 12 = 508; a 54 pt band above the card takes 54 more.
        XCTAssertEqual(ThreadPendingRequestsLayout.cap(available: 520, composerHeight: 0), 508)
        XCTAssertEqual(ThreadPendingRequestsLayout.cap(available: 520, composerHeight: 0, topReserve: 54), 454)
        // Never taller than the room left by the composer and the reserve, even under RN's 160 pt floor.
        XCTAssertEqual(ThreadPendingRequestsLayout.cap(available: 180, composerHeight: 60, topReserve: 54), 66)
    }
}
