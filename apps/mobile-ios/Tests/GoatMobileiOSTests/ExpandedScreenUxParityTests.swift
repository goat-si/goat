import Foundation
import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#endif
#if canImport(ImageIO)
import ImageIO
#endif
@testable import GoatMobileiOSCore

/// Regression and visual-parity tests for iPad expanded-screen UX & Android 1:1 parity:
/// 1. Dynamic sidebar/fullscreen toggle symbol + natural Korean ("전체 화면"/"사이드바 보기") & 9-locale labels.
/// 2. Back button policy: hides only at split-view detail root (never on nested routes, iPhone Plus/Max landscape,
///    or presented modal stacks).
/// 3. Empty detail root hides Maximize button; transient `lateAnswer` never inverts user toggle intent.
/// 4. Narrow 280pt sidebar ergonomics: `PinnedBotsLayout` steps down to 2/row, `WorkspaceTabHeaderLayout` folds
///    extra actions below 320pt (except while search is open), and `ThreadReviewAuxiliaryPolicy` requires >= 820pt.
/// 5. Headless Light & Dark renders using real shipped iOS views (`WorkspaceTabHeader`, `WorkspaceMachinePill`,
///    `ThreadsFilterRow`, `PinnedBotsStrip`, `WorkspaceEmptyDetail`, `WorkspaceSidebarTogglePresentation`).
final class ExpandedScreenUxParityTests: XCTestCase {
    func testAdaptiveLayoutToggleLabelsRespectKoreanAndAllShippedLocales() {
        let expanded = AdaptiveWorkspaceLayout.derive(
            viewport: .iPadPro11Portrait,
            preferences: AdaptivePanePreferences(sidebarPreferredVisible: true),
            inspectorRequested: false
        )
        let collapsed = AdaptiveWorkspaceLayout.derive(
            viewport: .iPadPro11Portrait,
            preferences: AdaptivePanePreferences(sidebarPreferredVisible: false),
            inspectorRequested: false
        )

        XCTAssertEqual(expanded.sidebarToggleSymbol, "arrow.up.left.and.arrow.down.right")
        XCTAssertEqual(collapsed.sidebarToggleSymbol, "sidebar.left")

        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")
        XCTAssertEqual(expanded.sidebarToggleLabel(locale: ko), "전체 화면")
        XCTAssertEqual(collapsed.sidebarToggleLabel(locale: ko), "사이드바 보기")
        XCTAssertEqual(expanded.sidebarToggleLabel(locale: en), "Maximize content")
        XCTAssertEqual(collapsed.sidebarToggleLabel(locale: en), "Show sidebar")

        // Verify all non-English locales have real translations for "Show sidebar" (never raw English fallback).
        for code in ["de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] {
            let loc = Locale(identifier: code)
            XCTAssertNotEqual(
                WorkspaceSidebarTogglePresentation.label(sidebarVisible: false, locale: loc),
                "Show sidebar",
                "Locale \(code) must translate 'Show sidebar'"
            )
        }
    }

    func testPinnedBotsPerRowAdaptsToNarrow280ptSidebar() {
        XCTAssertEqual(PinnedBotsLayout.resolvedPerRow(availableWidth: 248, isAccessibilitySize: false), 2)
        XCTAssertEqual(PinnedBotsLayout.resolvedPerRow(availableWidth: 348, isAccessibilitySize: false), 3)
        XCTAssertEqual(PinnedBotsLayout.resolvedPerRow(availableWidth: 348, isAccessibilitySize: true), 2)
    }

    func testPadThreadBackButtonHiddenOnlyAtUnobstructedSplitRoot() {
        // iPad split root: hide Back (Maximize / Show sidebar leads).
        XCTAssertTrue(ThreadDetailBackPolicy.hidesBackButton(usesColumns: true, hasModalPresentation: false, pathCount: 1))
        // Nested route on iPad split (side chat / linked thread): keep Back.
        XCTAssertFalse(ThreadDetailBackPolicy.hidesBackButton(usesColumns: true, hasModalPresentation: false, pathCount: 2))
        // Modal/sheet presentation over iPad split: keep Back.
        XCTAssertFalse(ThreadDetailBackPolicy.hidesBackButton(usesColumns: true, hasModalPresentation: true, pathCount: 1))
        // iPhone Plus / Pro Max landscape (usesColumns == false even if regular): keep Back!
        XCTAssertFalse(ThreadDetailBackPolicy.hidesBackButton(usesColumns: false, hasModalPresentation: false, pathCount: 1))
        XCTAssertFalse(ThreadDetailBackPolicy.hidesBackButton(usesColumns: false, hasModalPresentation: false, pathCount: 2))
    }

