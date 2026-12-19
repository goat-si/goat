import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The Inbox tab opens its RN destinations through the app navigator once their screens are registered.
@MainActor
final class InboxTabNavigationTests: XCTestCase {
    private func workspace(registering names: [GoatRouteName]) -> WorkspaceViewModel {
        let registry = GoatDestinationRegistry()
        for name in names {
            registry.register(name) { _ in Text(name.rawValue) }
        }
        let navigator = GoatNavigator(registry: registry, effects: .none, onUnregisteredRoute: { _ in
            XCTFail("Inbox must not ask the navigator for an unregistered route")
        })
        return WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
    }

    /// U1-31 / InboxTabScreen.tsx:384-387: the clock pushes Decision inbox as a card over the tab.
    func testClockPushesDecisionInboxWhenRegistered() throws {
        let workspace = workspace(registering: [.settingsDecisionInbox])
        InboxRoutes.workspaceDefault(workspace).openDecisionInbox?()
        XCTAssertEqual(workspace.navigator.path, [try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsDecisionInbox))])
        XCTAssertFalse(workspace.navigator.isSettingsOpen, "RN navigates to the page, it does not open the Settings tab")
    }

    func testClockIsInertUntilDecisionInboxIsRegistered() {
        let workspace = workspace(registering: [])
        InboxRoutes.workspaceDefault(workspace).openDecisionInbox?()
        XCTAssertTrue(workspace.navigator.path.isEmpty)
    }

    /// InboxTabScreen.tsx:917: with no machine the pill opens Add Environment under Settings.
    func testAddEnvironmentOpensSettingsPageWhenRegistered() throws {
        let workspace = workspace(registering: [.settingsEnvironmentNew])
        InboxRoutes.workspaceDefault(workspace).openAddEnvironment?()
        XCTAssertTrue(workspace.navigator.isSettingsOpen)
        XCTAssertEqual(workspace.navigator.path, [try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironmentNew))])
    }

    /// Rule: an unregistered destination is never replaced by another screen. Add Environment does not open the
    /// pairing sheet, and the empty machine pill reports it unavailable so it can be disabled.
    func testUnregisteredAddEnvironmentOpensNothingElse() {
        let workspace = workspace(registering: [])
        let routes = InboxRoutes.workspaceDefault(workspace)
        XCTAssertFalse(routes.addEnvironmentAvailable())
        routes.openAddEnvironment?()
        XCTAssertNil(workspace.activePairingViewModel)
        XCTAssertTrue(workspace.navigator.path.isEmpty)
    }

    /// The empty pill is hidden, not disabled, while Add Environment is unregistered; Pair machine on Decision inbox
    /// is hidden the same way.
    func testUnavailableAddEnvironmentControlsAreHidden() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let tab = try String(contentsOf: root.appendingPathComponent("Sources/Features/Inbox/InboxTabView.swift"), encoding: .utf8)
        XCTAssertTrue(tab.contains("if !(machines.isEmpty && !routes.addEnvironmentAvailable()) {"))
        XCTAssertFalse(tab.contains(".disabled(machines.isEmpty"))
        let history = try String(
            contentsOf: root.appendingPathComponent("Sources/Features/ReviewAndDecisions/DecisionHistoryScreenView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(history.contains("if let onPairMachine {"))
    }
}
