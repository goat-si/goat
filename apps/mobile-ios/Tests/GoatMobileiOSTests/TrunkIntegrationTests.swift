import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Integration checks for code that two trunk merges only meet on the trunk.
@MainActor
final class TrunkIntegrationTests: XCTestCase {
    /// Wave 12A's bot reply was written before the feed parser gained ordered, nested, table and rule blocks.
    /// Every block the shared parser returns must draw in the bot chat, not vanish.
    func testGoatBotReplyDrawsEveryMarkdownBlockKindFromTheSharedParser() throws {
        let markdown = """
        # Title

        Plain paragraph.

        - bullet

        1. first
        2. second

        - outer
          - inner

        1. one
           1. nested one

        > quoted

        | A | B |
        | - | - |
        | 1 | 2 |

        ---

        \u{60}\u{60}\u{60}swift
        let x = 1
        \u{60}\u{60}\u{60}
        """
        let blocks = MarkdownBlockParser.parse(markdown)
        let kinds = Set(blocks.map { String(describing: $0).prefix(while: { $0 != "(" }) })
        XCTAssertTrue(kinds.contains("orderedList"), "parser kinds: \(kinds)")
        XCTAssertTrue(kinds.contains("table"), "parser kinds: \(kinds)")
        XCTAssertTrue(kinds.contains("horizontalRule"), "parser kinds: \(kinds)")

        let compact = try renderHeight([.paragraph(id: 0, text: "Plain paragraph.")])
        let full = try renderHeight(blocks)
        XCTAssertGreaterThan(full, compact * 4, "Every block kind must take space in the bot reply")
    }

    private func renderHeight(_ blocks: [MarkdownBlock]) throws -> Int {
        let view = GoatBotMarkdownBlocksView(blocks: blocks, ink: .primary)
            .frame(width: 358)
            .environment(\.goatPalette, .light)
        let renderer = ImageRenderer(content: view)
        renderer.scale = 1
        return try XCTUnwrap(renderer.cgImage, "bot reply must render").height
    }

    /// #6525 hides the account menu's Settings row until a screen draws RN's `Settings` route; #6533 brings that
    /// screen. With the app registrations the row shows and selects the Settings tab in place, and a tab closes it.
    func testAccountMenuSettingsRowSelectsTheRegisteredSettingsTab() async {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        XCTAssertFalse(workspace.accountMenuItems.contains(.settings), "Hidden while no screen draws Settings")

        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        XCTAssertTrue(workspace.accountMenuItems.contains(.settings))

        workspace.selectAccountMenuItem(.settings)
        XCTAssertTrue(workspace.navigator.isSettingsOpen)
        XCTAssertEqual(workspace.navigator.activeSlot, .settings)

        workspace.navigator.selectTab(.bots)
        XCTAssertFalse(workspace.navigator.isSettingsOpen)
    }

    /// Settings rows owned by other lanes leave through the navigator only when their screen exists.
    func testExternalSettingsRoutesOpenOnlyWhenRegistered() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        let navigator = workspace.navigator
        GoatAppDestinations.openExternalSettingsRoute(SettingsRouteRequest(.settingsDecisionInbox), in: navigator)
        XCTAssertTrue(navigator.path.isEmpty, "Unregistered Decision inbox does nothing")

        navigator.registry.register(.settingsDecisionInbox) { _ in Text("Decision inbox") }
        GoatAppDestinations.openExternalSettingsRoute(SettingsRouteRequest(.settingsDecisionInbox), in: navigator)
        XCTAssertEqual(navigator.path.last?.name, .settingsDecisionInbox)
    }

    /// The shell mounts the Settings tab inside its own NavigationStack (WorkspaceShellView retainedSlots). A
    /// second NavigationStack in that tab crashed the app on the next push (open Settings, switch to Threads, open a
    /// thread: SwiftUI NavigationColumnState.boundPathChange). The app registration must not nest one.
    func testSettingsTabRegistrationDoesNotNestASecondNavigationStack() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let destinations = try String(
            contentsOf: root.appendingPathComponent("Sources/App/Navigation/GoatAppDestinations.swift"), encoding: .utf8)
        let shell = try String(
            contentsOf: root.appendingPathComponent("Sources/Features/Workspace/WorkspaceShellView.swift"), encoding: .utf8)
        XCTAssertTrue(shell.contains("NavigationStack(path: $navigator.path)"), "Shell still hosts the tabs in its own stack")
        XCTAssertTrue(destinations.contains("embedsNavigationStack: false"), "The Settings tab must use the shell's stack")
        XCTAssertTrue(destinations.contains("workspace.navigator.isSettingsOpen {"), "The hub is drawn only while Settings is open")
    }

    /// The registered Settings screen draws only while the Settings tab is open, so its title and rows never leak
    /// into another tab's navigation bar or accessibility tree.
    func testSettingsRouteDrawsOnlyWhileSettingsIsOpen() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        XCTAssertFalse(workspace.navigator.isSettingsOpen)
        XCTAssertTrue(workspace.navigator.selectSettingsTab())
        XCTAssertTrue(workspace.navigator.isSettingsOpen)
        workspace.navigator.selectTab(.threads)
        XCTAssertFalse(workspace.navigator.isSettingsOpen)
    }

    /// #6542's Settings pages are shell routes: registered on the navigator, pushed on its path (Legal presents
    /// full screen), and drawn by the Settings lane's builders. Pass 4 found every row inert before this wiring.
    func testSettingsPagesOpenThroughTheShellNavigator() throws {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        let navigator = workspace.navigator
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        for name: GoatRouteName in [.settingsAppearance, .settingsLanguage, .settingsEnvironments, .settingsAbout, .settingsLegal] {
            XCTAssertTrue(navigator.canOpen(name), "\(name.rawValue) must be registered")
        }
        XCTAssertTrue(navigator.selectSettingsTab())

        let pages = SettingsPageDestinations.live(SettingsPageContext(
            client: workspace.client, preferences: .app, identity: .preview, machines: { [] }, onOpenFleet: {}
        ))
        GoatAppDestinations.openSettingsRoute(SettingsRouteRequest(.settingsAppearance), pages: pages, workspace: workspace)
        XCTAssertEqual(navigator.path.last?.name, .settingsAppearance)
        XCTAssertNotNil(navigator.registry.view(for: try XCTUnwrap(navigator.path.last)), "The pushed page draws")

        GoatAppDestinations.openSettingsRoute(SettingsRouteRequest(.settingsLegal), pages: pages, workspace: workspace)
        XCTAssertEqual(navigator.presentations.last?.root.name, .settingsLegal, "Legal is a full-screen modal")
    }

    func testSettingsRequestsAndShellRoutesRoundTrip() throws {
        let requests = [
            SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": "mac-studio"]),
            SettingsRouteRequest(.settingsOpenSourceLicense, params: ["entryKey": "swift-collections"]),
            SettingsRouteRequest(.settingsLegal),
            SettingsRouteRequest(.settingsKeyboard),
        ]
        for request in requests {
            let route = try XCTUnwrap(GoatAppDestinations.goatRoute(for: request), "\(request.name.rawValue)")
            XCTAssertEqual(GoatAppDestinations.settingsRequest(for: route), request)
        }
    }
}
