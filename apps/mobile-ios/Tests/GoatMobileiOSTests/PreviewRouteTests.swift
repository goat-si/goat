import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Route checks that used to run only when exporting screenshots.
@MainActor
final class PreviewRouteTests: XCTestCase {
    func testPairingFromBotsOpensSettings() async throws {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let suite = "PreviewRouteTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(
            client: TestGoatCoreClient(snapshot: TestGoatCoreClient.sampleSnapshot), identity: .preview, navigator: navigator,
            fleetUI: FleetUIStore(defaults: defaults)
        )
        await workspace.refresh()
        for item in AccountMenuItem.allCases {
            navigator.registry.register(item.routeName) { _ in EmptyView() }
        }
        for name: GoatRouteName in [.goatBot, .newTaskProject, .settings] {
            navigator.registry.register(name) { _ in EmptyView() }
        }
        GoatAppDestinations.registerAddEnvironment(into: navigator.registry, workspace: workspace)
        XCTAssertEqual(WorkspaceTab.allCases.count, 4)
        workspace.selectedTab = .bots
        workspace.presentPairing()
        XCTAssertTrue(navigator.isSettingsOpen)
        XCTAssertEqual(navigator.path.map(\.name), [.settingsEnvironmentNew])
    }

    func testUnattachedInboxWorkspaceFailsToLoad() async {
        let workspace = WorkspaceViewModel(client: UnconfiguredGoatCoreClient(), identity: .preview)
        await workspace.refresh()
        guard case .failed = workspace.loadState else { return XCTFail("The unattached client must fail the workspace load") }
    }

    func testPreviewTerminalLoadsExistingSession() async {
        let model = TerminalViewModel(
            threadID: "preview", client: PreviewGoatCoreClient(),
            environmentID: "preview", target: .existing(terminalId: "preview-terminal")
        )
        await model.loadRoute()
        XCTAssertNotNil(model.activeSession)
    }
}
