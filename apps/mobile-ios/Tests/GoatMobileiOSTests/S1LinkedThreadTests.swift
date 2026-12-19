import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// A thread linked from inside a thread (side chat, a parent, a thread chip): RN `linkedThreadStep`
/// (`lib/android-workspace-navigation.ts:24-57`, `useOpenLinkedThread.ts:20-34`) stays on the thread when it is already
/// open, goes back when it is the page right below, and pushes it otherwise, so Back returns to the thread the link was in.
@MainActor
final class S1LinkedThreadTests: XCTestCase {
    private let main = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-main")
    private let side = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-side")

    private func navigator() -> GoatNavigator {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(), effects: .none,
            onUnregisteredRoute: { XCTFail("Unregistered route \($0.name.rawValue)") }
        )
        navigator.registry.register(.thread) { _ in Text("Thread") }
        return navigator
    }

    func testALinkToTheThreadBelowGoesBack() {
        let navigator = navigator()
        navigator.path = [.thread(.existing(main)), .thread(.existing(side))]
        navigator.openLinkedThread(main)
        XCTAssertEqual(navigator.path, [.thread(.existing(main))], "Back to the main thread, not a third card")
    }

    /// P15B-01: the feed's goat-thread links and child-agent rows open threads by the same rule
    /// (`ThreadFeedNavigation.openThread`, RN `useOpenLinkedThread.ts:20-34`): from child B, a link back to A pops.
    func testAFeedLinkToTheThreadBelowGoesBack() throws {
        let navigator = navigator()
        navigator.path = [.thread(.existing(main)), .thread(.existing(side))]
        let open = try XCTUnwrap(ThreadFeedNavigation.openThread(caller: nil, navigator: navigator, environmentID: "mac-studio"))
        open("thr-main")
        XCTAssertEqual(navigator.path, [.thread(.existing(main))], "the stack is [A], not [A, B, A]")
        open("thr-side")
        XCTAssertEqual(navigator.path, [.thread(.existing(main)), .thread(.existing(side))], "a thread not below is pushed")
    }

    func testALinkToTheOpenThreadStays() {
        let navigator = navigator()
        navigator.path = [.thread(.existing(main))]
        navigator.openLinkedThread(main)
        XCTAssertEqual(navigator.path, [.thread(.existing(main))])
    }

    func testAnyOtherLinkPushes() {
        let navigator = navigator()
        navigator.path = [.thread(.existing(main))]
        navigator.openLinkedThread(side)
        XCTAssertEqual(navigator.path, [.thread(.existing(main)), .thread(.existing(side))])
        let other = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-other")
        navigator.openLinkedThread(other)
        XCTAssertEqual(navigator.path.last, .thread(.existing(other)))
        XCTAssertEqual(navigator.path.count, 3)
    }
}
