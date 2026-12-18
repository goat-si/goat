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

        XCTAssertGreaterThanOrEqual(light.statusOnline.contrastRatio(against: light.screen), 3.0)

        // M4-A diff & terminal semantic tokens meet WCAG AA contrast on their flat surfaces
        XCTAssertGreaterThanOrEqual(light.diffAddForeground.contrastRatio(against: light.diffAddSurface), 4.5)
        XCTAssertGreaterThanOrEqual(light.diffRemoveForeground.contrastRatio(against: light.diffRemoveSurface), 4.5)
        XCTAssertGreaterThanOrEqual(light.diffHunkForeground.contrastRatio(against: light.diffHunkSurface), 4.5)
        XCTAssertGreaterThanOrEqual(dark.diffAddForeground.contrastRatio(against: dark.diffAddSurface), 4.5)
        XCTAssertGreaterThanOrEqual(dark.diffRemoveForeground.contrastRatio(against: dark.diffRemoveSurface), 4.5)
        XCTAssertGreaterThanOrEqual(dark.diffHunkForeground.contrastRatio(against: dark.diffHunkSurface), 4.5)
        XCTAssertGreaterThanOrEqual(light.terminalForeground.contrastRatio(against: light.terminalCanvas), 4.5)
        XCTAssertGreaterThanOrEqual(dark.terminalForeground.contrastRatio(against: dark.terminalCanvas), 4.5)
        XCTAssertNotEqual(dark.terminalCanvas.hexString, "#000000")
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

        XCTAssertEqual(WorkspaceTab.allCases, [.bots, .threads, .inbox, .library])
        XCTAssertTrue(WorkspaceTab.bots.usesCustomGoatGlyph)
        XCTAssertNil(WorkspaceTab.bots.sfSymbolName)
        XCTAssertEqual(WorkspaceTab.threads.sfSymbolName, "text.alignleft")
        XCTAssertEqual(WorkspaceTab.inbox.sfSymbolName, "tray")
        XCTAssertEqual(WorkspaceTab.library.sfSymbolName, "square.grid.2x2")

        XCTAssertFalse(WorkspaceTab.inbox.showsAttentionDot(needsYouCount: 0))
        XCTAssertTrue(WorkspaceTab.inbox.showsAttentionDot(needsYouCount: 1))
        XCTAssertFalse(WorkspaceTab.bots.showsAttentionDot(needsYouCount: 3))
        XCTAssertFalse(WorkspaceTab.threads.showsAttentionDot(needsYouCount: 3))
        XCTAssertFalse(WorkspaceTab.library.showsAttentionDot(needsYouCount: 3))
    }

    func testAppIdentityPenChannelResolutionFixesLegacyPrefixTrap() {
        XCTAssertEqual(
            GoatAppIdentity.resolvePenChannel(explicitChannel: nil, bundleIdentifier: "si.goat.goat2.native"),
            .release
        )
        XCTAssertEqual(
            GoatAppIdentity.resolvePenChannel(explicitChannel: nil, bundleIdentifier: "si.goat.goat2.native.dev"),
            .dev
        )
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

    func testWebViewLRUPoolMatchesFeedPoliciesNormal2Memory1Background0AndRuleListJSON() throws {
        var pool = GoatWebViewLRUPolicy<String>(state: .normal)
        XCTAssertEqual(pool.capacity, 2)
        XCTAssertEqual(pool.touch("v1"), [])
        XCTAssertEqual(pool.touch("v2"), [])
        XCTAssertEqual(pool.touch("v3"), ["v1"])
        XCTAssertEqual(pool.lruOrder, ["v2", "v3"])

        // Memory warning drops cap 2 -> 1, evicting v2 (aligned with FeedPolicies.swift:95-107)
        XCTAssertEqual(pool.transition(to: .memoryWarning), ["v2"])
        XCTAssertEqual(pool.capacity, 1)
        XCTAssertEqual(pool.lruOrder, ["v3"])

        // Background drops cap 1 -> 0, evicting v3
        XCTAssertEqual(pool.transition(to: .background), ["v3"])
        XCTAssertEqual(pool.capacity, 0)
        XCTAssertTrue(pool.lruOrder.isEmpty)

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
    func testUnconfiguredClientReportsHonestErrorAndProtectedDataGateGatesStartupRefresh() async {
        let provider = FakeProtectedDataProvider(available: false)
        let gate = ProtectedDataGate(provider: provider)
        let unconfiguredVM = WorkspaceViewModel(
            client: UnconfiguredGoatCoreClient(),
            identity: .preview,
            protectedDataGate: gate
        )

        let refreshTask = Task {
            await unconfiguredVM.refresh()
        }
        await Task.yield()
        // Must still be loading while protected data is locked.
        XCTAssertEqual(unconfiguredVM.loadState, .loading)

        provider.unlock()
        await refreshTask.value
        if case .failed(let message) = unconfiguredVM.loadState {
            XCTAssertTrue(message.contains("not attached"))
        } else {
            XCTFail("Expected UnconfiguredGoatCoreClient to surface explicit failure")
        }
    }

    @MainActor
    func testDetailViewModelOwnershipIsStableAndInFlightEditsArePreserved() async {
        let client = TestGoatCoreClient()
        let workspaceVM = WorkspaceViewModel(client: client, identity: .preview)
        await workspaceVM.refresh()
        XCTAssertEqual(workspaceVM.needsYouCount, 1)

        // Same thread on same machine returns the identical ViewModel instance.
        let vm1 = workspaceVM.detailViewModel(for: "thr-ios-scaffold")
        let vm2 = workspaceVM.detailViewModel(for: "thr-ios-scaffold")
        XCTAssertTrue(vm1 === vm2)

        await vm1.load()
        XCTAssertEqual(vm1.messages.count, 2)
        XCTAssertEqual(vm1.composerCornerRadius, GoatTokens.Radius.composerCompact)
        vm1.draftText = "First message\nline 2"
        XCTAssertEqual(vm1.composerCornerRadius, GoatTokens.Radius.composerMultiline)

        // Pause in-flight send and type a new draft; the new draft MUST NOT be wiped when send finishes!
        client.pauseNextSend = true
        let sendTask = Task {
            await vm1.sendDraft()
        }
        await client.waitUntilSendPaused()
        XCTAssertEqual(vm1.draftText, "")
        vm1.draftText = "Follow-up typed while sending"
        client.resumePausedSend()
        await sendTask.value

        XCTAssertEqual(vm1.messages.count, 3)
        XCTAssertEqual(vm1.draftText, "Follow-up typed while sending")

        // Verify failure restores failed draft without clobbering newer text
        client.forcedError = .rpcFailure(message: "Temporary disconnect")
        vm1.draftText = "Retry me"
        await vm1.sendDraft()
        XCTAssertEqual(vm1.draftText, "Retry me")
        XCTAssertEqual(vm1.sendErrorMessage, "Temporary disconnect")

        // Verify machine switch clears stale selectedThreadID and cancelled refresh resets .loading -> .idle
        client.forcedError = nil
        workspaceVM.openThread(id: "thr-ios-scaffold")
        XCTAssertEqual(workspaceVM.selectedThreadID, "thr-ios-scaffold")
        await workspaceVM.selectMachine(id: "cc-linux-01")
        XCTAssertNil(workspaceVM.selectedThreadID)

        let lockedProvider = FakeProtectedDataProvider(available: false)
        let lockedGate = ProtectedDataGate(provider: lockedProvider)
        let cancellableVM = WorkspaceViewModel(client: client, identity: .preview, protectedDataGate: lockedGate)
        let cancelledTask = Task { await cancellableVM.refresh() }
        cancelledTask.cancel()
        await cancelledTask.value
        XCTAssertEqual(cancellableVM.loadState, .idle)
    }
}
