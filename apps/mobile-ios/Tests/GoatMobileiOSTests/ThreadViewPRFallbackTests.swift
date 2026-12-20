import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// P17B-08: View PR from the thread header falls back to the browser as RN does. RN's `useOpenPullRequest` opens the
/// in-app PullRequest screen when it has a native destination, and otherwise the URL outside the app
/// (`useOpenPullRequest.ts:31-36`); only a URL that cannot be opened shows "Unable to open"
/// (`ThreadGitControls.tsx:248-252`).
@MainActor
final class ThreadViewPRFallbackTests: XCTestCase {
    private let ref = GoatThreadRef(environmentId: "mac-1", threadId: "t1")

    private func pullRequestNavigator(client: PreviewGoatCoreClient) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        let coordinator = PullRequestCoordinatorStore(
            client: client,
            preferences: PullRequestPreferencesStore(
                storage: MemoryPullRequestStorage(),
                settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
            )
        )
        PullRequestsDestinations.register(into: registry, coordinator: coordinator)
        return GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
    }

    func testWithoutTheThreadsProjectViewPROpensTheURLOutsideTheApp() throws {
        let client = PreviewGoatCoreClient()
        let nav = pullRequestNavigator(client: client)
        var opened: [URL] = []
        let destinations = ThreadChromeDestinations.routed(through: nav, thread: ref, client: client)
            .resolved(projectId: nil, openExternalURL: { opened.append($0) })

        XCTAssertTrue(destinations.available.contains(.openChangeRequest), "RN shows View PR without a project id")
        XCTAssertNil(destinations.perform(.openChangeRequest(url: "https://github.com/goat-si/goat/pull/77")))
        XCTAssertEqual(opened, [URL(string: "https://github.com/goat-si/goat/pull/77")!])
        XCTAssertTrue(nav.path.isEmpty, "No in-app route without the project")
    }

    func testAnUnsupportedForgeOpensOutsideTheAppAndAKnownOneStaysInTheApp() throws {
        let client = PreviewGoatCoreClient()
        let nav = pullRequestNavigator(client: client)
        var opened: [URL] = []
        let destinations = ThreadChromeDestinations.routed(through: nav, thread: ref, client: client)
            .resolved(projectId: "proj-goat", openExternalURL: { opened.append($0) })

        let forge = "https://forge.example.com/goat/pulls/12"
        XCTAssertNil(destinations.perform(.openChangeRequest(url: forge)))
        XCTAssertEqual(opened, [URL(string: forge)!], "An unparseable PR host opens in the browser")

        XCTAssertNil(destinations.perform(.openChangeRequest(url: "https://github.com/goat-si/goat/pull/77")))
        XCTAssertEqual(opened.count, 1, "A GitHub PR in the thread's project opens the in-app screen")
        XCTAssertEqual(nav.path.count, 1)
    }

    func testWithoutThePullRequestScreenViewPRStillOpensTheURL() throws {
        let client = PreviewGoatCoreClient()
        let nav = GoatNavigator(registry: GoatDestinationRegistry(), onUnregisteredRoute: { _ in })
        var opened: [URL] = []
        let destinations = ThreadChromeDestinations.routed(through: nav, thread: ref, client: client)
            .resolved(projectId: "proj-goat", openExternalURL: { opened.append($0) })

        XCTAssertNil(destinations.perform(.openChangeRequest(url: "https://github.com/goat-si/goat/pull/77")))
        XCTAssertEqual(opened.count, 1)
    }

    func testARefusedURLShowsRNsUnableToOpenAlert() throws {
        let client = PreviewGoatCoreClient()
        var opened: [URL] = []
        let destinations = ThreadChromeDestinations.routed(through: pullRequestNavigator(client: client), thread: ref, client: client)
            .resolved(projectId: nil, openExternalURL: { opened.append($0) })

        let alert = destinations.perform(.openChangeRequest(url: "javascript:alert(1)"), terms: .pullRequest)
        XCTAssertEqual(alert, .unableToOpenChangeRequest(.pullRequest))
        XCTAssertTrue(opened.isEmpty)
    }
}
