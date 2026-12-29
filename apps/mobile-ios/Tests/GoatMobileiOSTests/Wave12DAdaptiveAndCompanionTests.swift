import Foundation
import SwiftUI
import XCTest
#if canImport(ImageIO)
import ImageIO
#endif
@testable import GoatMobileiOSCore

// Wave 12D-iOS: iPad adaptive split chrome, hardware keyboard commands, Live Activity state and Watch bridge.
// Strict RN parity (origin/goat2): apps/mobile/src/lib/layout.ts, apps/mobile/modules/goat-native-controls/ios/
// GoatKeyboardCommandsModule.swift, features/keyboard/*, features/agent-awareness/{localAgentActivity,
// localAgentActivityRuntime,penLiveActivityBridge,liveActivityIntervals,liveActivityPreferences}.ts,
// widgets/AgentActivity.tsx and features/watch/*.

// MARK: - Adaptive split layout (lib/layout.ts native iOS path)

final class Wave12DAdaptiveLayoutTests: XCTestCase {
    private let defaults = AdaptivePanePreferences()

    private func layout(
        _ viewport: AdaptiveViewport,
        inspector: Bool = false,
        preferences: AdaptivePanePreferences = AdaptivePanePreferences()
    ) -> AdaptiveWorkspaceLayout {
        AdaptiveWorkspaceLayout.derive(viewport: viewport, preferences: preferences, inspectorRequested: inspector)
    }

    func testMetricsMatchRNLayoutConstants() {
        XCTAssertEqual(AdaptiveSplitMetrics.sidebarMinWidth, 280)
        XCTAssertEqual(AdaptiveSplitMetrics.sidebarMaxWidth, 380)
        XCTAssertEqual(AdaptiveSplitMetrics.sidebarWidthRatio, 0.32)
        XCTAssertEqual(AdaptiveSplitMetrics.detailMinWidth, 320)
        XCTAssertEqual(AdaptiveSplitMetrics.inspectorMinViewportWidth, 820)
        XCTAssertEqual(AdaptiveSplitMetrics.auxiliaryPaneMinWidth, 260)
        XCTAssertEqual(AdaptiveSplitMetrics.inspectorMinMainWidth, 320)
        XCTAssertEqual(AdaptiveSplitMetrics.defaultInspectorFraction, 0.4)
        XCTAssertEqual(AdaptiveSplitMetrics.chatContentMaxWidth, 760)
        // #6414: 34pt avatar centered in a 36pt frame, inside a 44pt hit target.
        XCTAssertEqual(AdaptiveSplitMetrics.accountAvatarDiameter, 34)
        XCTAssertEqual(AdaptiveSplitMetrics.accountAvatarFrame, 36)
        XCTAssertGreaterThanOrEqual(AdaptiveSplitMetrics.headerHitTarget, GoatTokens.Layout.minTouchTarget)
        // Floating chrome shadow from RN's L3 float (shadowRadius 16, y 8).
        XCTAssertEqual(AdaptiveSplitMetrics.floatingShadowRadius, 16)
        XCTAssertEqual(AdaptiveSplitMetrics.floatingShadowYOffset, 8)
    }

    func testIPadMiniPortraitIsSidebarAndDetailWithoutInspector() {
        let result = layout(.iPadMiniPortrait, inspector: true)
        XCTAssertEqual(result.variant, .split)
        XCTAssertTrue(result.usesSplitView)
        XCTAssertEqual(result.listPaneWidth, 280) // round(744 * 0.32) = 238 -> 280
        XCTAssertFalse(result.inspectorSupported) // 744 < 820
        XCTAssertFalse(result.inspectorVisible)
        XCTAssertNil(result.inspectorWidth)
        XCTAssertEqual(result.detailWidth, 464)
        XCTAssertEqual(result.columns, .sidebarDetail)
    }

    func testIPadMiniLandscapeSidebarStepsAsideForInspector() {
        let result = layout(.iPadMiniLandscape, inspector: true)
        XCTAssertEqual(result.listPaneWidth, 363) // round(1133 * 0.32)
        XCTAssertTrue(result.inspectorSupported)
        XCTAssertEqual(result.inspectorWidth!, 453.2, accuracy: 0.001)
        XCTAssertTrue(result.sidebarSuppressedByInspector) // 1133 - 363 - 453.2 < 320
        XCTAssertFalse(result.sidebarVisible)
        XCTAssertEqual(result.columns, .detailInspector)
        XCTAssertEqual(result.detailWidth, 1133 - 453.2, accuracy: 0.001)
        // Without an inspector the mini landscape keeps the sidebar.
        XCTAssertEqual(layout(.iPadMiniLandscape).columns, .sidebarDetail)
        // The sidebar steps aside only when the inspector is wider than 450 (1133 - 363 - 320).
        let narrowInspector = AdaptivePanePreferences(inspectorFraction: 449.0 / 1133.0)
        XCTAssertEqual(layout(.iPadMiniLandscape, inspector: true, preferences: narrowInspector).columns, .sidebarDetailInspector)
    }

