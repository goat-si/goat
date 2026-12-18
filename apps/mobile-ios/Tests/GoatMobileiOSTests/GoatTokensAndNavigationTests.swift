import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class GoatTokensAndNavigationTests: XCTestCase {
    func testExactDesignSystemPaletteTokensAndZeroPureBlackCanvas() {
        let light = GoatColorPalette.light
        let dark = GoatColorPalette.dark

        // Exact neutral ink & focus/status tokens from M2-B spec
        XCTAssertEqual(light.primary.hexString, "#0D0D0D")
        XCTAssertEqual(dark.primary.hexString, "#ECECEC")
        XCTAssertEqual(light.focus.hexString, "#0169CC")
        XCTAssertEqual(dark.focus.hexString, "#339CFF")
        XCTAssertEqual(light.attention.hexString, "#B45309")
        XCTAssertEqual(dark.attention.hexString, "#FBBF24")
        XCTAssertEqual(light.statusOnline.hexString, "#059669")
        XCTAssertEqual(dark.statusOnline.hexString, "#34D399")

        // Exact dark flat opaque surfaces — zero pure #000000 canvas
        XCTAssertEqual(dark.screen.hexString, "#181818")
        XCTAssertEqual(dark.card.hexString, "#212121")
        XCTAssertEqual(dark.groupedCard.hexString, "#2C2C2C")
        XCTAssertEqual(dark.border.hexString, "#2F2F2F")
        XCTAssertNotEqual(dark.screen.hexString, "#000000")
        XCTAssertNotEqual(dark.card.hexString, "#000000")
        XCTAssertNotEqual(dark.groupedCard.hexString, "#000000")
    }

    func testWCAGAAContrastRatiosForLightAndDarkPalettes() {
        let light = GoatColorPalette.light
        let dark = GoatColorPalette.dark

        // Normal text >= 4.5:1
        XCTAssertGreaterThanOrEqual(light.foreground.contrastRatio(against: light.screen), 4.5)
        XCTAssertGreaterThanOrEqual(light.foreground.contrastRatio(against: light.card), 4.5)
        XCTAssertGreaterThanOrEqual(light.foregroundMuted.contrastRatio(against: light.screen), 4.5)
        XCTAssertGreaterThanOrEqual(light.foregroundMuted.contrastRatio(against: light.groupedCard), 4.5)
        XCTAssertGreaterThanOrEqual(light.primaryForeground.contrastRatio(against: light.primary), 4.5)
        XCTAssertGreaterThanOrEqual(light.focus.contrastRatio(against: light.screen), 4.5)
        XCTAssertGreaterThanOrEqual(light.attention.contrastRatio(against: light.screen), 4.5)
        XCTAssertGreaterThanOrEqual(light.danger.contrastRatio(against: light.screen), 4.5)

        XCTAssertGreaterThanOrEqual(dark.foreground.contrastRatio(against: dark.screen), 4.5)
        XCTAssertGreaterThanOrEqual(dark.foreground.contrastRatio(against: dark.card), 4.5)
        XCTAssertGreaterThanOrEqual(dark.foregroundMuted.contrastRatio(against: dark.screen), 4.5)
        XCTAssertGreaterThanOrEqual(dark.foregroundMuted.contrastRatio(against: dark.groupedCard), 4.5)
        XCTAssertGreaterThanOrEqual(dark.primaryForeground.contrastRatio(against: dark.primary), 4.5)
        XCTAssertGreaterThanOrEqual(dark.focus.contrastRatio(against: dark.screen), 4.5)
        XCTAssertGreaterThanOrEqual(dark.attention.contrastRatio(against: dark.screen), 4.5)
        XCTAssertGreaterThanOrEqual(dark.statusOnline.contrastRatio(against: dark.screen), 4.5)
        XCTAssertGreaterThanOrEqual(dark.danger.contrastRatio(against: dark.screen), 4.5)

        // Non-text UI status indicators >= 3.0:1
        XCTAssertGreaterThanOrEqual(light.statusOnline.contrastRatio(against: light.screen), 3.0)
    }

    func testGeometryRadiiTouchTargetsAndFourTabNavigationInvariants() {
        XCTAssertEqual(GoatTokens.Layout.minTouchTarget, 44)
        XCTAssertEqual(GoatTokens.Layout.workspaceHeaderHeight, 52)
        XCTAssertEqual(GoatTokens.Layout.headerActionButtonSize, 38)
        XCTAssertEqual(GoatTokens.Layout.attentionDotSize, 8)
        XCTAssertEqual(GoatTokens.Layout.iPadSplitBreakpoint, 720)

        XCTAssertEqual(GoatTokens.Radius.card, 16)
        XCTAssertTrue((20...26).contains(GoatTokens.Radius.expandedCard))
        XCTAssertTrue((20...26).contains(GoatTokens.Radius.pairingCard))
        XCTAssertTrue((28...30).contains(GoatTokens.Radius.floatingDock))
        XCTAssertEqual(GoatTokens.Radius.composerCompact, 27)
        XCTAssertEqual(GoatTokens.Radius.composerMultiline, 31)

        // 4 fixed tabs in exact order
        XCTAssertEqual(WorkspaceTab.allCases, [.bots, .threads, .inbox, .library])
        XCTAssertTrue(WorkspaceTab.bots.usesCustomGoatGlyph)
        XCTAssertNil(WorkspaceTab.bots.sfSymbolName)
        XCTAssertEqual(WorkspaceTab.threads.sfSymbolName, "text.alignleft")
        XCTAssertEqual(WorkspaceTab.inbox.sfSymbolName, "tray")
        XCTAssertEqual(WorkspaceTab.library.sfSymbolName, "square.grid.2x2")

        // Attention dot ONLY on Inbox when needsYou > 0
        XCTAssertFalse(WorkspaceTab.inbox.showsAttentionDot(needsYouCount: 0))
        XCTAssertTrue(WorkspaceTab.inbox.showsAttentionDot(needsYouCount: 1))
        XCTAssertFalse(WorkspaceTab.bots.showsAttentionDot(needsYouCount: 3))
        XCTAssertFalse(WorkspaceTab.threads.showsAttentionDot(needsYouCount: 3))
        XCTAssertFalse(WorkspaceTab.library.showsAttentionDot(needsYouCount: 3))
    }

    func testAppIdentityPenChannelResolutionFixesLegacyPrefixTrap() {
        // Preview bundle ID MUST route to release relays (not dev)
        XCTAssertEqual(
            GoatAppIdentity.resolvePenChannel(explicitChannel: nil, bundleIdentifier: "si.goat.goat2.native"),
            .release
        )
        // Dev bundle ID routes to dev relays
        XCTAssertEqual(
            GoatAppIdentity.resolvePenChannel(explicitChannel: nil, bundleIdentifier: "si.goat.goat2.native.dev"),
            .dev
        )
        // Explicit Info.plist override always wins
        XCTAssertEqual(
            GoatAppIdentity.resolvePenChannel(explicitChannel: "dev", bundleIdentifier: "si.goat.goat2.native"),
            .dev
        )
        XCTAssertEqual(
            GoatAppIdentity.resolvePenChannel(explicitChannel: "release", bundleIdentifier: "si.goat.goat2.native.dev"),
            .release
        )

        let cutover = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.mobile",
                "CFBundleDisplayName": "GOAT 2",
                "GOATURLScheme": "goat2",
                "GOATPenChannel": "release",
                "GOATKeychainAccessGroup": "U9ATA49N28.si.goat.goat2.mobile",
                "GOATAppGroupIdentifier": "group.si.goat.goat2.mobile",
            ]
        )
        XCTAssertEqual(cutover, .productionCutover)
    }

    func testWebViewLRUPoolCap210AndContentRuleListSecurityJSON() throws {
        var pool = GoatWebViewLRUPolicy<String>(state: .foregroundActive)
        XCTAssertEqual(pool.capacity, 2)
        XCTAssertEqual(pool.touch("v1"), [])
        XCTAssertEqual(pool.touch("v2"), [])
        // Touching v3 evicts least-recently-used v1
        XCTAssertEqual(pool.touch("v3"), ["v1"])
        XCTAssertEqual(pool.lruOrder, ["v2", "v3"])

        // Background drops cap 2 -> 1, evicting v2
        XCTAssertEqual(pool.transition(to: .backgrounded), ["v2"])
        XCTAssertEqual(pool.capacity, 1)
        XCTAssertEqual(pool.lruOrder, ["v3"])

        // Memory warning drops cap 1 -> 0, evicting v3
        XCTAssertEqual(pool.transition(to: .memoryWarning), ["v3"])
        XCTAssertEqual(pool.capacity, 0)
        XCTAssertTrue(pool.lruOrder.isEmpty)

        // Verify WKContentRuleList JSON structure blocks https?:// and wss?://
        let jsonData = Data(GoatWebViewSecurity.blockExternalNetworkRuleListJSON.utf8)
        let parsed = try XCTUnwrap(
            JSONSerialization.jsonObject(with: jsonData) as? [[String: [String: String]]]
        )
        XCTAssertEqual(parsed.count, 2)
        let filters = Set(parsed.compactMap { $0["trigger"]?["url-filter"] })
        XCTAssertEqual(filters, ["^https?://.*", "^wss?://.*"])
        XCTAssertTrue(parsed.allSatisfy { $0["action"]?["type"] == "block" })
    }

    @MainActor
    func testUnconfiguredClientReportsHonestErrorAndPreviewClientDrivesViewModels() async {
        // Production unconfigured client must never pretend to succeed
        let unconfiguredVM = WorkspaceViewModel(client: UnconfiguredGoatCoreClient(), identity: .preview)
        await unconfiguredVM.refresh()
        if case .failed(let message) = unconfiguredVM.loadState {
            XCTAssertTrue(message.contains("not attached"))
        } else {
            XCTFail("Expected UnconfiguredGoatCoreClient to surface explicit failure")
        }

        // Preview client drives ViewModels cleanly in DEBUG tests
        let previewClient = PreviewGoatCoreClient()
        let workspaceVM = WorkspaceViewModel(client: previewClient, identity: .preview)
        await workspaceVM.refresh()
        XCTAssertEqual(workspaceVM.needsYouCount, 1)
        XCTAssertEqual(workspaceVM.snapshot?.threads.count, 2)

        let threadsVM = ThreadsViewModel()
        threadsVM.filterScope = .pinned
        XCTAssertEqual(threadsVM.filteredThreads(from: workspaceVM.snapshot?.threads ?? []).count, 1)

        await workspaceVM.resolveDecision(id: "dec-1", action: .approve)
        XCTAssertEqual(workspaceVM.needsYouCount, 0)

        let detailVM = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: previewClient)
        await detailVM.load()
        XCTAssertEqual(detailVM.messages.count, 2)
        XCTAssertEqual(detailVM.composerCornerRadius, GoatTokens.Radius.composerCompact)
        detailVM.draftText = "Line 1\nLine 2"
        XCTAssertEqual(detailVM.composerCornerRadius, GoatTokens.Radius.composerMultiline)
        await detailVM.sendDraft()
        XCTAssertEqual(detailVM.messages.count, 3)
        XCTAssertEqual(detailVM.draftText, "")
        XCTAssertTrue(detailVM.renderContract.prefersReconfigureItems)
        XCTAssertTrue(detailVM.renderContract.usesDisplayLinkFrameBatching)
        XCTAssertTrue(detailVM.renderContract.usesBottomAnchorWithoutScaleInversion)
    }
}
