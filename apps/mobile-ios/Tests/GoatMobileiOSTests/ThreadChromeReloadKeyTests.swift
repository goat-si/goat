import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The header reloads the thread chrome after a Git action from the header or a Git sheet (#6716's status revision),
/// read under the key those actions record (P13G-03), so the quick action is not left stale.
@MainActor
final class ThreadChromeReloadKeyTests: XCTestCase {
    func testAGitStatusChangeUnderTheRouteRefChangesTheChromeLoadKey() {
        let routeRef = GoatThreadRef(environmentId: "", threadId: "thr-1")
        let registry = GoatDestinationRegistry()
        registry.register(.gitOverview) { _ in Text("git") }
        let destinations = ThreadChromeDestinations.routed(
            through: GoatNavigator(registry: registry, onUnregisteredRoute: { _ in }), thread: routeRef,
            client: PreviewGoatCoreClient()
        )
        let store = ThreadGitActionFeedbackStore()
        let thread = destinations.gitFeedbackThread(resolvedMachineID: "mac-studio", threadID: "thr-1")
        let before = ThreadChromeReloadKey(threadID: "thr-1", thread: thread, store: store)
        store.recordStatusChange(for: routeRef)
        let after = ThreadChromeReloadKey(threadID: "thr-1", thread: thread, store: store)
        XCTAssertNotEqual(before, after)
        XCTAssertEqual(after, ThreadChromeReloadKey(threadID: "thr-1", thread: thread, store: store), "stable without a change")
    }
}
