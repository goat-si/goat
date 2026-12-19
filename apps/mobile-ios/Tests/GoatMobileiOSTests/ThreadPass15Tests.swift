import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// iOS parity pass 15: P15C-11 (Open PR falls back to the URL when the in-app route refuses it) and P15B-01's Agents
/// sheet row (a child that is the thread below goes back instead of pushing a duplicate).
@MainActor
final class ThreadPass15Tests: XCTestCase {
    /// RN's openPullRequest falls back to the URL when native routing cannot open it (useOpenPullRequest.ts:23-36).
    func testOpenPRFallsBackToTheURLWhenTheInAppRouteRefusesIt() {
        var external: [URL] = []
        let open = ThreadGitProgressPresentation.opener(inApp: { _ in false }, external: { external.append($0) })
        XCTAssertTrue(open("https://git.example.com/goat/pull/12"))
        XCTAssertEqual(external, [URL(string: "https://git.example.com/goat/pull/12")!])
    }

    /// RN ThreadAgentsSheet.tsx:87-103 opens the child through the linked-thread step (#6721): the thread just below
    /// is reached by going back.
    func testAnAgentChildThatIsThePageBelowIsReachedByGoingBack() {
        let registry = GoatDestinationRegistry()
        registry.register(.thread) { _ in Text("thread") }
        registry.register(.threadAgents) { _ in Text("agents") }
        let nav = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        let parent = GoatThreadRef(environmentId: "mac-studio", threadId: "parent")
        let child = GoatThreadRef(environmentId: "mac-studio", threadId: "child")
        nav.navigate(.thread(.existing(parent)))
        nav.navigate(.thread(.existing(child)))
        nav.navigate(.threadAgents(child))
        XCTAssertTrue(ThreadAgentsNavigation.open(AgentOpenTarget(environmentID: "mac-studio", threadID: "parent"), navigator: nav))
        XCTAssertEqual(nav.path, [.thread(.existing(parent))])
        XCTAssertTrue(nav.presentations.isEmpty)
    }
}
