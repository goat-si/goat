import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// P13G-03: the Git toast reads the progress store under the key the Git actions record under. A thread opened
/// without a machine id (a Threads row before the snapshot, or a link) records under the route's ref with an empty
/// environment, while the screen resolves the machine for itself.
@MainActor
final class ThreadGitFeedbackKeyTests: XCTestCase {
    private func navigator() -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        registry.register(.gitOverview) { _ in Text("git") }
        return GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
    }

    func testTheToastReadsWhereTheRoutesGitActionsRecord() {
        let routeRef = GoatThreadRef(environmentId: "", threadId: "thr-1")
        let destinations = ThreadChromeDestinations.routed(
            through: navigator(), thread: routeRef, client: PreviewGoatCoreClient()
        )
        XCTAssertEqual(destinations.gitFeedbackThread(resolvedMachineID: "mac-studio", threadID: "thr-1"), routeRef)
    }

    func testWithoutRoutedGitActionsTheResolvedMachineIsTheKey() {
        XCTAssertEqual(
            ThreadChromeDestinations.none.gitFeedbackThread(resolvedMachineID: "mac-studio", threadID: "thr-1"),
            GoatThreadRef(environmentId: "mac-studio", threadId: "thr-1")
        )
    }

    func testAToastRecordedUnderTheRouteRefShowsOnTheScreen() {
        let routeRef = GoatThreadRef(environmentId: "", threadId: "thr-1")
        let store = ThreadGitActionFeedbackStore()
        _ = store.beginRunning(label: "Pulling latest changes", for: routeRef)
        let destinations = ThreadChromeDestinations.routed(
            through: navigator(), thread: routeRef, client: PreviewGoatCoreClient()
        )
        let key = destinations.gitFeedbackThread(resolvedMachineID: "mac-studio", threadID: "thr-1")
        XCTAssertTrue(store.isRunning(for: key))
    }
}
