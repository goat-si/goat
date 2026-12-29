import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Pass 11 P11T-04 (P9O2-09): a feed tap closes the keyboard even over the feed's selectable text views (which keep
/// SwiftUI's tap from firing), and the question card's custom answer gives up focus with it
/// (RN ThreadDetailScreen.tsx:1393-1425, PendingUserInputBody.tsx:100-140).
final class S8P11KeyboardDismissTests: XCTestCase {
    func testTheFeedTapIsAUIKitRecognizerThatDoesNotCancelTouches() throws {
        let recognizer = try ComposerSourceScan.threadDetailFile("ThreadFeedTapRecognizer.swift")
        XCTAssertTrue(recognizer.contains("cancelsTouchesInView = false"))
    }

    func testTheCustomAnswerLetsGoOfFocusOnADismissRequest() throws {
        let card = try ComposerSourceScan.threadDetailFile("ThreadPendingQuestionCard.swift")
        XCTAssertTrue(card.contains(".focused($focusedQuestionID"))
        XCTAssertTrue(card.contains("onChange(of: dismissRequests)"))
    }
}
