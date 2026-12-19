import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The Bots tab opens its RN destinations through the app navigator once their screens are registered.
@MainActor
final class BotsTabNavigationTests: XCTestCase {
    private func workspace(registering names: [GoatRouteName]) -> (WorkspaceViewModel, [GoatRouteName]) {
        let registry = GoatDestinationRegistry()
        for name in names {
            registry.register(name) { _ in Text(name.rawValue) }
        }
        var refused: [GoatRouteName] = []
        let navigator = GoatNavigator(
            registry: registry,
            effects: .none,
            onUnregisteredRoute: { refused.append($0.name) }
        )
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        return (workspace, refused)
    }

    /// BotsTabScreen.tsx:500-510: a member tap selects GoatBot with its bot id.
    func testBotTapOpensGoatBotWhenRegistered() {
        let (workspace, _) = workspace(registering: [.goatBot])
        let routes = BotsTabRoutes.attached(to: workspace)
        routes.openGoatBot("bot-reviewer")
        XCTAssertEqual(workspace.navigator.path.last, .goatBot(botId: "bot-reviewer"))
    }

    /// Before the GoatBot screen lands, a tap does nothing and never reaches the navigator's refusal path.
    func testBotTapIsInertUntilGoatBotIsRegistered() {
        let (workspace, refused) = workspace(registering: [])
        BotsTabRoutes.attached(to: workspace).openGoatBot(nil)
        XCTAssertTrue(workspace.navigator.path.isEmpty)
        XCTAssertTrue(refused.isEmpty)
    }

    /// BotsTabScreen.tsx:640,771,939: Add Environment opens under Settings once registered.
    func testAddEnvironmentOpensSettingsPageWhenRegistered() throws {
        let (workspace, _) = workspace(registering: [.settingsEnvironmentNew])
        BotsTabRoutes.attached(to: workspace).openAddEnvironment()
        XCTAssertTrue(workspace.navigator.isSettingsOpen)
        XCTAssertEqual(workspace.navigator.path, [try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironmentNew))])
    }

    /// BotsTabScreen.tsx:444: Manage machines opens SettingsEnvironments once registered.
    func testManageMachinesOpensEnvironmentsWhenRegistered() throws {
        let (workspace, _) = workspace(registering: [.settingsEnvironments])
        BotsTabRoutes.attached(to: workspace).openMachinesSettings?()
        XCTAssertEqual(workspace.navigator.path, [try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironments))])
    }
}
