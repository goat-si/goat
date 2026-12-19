import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// RN GoatBotMessageActions (GoatBotMessageActions.tsx:77-81): a bubble's long-press menu is Copy, Select text, Share
/// in that order, and Select text opens the whole message in its own sheet (:150-200).
@MainActor
final class GoatBotMessageActionsTests: XCTestCase {
    func testMenuIsCopySelectTextShareInRNOrder() {
        XCTAssertEqual(GoatBotMessageAction.allCases.map(\.title), ["Copy", "Select text", "Share"])
        XCTAssertEqual(GoatBotMessageAction.allCases.map(\.systemImage), ["doc.on.doc", "character.cursor.ibeam", "square.and.arrow.up"])
    }

    func testSelectTextOpensTheWholeMessageAndDoneCloses() {
        let state = GoatBotSelectTextState()
        XCTAssertNil(state.text)
        state.perform(.selectText, text: "First line\nSecond line")
        XCTAssertEqual(state.text, "First line\nSecond line")
        state.close()
        XCTAssertNil(state.text)
    }

    /// Share from the menu is the system share; VoiceOver's Share action (RN accessibilityActions, :82-90) opens the
    /// same share sheet for the whole message. Copy opens nothing.
    func testCopyAndShareLeaveTheSelectSheetClosed() {
        let state = GoatBotSelectTextState()
        state.perform(.copy, text: "Hello")
        XCTAssertNil(state.text)
        XCTAssertNil(state.shareText)
        state.perform(.share, text: "Hello")
        XCTAssertNil(state.text)
        XCTAssertEqual(state.shareText, "Hello")
        state.closeShare()
        XCTAssertNil(state.shareText)
    }
}