    func testIPadPro11PortraitAndLandscape() {
        let portrait = layout(.iPadPro11Portrait, inspector: true)
        XCTAssertEqual(portrait.listPaneWidth, 280)
        XCTAssertEqual(portrait.inspectorWidth!, 333.6, accuracy: 0.001)
        XCTAssertTrue(portrait.sidebarSuppressedByInspector)
        XCTAssertEqual(portrait.columns, .detailInspector)
        // Every legal inspector width (>= 260) exceeds the 234 threshold, so portrait 11" never keeps three columns.
        let minimum = AdaptivePanePreferences(inspectorFraction: 0.01)
        XCTAssertEqual(layout(.iPadPro11Portrait, inspector: true, preferences: minimum).inspectorWidth, 260)
        XCTAssertEqual(layout(.iPadPro11Portrait, inspector: true, preferences: minimum).columns, .detailInspector)

        let landscape = layout(.iPadPro11Landscape, inspector: true)
        XCTAssertEqual(landscape.listPaneWidth, 380) // round(1210 * 0.32) = 387 -> 380
        XCTAssertEqual(landscape.inspectorWidth!, 484, accuracy: 0.001)
        XCTAssertFalse(landscape.sidebarSuppressedByInspector)
        XCTAssertEqual(landscape.columns, .sidebarDetailInspector)
        XCTAssertEqual(landscape.detailWidth, 346, accuracy: 0.001)
    }

    func testIPadPro13PortraitAndLandscape() {
        let portrait = layout(.iPadPro13Portrait, inspector: true)
        XCTAssertEqual(portrait.listPaneWidth, 330) // round(1032 * 0.32)
        XCTAssertEqual(portrait.inspectorWidth!, 412.8, accuracy: 0.001)
        XCTAssertTrue(portrait.sidebarSuppressedByInspector)
        XCTAssertEqual(portrait.columns, .detailInspector)
        // 13" portrait steps aside only above 382 (1032 - 330 - 320).
        let narrow = AdaptivePanePreferences(inspectorFraction: 380.0 / 1032.0)
        XCTAssertEqual(layout(.iPadPro13Portrait, inspector: true, preferences: narrow).columns, .sidebarDetailInspector)

        let landscape = layout(.iPadPro13Landscape, inspector: true)
        XCTAssertEqual(landscape.listPaneWidth, 380)
        XCTAssertEqual(landscape.inspectorWidth!, 550.4, accuracy: 0.001)
        XCTAssertEqual(landscape.columns, .sidebarDetailInspector)
        XCTAssertEqual(landscape.detailWidth, 445.6, accuracy: 0.001)
        XCTAssertEqual(landscape.chatContentWidth, 445.6, accuracy: 0.001)
        XCTAssertEqual(layout(.iPadPro13Landscape).chatContentWidth, AdaptiveSplitMetrics.chatContentMaxWidth)
    }

