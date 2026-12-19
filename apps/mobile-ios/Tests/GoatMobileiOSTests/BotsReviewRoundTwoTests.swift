import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Review round 2 fixes for the Bots tab.
@MainActor
final class BotsReviewRoundTwoTests: XCTestCase {
    /// A late create answer opens nothing once the person has moved on: a tab switch leaves the Bots tab mounted
    /// but changes where they are (RN whereNow, BotsTabScreen.tsx:653-667).
    func testScreenLocationChangesWhenThePersonMovesOn() {
        let registry = GoatDestinationRegistry()
        registry.register(.thread) { _ in Text("Thread") }
        let navigator = GoatNavigator(registry: registry, effects: .none, onUnregisteredRoute: { _ in })
        let tapped = BotsScreenLocation(navigator)
        XCTAssertEqual(BotsScreenLocation(navigator), tapped)
        navigator.selectTab(.threads)
        XCTAssertNotEqual(BotsScreenLocation(navigator), tapped)
        navigator.selectTab(.bots)
        XCTAssertEqual(BotsScreenLocation(navigator), tapped)
        navigator.navigate(.thread(.existing(GoatThreadRef(environmentId: "m", threadId: "t"))))
        XCTAssertNotEqual(BotsScreenLocation(navigator), tapped)
    }
}
