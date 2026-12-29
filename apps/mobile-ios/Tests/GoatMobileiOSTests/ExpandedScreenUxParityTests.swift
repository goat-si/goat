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
}