    func testSplitViewSlideOverAndStageManagerFollowSizeClassAndUsableWidth() {
        // Half Split View: mini 566.5 is below 600; 11" (605) and 13" (688) split while the size class stays regular.
        XCTAssertEqual(layout(AdaptiveViewport(width: 566.5, height: 744, sizeClass: .regular)).variant, .compact)
        XCTAssertEqual(layout(AdaptiveViewport(width: 605, height: 834, sizeClass: .regular)).variant, .split)
        XCTAssertEqual(layout(AdaptiveViewport(width: 688, height: 1032, sizeClass: .regular)).variant, .split)
        XCTAssertEqual(layout(AdaptiveViewport(width: 688, height: 1032, sizeClass: .compact)).variant, .compact)
        // Thirds and Slide Over are compact.
        XCTAssertEqual(layout(AdaptiveViewport(width: 320, height: 1032, sizeClass: .compact)).columns, .single)
        XCTAssertEqual(layout(AdaptiveViewport(width: 375, height: 1032, sizeClass: .compact)).columns, .single)
        XCTAssertEqual(layout(AdaptiveViewport(width: 438, height: 1376, sizeClass: .compact)).variant, .compact)
        // iPhone.
        XCTAssertEqual(layout(.iPhone).variant, .compact)
        XCTAssertEqual(layout(.iPhone).detailWidth, AdaptiveViewport.iPhone.width)
        // Stage Manager: native split needs regular and usable width >= 600 (not the 720 JS breakpoint), no height floor.
        XCTAssertEqual(layout(AdaptiveViewport(width: 600, height: 380, sizeClass: .regular)).variant, .split)
        XCTAssertEqual(layout(AdaptiveViewport(width: 599, height: 900, sizeClass: .regular)).variant, .compact)
        XCTAssertEqual(layout(AdaptiveViewport(width: 640, height: 900, sizeClass: .regular, horizontalSafeArea: 48)).variant, .compact)
        // Sidebar ratio uses the full width; the inspector max subtracts the safe area.
        let safe = layout(AdaptiveViewport(width: 1000, height: 800, sizeClass: .regular, horizontalSafeArea: 40), inspector: true)
        XCTAssertEqual(safe.listPaneWidth, 320)
        XCTAssertEqual(
            AdaptiveSplitMetrics.nativeInspectorWidth(viewportWidth: 1000, horizontalSafeArea: 40, fraction: 0.9),
            600, accuracy: 0.001
        )
        XCTAssertEqual(
            AdaptiveSplitMetrics.nativeInspectorWidth(viewportWidth: 900, horizontalSafeArea: 300, fraction: 0.5),
            280, accuracy: 0.001
        )
    }

    func testStageManagerResizeSweepNeverProducesNarrowDetail() {
        for width in stride(from: CGFloat(300), through: 1376, by: 7) {
            for inspector in [false, true] {
                let result = layout(AdaptiveViewport(width: width, height: 900, sizeClass: width >= 507 ? .regular : .compact), inspector: inspector)
                if result.usesSplitView {
                    XCTAssertGreaterThanOrEqual(result.detailWidth, AdaptiveSplitMetrics.detailMinWidth - 0.001, "width \(width)")
                    if let list = result.listPaneWidth {
                        XCTAssertTrue((280...380).contains(list), "width \(width)")
                    }
                } else {
                    XCTAssertEqual(result.columns, .single)
                }
            }
        }
    }

    func testSidebarPinAndToggleLabels() {
        XCTAssertTrue(AdaptiveWorkspaceLayout.isPrimarySidebarPinned(isListRoot: true, usesSplitView: false))
        XCTAssertFalse(AdaptiveWorkspaceLayout.isPrimarySidebarPinned(isListRoot: true, usesSplitView: true))
        XCTAssertFalse(AdaptiveWorkspaceLayout.isPrimarySidebarPinned(isListRoot: false, usesSplitView: false))
        XCTAssertEqual(layout(.iPadPro13Landscape).sidebarToggleLabel(locale: Locale(identifier: "en")), "Maximize content")
        let hidden = layout(.iPadPro13Landscape, preferences: AdaptivePanePreferences(sidebarPreferredVisible: false))
        XCTAssertEqual(hidden.sidebarToggleLabel(locale: Locale(identifier: "en")), "Show sidebar")
        XCTAssertEqual(hidden.columns, .detail)
    }

    func testSidebarToggleSymbolFollowsVisibility() {
        XCTAssertEqual(layout(.iPadPro13Landscape).sidebarToggleSymbol, "arrow.up.left.and.arrow.down.right")
        XCTAssertEqual(layout(.iPadPro13Landscape).sidebarToggleLabel(locale: Locale(identifier: "en")), "Maximize content")
        let hidden = layout(.iPadPro13Landscape, preferences: AdaptivePanePreferences(sidebarPreferredVisible: false))
        XCTAssertEqual(hidden.sidebarToggleSymbol, "sidebar.left")
        XCTAssertEqual(hidden.sidebarToggleLabel(locale: Locale(identifier: "en")), "Show sidebar")
    }