    func testPadShellSidebarTogglePolicyHidesMaximizeAtEmptyRootAndRespectsEffectiveVisibility() {
        // Empty detail root with sidebar visible -> hide Maximize button (matches Android isListPinned).
        XCTAssertFalse(WorkspacePadSidebarTogglePolicy.showsToolbarButton(isListRoot: true, sidebarVisible: true))
        // Empty detail root if sidebar somehow hidden -> keep Show sidebar so user is never stranded.
        XCTAssertTrue(WorkspacePadSidebarTogglePolicy.showsToolbarButton(isListRoot: true, sidebarVisible: false))
        // Open detail page -> always show Maximize (when visible) or Show sidebar (when hidden).
        XCTAssertTrue(WorkspacePadSidebarTogglePolicy.showsToolbarButton(isListRoot: false, sidebarVisible: true))
        XCTAssertTrue(WorkspacePadSidebarTogglePolicy.showsToolbarButton(isListRoot: false, sidebarVisible: false))

        // Next visibility follows what is currently shown so transient lateAnswer never inverts tap intent.
        XCTAssertEqual(
            WorkspacePadSidebarTogglePolicy.nextState(currentlyShown: true, suppressedByInspector: false),
            .init(visibility: .detailOnly, clearsInspector: false)
        )
        XCTAssertEqual(
            WorkspacePadSidebarTogglePolicy.nextState(currentlyShown: false, suppressedByInspector: false),
            .init(visibility: WorkspaceSidebarChoice.visible, clearsInspector: false)
        )
        XCTAssertEqual(
            WorkspacePadSidebarTogglePolicy.nextState(currentlyShown: false, suppressedByInspector: true),
            .init(visibility: WorkspaceSidebarChoice.visible, clearsInspector: true)
        )
    }

    func testWorkspaceTabHeaderFoldsExtraActionsOnlyBelow320ptAndNotWhileSearching() {
        // 280pt iPad portrait sidebar with 2 extra actions (Search + Connect Apps) -> folds into "...".
        XCTAssertTrue(WorkspaceTabHeaderLayout.foldsExtraActions(containerWidth: 280, extraActionCount: 2, allowFolding: true))
        // While search is open -> never trap Cancel (xmark) inside "...".
        XCTAssertFalse(WorkspaceTabHeaderLayout.foldsExtraActions(containerWidth: 280, extraActionCount: 2, allowFolding: false))
        // 390pt iPhone (even with long machine name) -> never folds prematurely.
        XCTAssertFalse(WorkspaceTabHeaderLayout.foldsExtraActions(containerWidth: 390, extraActionCount: 2, allowFolding: true))
        // 380pt wide iPad landscape sidebar -> stays unfolded.
        XCTAssertFalse(WorkspaceTabHeaderLayout.foldsExtraActions(containerWidth: 380, extraActionCount: 2, allowFolding: true))
        // Fewer than 2 extra actions -> never folds.
        XCTAssertFalse(WorkspaceTabHeaderLayout.foldsExtraActions(containerWidth: 280, extraActionCount: 1, allowFolding: true))
    }

    func testReviewAuxiliaryPaneRequiresInspectorMinWidth() {
        XCTAssertFalse(
            ThreadReviewAuxiliaryPolicy.supportsAuxiliaryPane(
                isSplitView: true,
                horizontalRegular: true,
                viewportWidth: 744
            )
        )
        XCTAssertTrue(
            ThreadReviewAuxiliaryPolicy.supportsAuxiliaryPane(
                isSplitView: true,
                horizontalRegular: true,
                viewportWidth: 834
            )
        )
        XCTAssertFalse(
            ThreadReviewAuxiliaryPolicy.supportsAuxiliaryPane(
                isSplitView: false,
                horizontalRegular: false,
                viewportWidth: 390
            )
        )
    }

