import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// P4S4-04: Scan QR code and Manage machines lead only to their RN Settings pages and are hidden until those
/// pages are registered; nothing else opens in their place (BotsTabScreen.tsx:444,875-949).
@MainActor
final class BotsSettingsDestinationTests: XCTestCase {
    private func workspace(registering names: [GoatRouteName]) -> WorkspaceViewModel {
        let registry = GoatDestinationRegistry()
        for name in names { registry.register(name) { _ in Text(name.rawValue) } }
        let navigator = GoatNavigator(registry: registry, effects: .none, onUnregisteredRoute: { route in
            XCTFail("Unregistered route \(route.name.rawValue)")
        })
        return WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
    }

    func testUnregisteredDestinationsOpenNothingElse() {
        let workspace = workspace(registering: [])
        let routes = BotsTabRoutes.attached(to: workspace)
        XCTAssertFalse(routes.addEnvironmentAvailable())
        XCTAssertFalse(routes.machinesSettingsAvailable())
        routes.openAddEnvironment()
        routes.openMachinesSettings?()
        XCTAssertNil(workspace.activePairingViewModel, "No pairing sheet stands in for Add Environment")
        XCTAssertFalse(workspace.isMachinePickerPresented, "No machine list stands in for Machines settings")
        XCTAssertTrue(workspace.navigator.path.isEmpty)
    }

    func testRegisteredDestinationsOpenTheirSettingsPages() throws {
        let workspace = workspace(registering: [.settingsEnvironmentNew, .settingsEnvironments])
        let routes = BotsTabRoutes.attached(to: workspace)
        XCTAssertTrue(routes.addEnvironmentAvailable())
        XCTAssertTrue(routes.machinesSettingsAvailable())
        routes.openAddEnvironment()
        XCTAssertEqual(workspace.navigator.path, [try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironmentNew))])
        routes.openMachinesSettings?()
        XCTAssertEqual(workspace.navigator.path, [try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironments))])
    }

    /// The tab hides the controls (source guard on the wiring: the cards take an optional action).
    func testTabHidesControlsWhoseDestinationIsMissing() throws {
        let file = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Bots/Tab/BotsTabView.swift")
        let source = try String(contentsOf: file, encoding: .utf8)
        XCTAssertTrue(source.contains("onScan: routes.addEnvironmentAvailable() ?"))
        XCTAssertTrue(source.contains("!routes.machinesSettingsAvailable() { return nil }"))
        XCTAssertFalse(source.contains("presentPairing"))
    }
}
