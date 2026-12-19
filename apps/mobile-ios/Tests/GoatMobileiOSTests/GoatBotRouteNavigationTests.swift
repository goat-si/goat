import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Review round 2 (P2): the GoatBot route hands GoatBotChatView working navigation, so the header (bot Home) and the
/// briefing card (Open thread, Open PR) do what RN does: Home opens the bot's Home sheet (GoatBotScreen.tsx:344-347,
/// 974-977), Open thread selects the thread (GoatBotScreen.tsx:1286 `onSelectThread`), Open PR opens the link
/// (MobileProactiveBriefingCard.tsx `tryOpenExternalUrl`), and Channels opens its Settings page once registered.
@MainActor
final class GoatBotRouteNavigationTests: XCTestCase {
    private func appWorkspace() async -> WorkspaceViewModel {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { route in
            XCTFail("Unregistered route \(route.name.rawValue)")
        })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        await workspace.refresh()
        return workspace
    }

    func testHomeOpensTheBotHomeSheet() async {
        let workspace = await appWorkspace()
        let state = GoatBotRouteState()
        let navigation = GoatBotRouteScreen.navigation(workspace: workspace, state: state, openURL: { _ in })
        XCTAssertFalse(state.isHomePresented)
        navigation.openHome()
        XCTAssertTrue(state.isHomePresented)
    }

    func testOpenThreadSelectsTheThread() async throws {
        let workspace = await appWorkspace()
        let thread = try XCTUnwrap(workspace.snapshot?.threads.first)
        let navigation = GoatBotRouteScreen.navigation(workspace: workspace, state: GoatBotRouteState(), openURL: { _ in })
        navigation.openThread(thread.id)
        guard case .thread(.existing(let ref)) = workspace.navigator.path.last else {
            return XCTFail("Open thread must select the Thread route, got \(String(describing: workspace.navigator.path.last))")
        }
        XCTAssertEqual(ref.threadId, thread.id)
    }

    func testOpenPRHandsTheLinkToTheSystem() async throws {
        let workspace = await appWorkspace()
        var opened: [URL] = []
        let navigation = GoatBotRouteScreen.navigation(workspace: workspace, state: GoatBotRouteState(), openURL: { opened.append($0) })
        let url = try XCTUnwrap(URL(string: "https://github.com/goat-si/goat/pull/1"))
        navigation.openURL(url)
        XCTAssertEqual(opened, [url])
    }

    func testChannelsOpensItsSettingsPageOnlyWhenRegistered() async throws {
        let workspace = await appWorkspace()
        let navigation = GoatBotRouteScreen.navigation(workspace: workspace, state: GoatBotRouteState(), openURL: { _ in })
        navigation.openChannels()
        if workspace.navigator.canOpen(.settingsChannels) {
            XCTAssertEqual(workspace.navigator.path, [try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsChannels))])
        } else {
            XCTAssertEqual(workspace.navigator.path, [])
        }
    }
}