    @MainActor
    func testHeadlessShippedIPadSurfacesRenderCleanlyLightAndDark() async throws {
        let outputDir = ProcessInfo.processInfo.environment["GOAT_EXPANDED_RENDER_DIR"]
        let snapshot = try await PreviewGoatCoreClient().loadWorkspaceSnapshot()
        let machines = snapshot.machines
        let sampleBots: [(entry: BotRosterEntry, bot: BotRosterItem)] = Array(snapshot.bots.prefix(3).enumerated()).map { idx, bot in
            (
                BotRosterEntry(id: bot.id, kind: idx == 0 ? .main : .member, machineID: bot.machineID),
                bot
            )
        }
        let ko = Locale(identifier: "ko")

        let cases: [(name: String, width: CGFloat, height: CGFloat, sidebarVisible: Bool, showBotsSidebar: Bool)] = [
            ("ios-ipad-portrait-834-split", 834, 1194, true, false),
            ("ios-ipad-portrait-834-bots-split", 834, 1194, true, true),
            ("ios-ipad-portrait-834-fullscreen", 834, 1194, false, false),
            ("ios-ipad-landscape-1210-split", 1210, 834, true, false),
            ("ios-ipad-landscape-1210-fullscreen", 1210, 834, false, false),
        ]

        for (schemeName, scheme, palette) in [
            ("light", ColorScheme.light, GoatColorPalette.light),
            ("dark", ColorScheme.dark, GoatColorPalette.dark),
        ] {
            for item in cases {
                let sidebarWidth = WorkspaceInspectorLayout.listPaneWidth(viewportWidth: item.width)
                let view = HStack(spacing: 0) {
                    if item.sidebarVisible {
                        VStack(spacing: 0) {
                            if item.showBotsSidebar {
                                WorkspaceTabHeader(
                                    accountInitials: "J",
                                    trailingSymbol: "plus",
                                    trailingAccessibilityLabel: "New bot",
                                    extraActions: [
                                        WorkspaceTabHeaderAction(id: "search", glyph: .symbol("magnifyingglass"), accessibilityLabel: "Search", action: {}),
                                        WorkspaceTabHeaderAction(id: "connect", glyph: .plug, accessibilityLabel: "Connect apps", showsDot: true, action: {}),
                                    ],
                                    allowExtraActionFolding: true,
                                    centerAlignment: .leading,
                                    onAccountTap: {},
                                    onTrailingTap: {}
                                ) {
                                    WorkspaceMachinePill(
                                        machine: nil,
                                        machines: machines,
                                        selectedMachineName: nil,
                                        selectedMachineID: nil,
                                        needsYouCount: 0,
                                        isActive: false,
                                        style: .compact,
                                        onTap: {}
                                    )
                                }
                                PinnedBotsStrip(
                                    bots: sampleBots,
                                    onlyBot: false,
                                    status: { _, _ in BotStatusLine(needsYou: false, working: false, subtitle: "Idle") },
                                    actions: { _ in BotRowActions() },
                                    onOpen: { _ in },
                                    onUnpin: { _ in },
                                    onHide: { _ in }
                                )
                                .padding(.horizontal, 16)
                                Spacer(minLength: 0)
                            } else {
                                WorkspaceTabHeader(
                                    accountInitials: "J",
                                    trailingSymbol: "magnifyingglass",
                                    trailingAccessibilityLabel: "Search",
                                    onAccountTap: {},
                                    onTrailingTap: {}
                                ) {
                                    Text("GOAT").font(GoatTokens.Typography.headerTitle).foregroundStyle(palette.foreground.color)
                                }
                                ThreadsFilterRow(
                                    machines: machines,
                                    selectedMachineName: nil,
                                    needsYouCount: 0,
                                    terminalsCount: 1,
                                    showsTerminalsChip: true,
                                    terminalsSelected: false,
                                    projects: [],
                                    selectedProject: nil,
                                    selectedProjectLabel: nil,
                                    showsReset: false,
                                    onMachines: {},
                                    onToggleTerminals: {},
                                    onSelectProject: { _ in },
                                    onReset: {},
                                    sort: nil,
                                    byProject: nil
                                )
                                Spacer(minLength: 0)
                            }
                            WorkspaceTabStrip(
                                slots: WorkspaceTab.allCases.map { .tab($0) } + [.settings],
                                selected: .tab(item.showBotsSidebar ? .bots : .threads),
                                needsYouCount: 2,
                                onSelect: { _ in }
                            )
                            .padding(7)
                            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 30, style: .continuous))
                            .padding(.horizontal, 12)
                            .padding(.bottom, 12)
                        }
                        .frame(width: sidebarWidth, height: item.height)
                        .background(palette.screen.color)

                        Rectangle()
                            .fill(palette.hairlineColor)
                            .frame(width: GoatTokens.Layout.hairlineWidth)
                    }

                    VStack(spacing: 0) {
                        if !item.showBotsSidebar {
                            HStack(spacing: 8) {
                                Image(systemName: WorkspaceSidebarTogglePresentation.symbol(sidebarVisible: item.sidebarVisible))
                                    .font(.body.weight(.medium))
                                    .foregroundStyle(palette.icon.color)
                                    .frame(width: 38, height: 38)
                                    .background(palette.card.color, in: Circle())
                                    .accessibilityLabel(WorkspaceSidebarTogglePresentation.label(sidebarVisible: item.sidebarVisible, locale: ko))
                                Text("GOAT2GOAT")
                                    .font(GoatTokens.Typography.headerTitle)
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                                Spacer(minLength: 0)
                            }
                            .padding(.horizontal, 12)
                            .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
                        }

                        if item.showBotsSidebar {
                            WorkspaceEmptyDetail(slot: .tab(.bots), onStartNewTask: {})
                        } else {
                            VStack(alignment: .leading, spacing: 14) {
                                Text("GOAT 2 expanded-screen detail column (760pt max centered)")
                                    .font(.body)
                                    .foregroundStyle(palette.foreground.color)
                                Spacer(minLength: 0)
                                HStack {
                                    Text("무엇이든 물어보세요")
                                        .font(.body)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                    Spacer()
                                }
                                .padding(.horizontal, 16)
                                .padding(.vertical, 12)
                                .background(palette.screen.color, in: Capsule())
                                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: 1))
                            }
                            .padding(16)
                            .frame(maxWidth: AdaptiveSplitMetrics.chatContentMaxWidth, maxHeight: .infinity)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(palette.card.color)
                }
                .frame(width: item.width, height: item.height)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.locale, ko)

