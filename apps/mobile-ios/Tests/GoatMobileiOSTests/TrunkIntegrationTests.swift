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
}
