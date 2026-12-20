import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// P4S4-03: the app registers GoatBot, so every bot tap reaches it (BotsTabScreen.tsx:495-510).
@MainActor
final class GoatBotRouteRegistrationTests: XCTestCase {
    private func appWorkspace(client: any GoatCoreClientProtocol = PreviewGoatCoreClient()) -> WorkspaceViewModel {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { route in
            XCTFail("Unregistered route \(route.name.rawValue)")
        })
        let workspace = WorkspaceViewModel(client: client, identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        return workspace
    }

    func testAppRegistersGoatBotAndBotTapsReachIt() {
        let workspace = appWorkspace()
        XCTAssertTrue(workspace.navigator.canOpen(.goatBot))
        let routes = BotsTabRoutes.attached(to: workspace)
        routes.openGoatBot("bot-reviewer")
        XCTAssertEqual(workspace.navigator.path.last, .goatBot(botId: "bot-reviewer"))
        routes.openGoatBot(nil)
        XCTAssertEqual(workspace.navigator.path.last, .goatBot(botId: nil))
        XCTAssertNotNil(workspace.navigator.registry.view(for: .goatBot(botId: nil)))
    }

    /// The preview client gets the preview bot service; any other client gets the shipping one, which fails closed.
    func testServiceFollowsTheWorkspaceClient() async {
        XCTAssertTrue(GoatBotRouteScreen.service(for: PreviewGoatCoreClient()) is PreviewGoatBotFullService)
        let shipping = GoatBotRouteScreen.service(for: UnconfiguredGoatCoreClient())
        XCTAssertTrue(shipping is ClientGoatBotFullService)
        do {
            _ = try await shipping.listBots()
            XCTFail("The shipping service has no host call yet and must fail closed")
        } catch {
            XCTAssertEqual(error as? GoatCoreError, .coreBindingNotAttached(operation: "listBots"))
        }
    }

    /// No substitute destination remains: the conversation fallback is gone from the Bots sources.
    func testNoConversationFallbackRemains() throws {
        let bots = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Bots/Tab", isDirectory: true)
        let files = try FileManager.default.contentsOfDirectory(at: bots, includingPropertiesForKeys: nil)
        let source = try files.filter { $0.pathExtension == "swift" }
            .map { try String(contentsOf: $0, encoding: .utf8) }.joined()
        XCTAssertFalse(source.contains("BotTapTarget"))
        XCTAssertFalse(source.contains("case conversation"))
    }
}