    func testEmptyDetailOffersNewThreadForThreadsAndBotsOnly() {
        let threads = AdaptiveEmptyDetailContent.make(tab: .threads, settingsOpen: false)
        XCTAssertEqual(threads?.symbol, "sidebar.left")
        XCTAssertEqual(threads?.title, "Select a thread")
        XCTAssertEqual(threads?.message, "Choose a thread from the sidebar or start a new thread.")
        XCTAssertEqual(threads?.showsNewThread, true)
        XCTAssertEqual(AdaptiveEmptyDetailContent.make(tab: .bots, settingsOpen: false), threads)
        let settings = AdaptiveEmptyDetailContent.make(tab: .threads, settingsOpen: true)
        XCTAssertEqual(settings?.symbol, "sidebar.left")
        XCTAssertEqual(settings?.title, "Select a setting")
        XCTAssertEqual(settings?.message, "Choose a page from the sidebar.")
        XCTAssertEqual(settings?.showsNewThread, false)
        XCTAssertNil(AdaptiveEmptyDetailContent.make(tab: .inbox, settingsOpen: false))
        XCTAssertNil(AdaptiveEmptyDetailContent.make(tab: .library, settingsOpen: false))
    }
}

// MARK: - State survives compact <-> regular transitions

@MainActor
final class Wave12DAdaptiveStateTests: XCTestCase {
    func testSelectionDraftsAndPreferencesSurviveEverySizeClassTransition() {
        let state = AdaptiveWorkspaceState()
        state.select(tab: .threads)
        state.selectThread("thr-1")
        state.setDraft("half-written 한글 reply", for: "thr-1")
        state.setDraft("other draft", for: "thr-2")
        state.showInspector()

        let path: [AdaptiveViewport] = [
            .iPadPro13Landscape,
            AdaptiveViewport(width: 688, height: 1032, sizeClass: .regular),
            AdaptiveViewport(width: 375, height: 1032, sizeClass: .compact),
            .iPadMiniPortrait,
            AdaptiveViewport(width: 320, height: 1133, sizeClass: .compact),
            .iPadPro11Landscape,
        ]
        for viewport in path {
            let result = state.layout(for: viewport)
            XCTAssertEqual(state.selectedThreadID, "thr-1", "\(viewport)")
            XCTAssertEqual(state.draft(for: "thr-1"), "half-written 한글 reply", "\(viewport)")
            XCTAssertEqual(state.draft(for: "thr-2"), "other draft", "\(viewport)")
            XCTAssertEqual(state.selectedTab, .threads)
            XCTAssertTrue(state.preferences.sidebarPreferredVisible)
            XCTAssertTrue(state.preferences.inspectorPreferredVisible)
            if result.usesSplitView {
                XCTAssertNotEqual(result.columns, .single)
            } else {
                XCTAssertEqual(state.compactColumn, .detail)
            }
        }
        XCTAssertEqual(state.layout(for: .iPadPro11Landscape).columns, .sidebarDetailInspector)
    }

    func testCompactListRootIsPinnedSoRegularReopensWithSidebar() {
        let state = AdaptiveWorkspaceState()
        let compact = AdaptiveViewport(width: 375, height: 1032, sizeClass: .compact)
        XCTAssertTrue(state.isListRoot)
        XCTAssertEqual(state.compactColumn, .list)
        state.toggleSidebar(in: compact)
        XCTAssertTrue(state.preferences.sidebarPreferredVisible, "a compact list root must not store a hidden sidebar")
        XCTAssertEqual(state.layout(for: .iPadPro13Landscape).columns, .sidebarDetail)
        // A split list root may collapse it.
        state.toggleSidebar(in: .iPadPro13Landscape)
        XCTAssertFalse(state.preferences.sidebarPreferredVisible)
        state.toggleSidebar(in: .iPadPro13Landscape)
        XCTAssertTrue(state.preferences.sidebarPreferredVisible)
    }

    func testToggleWhileInspectorSuppressesSidebarClosesInspectorAndShowsSidebar() {
        let state = AdaptiveWorkspaceState()
        state.selectThread("thr-1")
        state.showInspector()
        XCTAssertTrue(state.layout(for: .iPadPro11Portrait).sidebarSuppressedByInspector)
        state.toggleSidebar(in: .iPadPro11Portrait)
        XCTAssertFalse(state.preferences.inspectorPreferredVisible)
        XCTAssertTrue(state.preferences.sidebarPreferredVisible)
        XCTAssertEqual(state.layout(for: .iPadPro11Portrait).columns, .sidebarDetail)
    }