                let image: CGImage
                #if canImport(AppKit) && !targetEnvironment(macCatalyst)
                let host = NSHostingView(rootView: view)
                host.frame = CGRect(x: 0, y: 0, width: item.width, height: item.height)
                host.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
                host.layoutSubtreeIfNeeded()
                let rep = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds), "bitmap rep \(item.name)-\(schemeName)")
                host.cacheDisplay(in: host.bounds, to: rep)
                image = try XCTUnwrap(rep.cgImage, "cgImage \(item.name)-\(schemeName)")
                #else
                let renderer = ImageRenderer(content: view)
                renderer.scale = 1
                image = try XCTUnwrap(renderer.cgImage, "render \(item.name)-\(schemeName)")
                #endif
                XCTAssertGreaterThan(image.width, 0)
                XCTAssertGreaterThan(image.height, 0)

                #if canImport(ImageIO)
                if let dir = outputDir, !dir.isEmpty {
                    let dirURL = URL(fileURLWithPath: dir)
                    try FileManager.default.createDirectory(at: dirURL, withIntermediateDirectories: true)
                    let fileURL = dirURL.appendingPathComponent("\(item.name)-\(schemeName).png")
                    let dest = try XCTUnwrap(CGImageDestinationCreateWithURL(fileURL as CFURL, "public.png" as CFString, 1, nil))
                    CGImageDestinationAddImage(dest, image, nil)
                    XCTAssertTrue(CGImageDestinationFinalize(dest))
                }
                #endif
            }
        }
    }
}
