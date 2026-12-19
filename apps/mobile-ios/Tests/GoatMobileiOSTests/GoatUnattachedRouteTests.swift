import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// P5A2-01 / P5A2-02: on a client without the screen's calls (the app's default client until the live client lands),
/// GoatBot and the Decision inbox show the not-attached state with no Retry, never a raw bridge error.
@MainActor
final class GoatUnattachedRouteTests: XCTestCase {
    func testGoatBotIsAttachedOnlyWithBotCalls() {
        XCTAssertFalse(GoatBotRouteScreen.isAttached(UnconfiguredGoatCoreClient()))
        XCTAssertTrue(GoatBotRouteScreen.isAttached(PreviewGoatCoreClient()))
    }

    func testDecisionInboxIsAttachedOnlyWithDecisionCalls() {
        XCTAssertFalse(DecisionInboxRouteScreen.isAttached(UnconfiguredGoatCoreClient()))
        XCTAssertTrue(DecisionInboxRouteScreen.isAttached(PreviewGoatCoreClient()))
        // TestGoatCoreClient provides the decision list call (DecisionInboxRouteRegistrationTests).
        XCTAssertTrue(DecisionInboxRouteScreen.isAttached(TestGoatCoreClient()))
    }

    /// Unattached wins over the workspace state: the default client also fails the workspace load, and that failure
    /// must not surface as "Decisions unavailable" with Retry.
    func testUnattachedDecisionInboxIgnoresTheWorkspaceState() {
        for state in [WorkspaceLoadState.idle, .loading, .failed("bridge")] {
            XCTAssertEqual(DecisionInboxRouteScreen.content(for: state, attached: false), .unattached)
        }
        XCTAssertEqual(DecisionInboxRouteScreen.content(for: .failed("Host unreachable"), attached: true), .failed("Host unreachable"))
    }

    func testUnattachedCopyHasNoRetryAndNoBridgeText() {
        for state in [GoatUnattachedState.goatBot, .decisionInbox] {
            XCTAssertFalse(state.message.contains("UniFFI"))
            XCTAssertFalse(state.message.contains("bridge"))
            XCTAssertFalse(state.title.isEmpty)
        }
    }
}