    func testSelectingADetailClosesTheFileInspectorAndBackKeepsDrafts() {
        let state = AdaptiveWorkspaceState()
        state.selectThread("thr-1")
        state.showInspector()
        state.setDraft("keep me", for: "thr-1")
        state.selectThread("thr-2")
        XCTAssertFalse(state.preferences.inspectorPreferredVisible)
        state.back()
        XCTAssertNil(state.selectedThreadID)
        XCTAssertEqual(state.compactColumn, .list)
        XCTAssertEqual(state.draft(for: "thr-1"), "keep me")
        state.setDraft("", for: "thr-1")
        XCTAssertEqual(state.draft(for: "thr-1"), "")
    }
}

// MARK: - iPad chrome view: design gate and opt-in ImageRenderer proof

@MainActor
final class Wave12DAdaptiveViewTests: XCTestCase {
    private struct SidebarRows: View {
        @Environment(\.goatPalette) private var palette
        let tab: WorkspaceTab
        var body: some View {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(["Ship Wave 12D iPad chrome", "Live Activity parity", "Watch approval relay", "Release notes 2.4"], id: \.self) { title in
                    Text(title)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .padding(.horizontal, 16)
                }
            }
        }
    }

    private struct DetailPane: View {
        @Environment(\.goatPalette) private var palette
        let threadID: String
        var body: some View {
            VStack(alignment: .leading, spacing: 12) {
                Text("Agent: split-view parity verified on iPad mini, 11 and 13 inch.")
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
            }
            .padding(20)
        }
    }

    private struct InspectorPane: View {
        @Environment(\.goatPalette) private var palette
        var body: some View {
            VStack(alignment: .leading, spacing: 8) {
                Text("Files").font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                Text("apps/mobile-ios/Sources").font(GoatTokens.Typography.mono).foregroundStyle(palette.foregroundMuted.color)
                Spacer()
            }
            .padding(16)
        }
    }

    private func makeView(_ state: AdaptiveWorkspaceState, _ viewport: AdaptiveViewport) -> some View {
        IPadAdaptiveWorkspaceView(
            state: state,
            viewport: viewport,
            accountInitials: "J",
            detailTitle: "Ship Wave 12D iPad chrome",
            needsYouCount: 3,
            onAccountTap: {},
            onNewThread: {},
            sidebarList: { tab in SidebarRows(tab: tab) },
            detail: { id in DetailPane(threadID: id) },
            inspector: { InspectorPane() }
        )
    }

    func testViewBuildsForEveryFormFactor() {
        let state = AdaptiveWorkspaceState()
        state.selectThread("thr-1")
        state.showInspector()
        for viewport in [AdaptiveViewport.iPadMiniPortrait, .iPadMiniLandscape, .iPadPro11Portrait, .iPadPro11Landscape, .iPadPro13Portrait, .iPadPro13Landscape, .iPhone] {
            let renderer = ImageRenderer(content: makeView(state, viewport).frame(width: viewport.width, height: viewport.height))
            renderer.proposedSize = ProposedViewSize(width: viewport.width, height: viewport.height)
            XCTAssertNotNil(renderer.cgImage, "\(viewport)")
        }
        XCTAssertEqual(state.draft(for: "thr-1"), "")
    }

    func testWriteIPadChromeSnapshots() throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write the iPad chrome evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        var written = 0
        for (themeName, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", GoatColorPalette.dark, ColorScheme.dark)] {
            // (name, viewport, inspector, thread selected)
            let shots: [(String, AdaptiveViewport, Bool, Bool)] = [
                ("ipad13-landscape-3col", .iPadPro13Landscape, true, true),
                ("ipad-mini-portrait", .iPadMiniPortrait, false, true),
                ("ipad11-portrait-empty-detail", .iPadPro11Portrait, false, false),
            ]
            for (name, viewport, inspector, selected) in shots {
                let state = AdaptiveWorkspaceState()
                if selected { state.selectThread("thr-1") }
                if inspector { state.showInspector() }
                let view = makeView(state, viewport)
                    .environment(\.goatPalette, palette)
                    .environment(\.colorScheme, scheme)
                    .frame(width: viewport.width, height: viewport.height)
                let renderer = ImageRenderer(content: view)
                renderer.scale = 2
                renderer.proposedSize = ProposedViewSize(width: viewport.width, height: viewport.height)
                let image = try XCTUnwrap(renderer.cgImage, "render failed for \(name)")
                let url = directory.appendingPathComponent("wave12d-\(name)-\(themeName)@2x.png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
                XCTAssertEqual(image.width, Int(viewport.width * 2))
                written += 1
            }
        }
        XCTAssertEqual(written, 6)
    }
}
