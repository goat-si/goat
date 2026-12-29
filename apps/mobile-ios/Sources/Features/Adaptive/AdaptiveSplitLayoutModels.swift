import Observation
import SwiftUI

/// Horizontal size class for the native iPad workspace. Split columns follow this plus the
/// usable width, not the 720pt `GoatTokens` breakpoint.
public enum AdaptiveHorizontalSizeClass: Sendable, Hashable {
    case compact
    case regular
}

/// Viewport the adaptive workspace lays out against. Presets match the RN native iOS path.
public struct AdaptiveViewport: Sendable, Hashable, CustomStringConvertible {
    public var width: CGFloat
    public var height: CGFloat
    public var sizeClass: AdaptiveHorizontalSizeClass
    public var horizontalSafeArea: CGFloat

    public init(
        width: CGFloat,
        height: CGFloat,
        sizeClass: AdaptiveHorizontalSizeClass,
        horizontalSafeArea: CGFloat = 0
    ) {
        self.width = width
        self.height = height
        self.sizeClass = sizeClass
        self.horizontalSafeArea = horizontalSafeArea
    }

    public static let iPadMiniPortrait = AdaptiveViewport(width: 744, height: 1133, sizeClass: .regular)
    public static let iPadMiniLandscape = AdaptiveViewport(width: 1133, height: 744, sizeClass: .regular)
    public static let iPadPro11Portrait = AdaptiveViewport(width: 834, height: 1210, sizeClass: .regular)
    public static let iPadPro11Landscape = AdaptiveViewport(width: 1210, height: 834, sizeClass: .regular)
    public static let iPadPro13Portrait = AdaptiveViewport(width: 1032, height: 1376, sizeClass: .regular)
    public static let iPadPro13Landscape = AdaptiveViewport(width: 1376, height: 1032, sizeClass: .regular)
    public static let iPhone = AdaptiveViewport(width: 402, height: 874, sizeClass: .compact)

    public var description: String {
        "AdaptiveViewport(width: \(width), height: \(height), sizeClass: \(sizeClass), horizontalSafeArea: \(horizontalSafeArea))"
    }
}

/// RN `apps/mobile/src/lib/layout.ts` constants for the native iOS workspace columns.
public enum AdaptiveSplitMetrics {
    public static let sidebarMinWidth: CGFloat = 280
    public static let sidebarMaxWidth: CGFloat = 380
    public static let sidebarWidthRatio: CGFloat = 0.32
    public static let detailMinWidth: CGFloat = 320
    public static let inspectorMinViewportWidth: CGFloat = 820
    public static let auxiliaryPaneMinWidth: CGFloat = 260
    public static let inspectorMinMainWidth: CGFloat = 320
    public static let defaultInspectorFraction: CGFloat = 0.4
    public static let chatContentMaxWidth: CGFloat = 760
    /// #6414: 34pt avatar centered in a 36pt frame, inside a 44pt hit target.
    public static let accountAvatarDiameter: CGFloat = 34
    public static let accountAvatarFrame: CGFloat = 36
    public static let headerHitTarget: CGFloat = GoatTokens.Layout.minTouchTarget
    public static let floatingShadowRadius: CGFloat = 16
    public static let floatingShadowYOffset: CGFloat = 8

    /// `nativeInspectorColumnWidth`: floor 260, cap at 60% of the width and at the width minus
    /// the safe area and the 320pt page minimum.
    public static func nativeInspectorWidth(
        viewportWidth: CGFloat,
        horizontalSafeArea: CGFloat,
        fraction: CGFloat
    ) -> CGFloat {
        let maxWidth = min(
            viewportWidth * 0.6,
            viewportWidth - horizontalSafeArea - inspectorMinMainWidth
        )
        return max(auxiliaryPaneMinWidth, min(maxWidth, viewportWidth * fraction))
    }
}

public struct AdaptivePanePreferences: Equatable, Sendable {
    public var sidebarPreferredVisible: Bool
    public var inspectorPreferredVisible: Bool
    public var inspectorFraction: CGFloat

    public init(
        sidebarPreferredVisible: Bool = true,
        inspectorPreferredVisible: Bool = true,
        inspectorFraction: CGFloat = AdaptiveSplitMetrics.defaultInspectorFraction
    ) {
        self.sidebarPreferredVisible = sidebarPreferredVisible
        self.inspectorPreferredVisible = inspectorPreferredVisible
        self.inspectorFraction = inspectorFraction
    }
}

public enum AdaptiveLayoutVariant: Sendable, Hashable {
    case compact
    case split
}

public enum AdaptiveColumns: Sendable, Hashable {
    case single
    case detail
    case sidebarDetail
    case detailInspector
    case sidebarDetailInspector
}

public enum AdaptiveCompactColumn: Sendable, Hashable {
    case list
    case detail
}

/// Derived column geometry. Selection and drafts stay on `AdaptiveWorkspaceState` so a size-class
/// change cannot reset them.
public struct AdaptiveWorkspaceLayout: Equatable, Sendable {
    public var usesSplitView: Bool
    public var listPaneWidth: CGFloat?
    public var sidebarVisible: Bool
    public var sidebarSuppressedByInspector: Bool
    public var inspectorSupported: Bool
    public var inspectorVisible: Bool
    public var inspectorWidth: CGFloat?
    public var detailWidth: CGFloat

    public init(
        usesSplitView: Bool,
        listPaneWidth: CGFloat?,
        sidebarVisible: Bool,
        sidebarSuppressedByInspector: Bool,
        inspectorSupported: Bool,
        inspectorVisible: Bool,
        inspectorWidth: CGFloat?,
        detailWidth: CGFloat
    ) {
        self.usesSplitView = usesSplitView
        self.listPaneWidth = listPaneWidth
        self.sidebarVisible = sidebarVisible
        self.sidebarSuppressedByInspector = sidebarSuppressedByInspector
        self.inspectorSupported = inspectorSupported
        self.inspectorVisible = inspectorVisible
        self.inspectorWidth = inspectorWidth
        self.detailWidth = detailWidth
    }

    public var variant: AdaptiveLayoutVariant {
        usesSplitView ? .split : .compact
    }

    public var columns: AdaptiveColumns {
        guard usesSplitView else { return .single }
        if sidebarVisible && inspectorVisible { return .sidebarDetailInspector }
        if sidebarVisible { return .sidebarDetail }
        if inspectorVisible { return .detailInspector }
        return .detail
    }

    public var chatContentWidth: CGFloat {
        min(detailWidth, AdaptiveSplitMetrics.chatContentMaxWidth)
    }

    public var sidebarToggleLabel: String {
        sidebarToggleLabel(locale: GoatL10n.activeLocale)
    }

    public func sidebarToggleLabel(locale: Locale) -> String {
        WorkspaceSidebarTogglePresentation.label(sidebarVisible: sidebarVisible, locale: locale)
    }

    /// RN `useWorkspaceSidebarHeaderItem.ts`: the split column uses the maximize glyph while the
    /// sidebar is showing. This layout has no overlay column, so visible means that glyph.
    public var sidebarToggleSymbol: String {
        WorkspaceSidebarTogglePresentation.symbol(sidebarVisible: sidebarVisible)
    }

    /// Native iOS split: regular size class and room for a 280 sidebar plus a 320 detail.
    /// There is no height floor. Compact, Slide Over, and a narrow Stage Manager window stay one column.
    public static func derive(
        viewport: AdaptiveViewport,
        preferences: AdaptivePanePreferences,
        inspectorRequested: Bool
    ) -> AdaptiveWorkspaceLayout {
        let safe = max(CGFloat(0), viewport.horizontalSafeArea)
        let usable = max(CGFloat(0), viewport.width - safe)
        let splitMinimum = AdaptiveSplitMetrics.sidebarMinWidth + AdaptiveSplitMetrics.detailMinWidth
        let usesSplitView = viewport.sizeClass == .regular && usable >= splitMinimum
        guard usesSplitView else {
            return AdaptiveWorkspaceLayout(
                usesSplitView: false,
                listPaneWidth: nil,
                sidebarVisible: false,
                sidebarSuppressedByInspector: false,
                inspectorSupported: false,
                inspectorVisible: false,
                inspectorWidth: nil,
                detailWidth: usable
            )
        }

        // The sidebar ratio uses the full width, including space under the horizontal safe area.
        let listPaneWidth = adaptiveClamp(
            (viewport.width * AdaptiveSplitMetrics.sidebarWidthRatio).rounded(),
            min: AdaptiveSplitMetrics.sidebarMinWidth,
            max: AdaptiveSplitMetrics.sidebarMaxWidth
        )
        let inspectorSupported = viewport.width >= AdaptiveSplitMetrics.inspectorMinViewportWidth
        let inspectorWidth: CGFloat? = inspectorSupported
            ? AdaptiveSplitMetrics.nativeInspectorWidth(
                viewportWidth: viewport.width,
                horizontalSafeArea: safe,
                fraction: preferences.inspectorFraction
            )
            : nil
        let inspectorVisible = inspectorSupported
            && inspectorRequested
            && preferences.inspectorPreferredVisible
        let squeezedDetail = viewport.width - safe - listPaneWidth - (inspectorWidth ?? 0)
        let sidebarSuppressedByInspector = preferences.sidebarPreferredVisible
            && inspectorVisible
            && squeezedDetail < AdaptiveSplitMetrics.detailMinWidth
        let sidebarVisible = preferences.sidebarPreferredVisible && !sidebarSuppressedByInspector
        let detailWidth = usable
            - (sidebarVisible ? listPaneWidth : 0)
            - (inspectorVisible ? (inspectorWidth ?? 0) : 0)
        return AdaptiveWorkspaceLayout(
            usesSplitView: true,
            listPaneWidth: listPaneWidth,
            sidebarVisible: sidebarVisible,
            sidebarSuppressedByInspector: sidebarSuppressedByInspector,
            inspectorSupported: inspectorSupported,
            inspectorVisible: inspectorVisible,
            inspectorWidth: inspectorWidth,
            detailWidth: detailWidth
        )
    }

    public static func isPrimarySidebarPinned(isListRoot: Bool, usesSplitView: Bool) -> Bool {
        isListRoot && !usesSplitView
    }
}

/// Workspace selection, pane preferences, and drafts. Owned here, not in view-local `@State`,
/// so compact and regular transitions keep the same thread and unsent text.
@MainActor
@Observable
public final class AdaptiveWorkspaceState {
    public var selectedTab: WorkspaceTab
    public var selectedThreadID: String?
    public var preferences: AdaptivePanePreferences
    public var inspectorRequested: Bool
    /// True while Settings is the selected destination. The underlying `selectedTab` stays put,
    /// matching RN (`useSelectWorkspaceTab.ts` opens Settings without dispatching `select`).
    public var isSettingsOpen: Bool
    /// Thread currently highlighted as an active iPad Split View drag-and-drop target.
    public var dropTargetedThreadID: String?
    /// Most recent normalized drag-and-drop batch per thread for composer staging/feedback.
    public private(set) var lastDropResultByThread: [String: AdaptiveDropBatchResult]
    private var drafts: [String: String]

    public init(
        selectedTab: WorkspaceTab = .threads,
        selectedThreadID: String? = nil,
        preferences: AdaptivePanePreferences = AdaptivePanePreferences(),
        inspectorRequested: Bool = false
    ) {
        self.selectedTab = selectedTab
        self.selectedThreadID = selectedThreadID
        self.preferences = preferences
        self.inspectorRequested = inspectorRequested
        self.isSettingsOpen = false
        self.dropTargetedThreadID = nil
        self.lastDropResultByThread = [:]
        self.drafts = [:]
    }

    public var isListRoot: Bool {
        selectedThreadID == nil
    }

    public var compactColumn: AdaptiveCompactColumn {
        selectedThreadID == nil ? .list : .detail
    }

    public func layout(for viewport: AdaptiveViewport) -> AdaptiveWorkspaceLayout {
        AdaptiveWorkspaceLayout.derive(
            viewport: viewport,
            preferences: preferences,
            inspectorRequested: inspectorRequested
        )
    }

    public func select(tab: WorkspaceTab) {
        selectedTab = tab
        // A workspace tab closes Settings. RN dispatches `select` only when the tab is not
        // Settings (`useSelectWorkspaceTab.ts:34`) and `selectedNavigationTab` then leaves Settings
        // (`navigation-tab-order.ts:69-76`).
        isSettingsOpen = false
    }

    /// Shows Settings in the primary column. Does not clear the selected thread or tab.
    public func openSettings() {
        isSettingsOpen = true
    }

    /// Opening a thread closes the file inspector, matching `AdaptiveWorkspaceLayout.tsx`.
    public func selectThread(_ threadID: String) {
        selectedThreadID = threadID
        inspectorRequested = false
        updatePreferences { $0.inspectorPreferredVisible = false }
    }

    public func showInspector() {
        inspectorRequested = true
        updatePreferences { $0.inspectorPreferredVisible = true }
    }

    public func toggleInspector() {
        if inspectorRequested && preferences.inspectorPreferredVisible {
            inspectorRequested = false
            updatePreferences { $0.inspectorPreferredVisible = false }
        } else {
            showInspector()
        }
    }

    public func back() {
        selectedThreadID = nil
    }

    public func toggleSidebar(in viewport: AdaptiveViewport) {
        let current = layout(for: viewport)
        if AdaptiveWorkspaceLayout.isPrimarySidebarPinned(
            isListRoot: isListRoot,
            usesSplitView: current.usesSplitView
        ) {
            return
        }
        if current.sidebarSuppressedByInspector {
            inspectorRequested = false
            updatePreferences {
                $0.inspectorPreferredVisible = false
                $0.sidebarPreferredVisible = true
            }
            return
        }
        updatePreferences { $0.sidebarPreferredVisible.toggle() }
    }

    public func draft(for threadID: String) -> String {
        drafts[threadID] ?? ""
    }

    public func setDraft(_ draft: String, for threadID: String) {
        var next = drafts
        next[threadID] = draft
        drafts = next
    }

    public func draftBinding(for threadID: String) -> Binding<String> {
        Binding(
            get: { self.draft(for: threadID) },
            set: { self.setDraft($0, for: threadID) }
        )
    }

    /// Merges dropped text fragments into the thread draft (preserving existing unsent text)
    /// and stores the normalized drop batch for composer attachment staging and feedback.
    public func applyDropBatch(_ result: AdaptiveDropBatchResult, to threadID: String) {
        if !result.insertedTextFragments.isEmpty {
            let joined = result.insertedTextFragments.joined(separator: "\n")
            let existing = draft(for: threadID)
            let updated = existing.isEmpty ? joined : "\(existing)\n\(joined)"
            setDraft(updated, for: threadID)
        }
        var next = lastDropResultByThread
        next[threadID] = result
        lastDropResultByThread = next
    }

    public func clearDropFeedback(for threadID: String) {
        var next = lastDropResultByThread
        next.removeValue(forKey: threadID)
        lastDropResultByThread = next
    }

    private func updatePreferences(_ body: (inout AdaptivePanePreferences) -> Void) {
        var next = preferences
        body(&next)
        preferences = next
    }
}

private func adaptiveClamp(_ value: CGFloat, min lower: CGFloat, max upper: CGFloat) -> CGFloat {
    Swift.min(upper, Swift.max(lower, value))
}

/// Shared symbol and localized Korean/English accessibility copy for the iPad split-view
/// fullscreen / sidebar toggle (1:1 parity with Android `AdaptiveDetailLeadingButton`).
public enum WorkspaceSidebarTogglePresentation {
    public static func symbol(sidebarVisible: Bool) -> String {
        sidebarVisible ? "arrow.up.left.and.arrow.down.right" : "sidebar.left"
    }

    public static func label(sidebarVisible: Bool, locale: Locale) -> String {
        sidebarVisible
            ? GoatL10n.sourceText("Maximize content", ko: "전체 화면", locale: locale)
            : GoatL10n.sourceText("Show sidebar", ko: "사이드바 보기", locale: locale)
    }
}

/// Empty detail copy from RN `WorkspaceEmptyDetail.tsx`. Inbox and Library render a blank column.
public struct AdaptiveEmptyDetailContent: Equatable, Sendable {
    public var symbol: String
    public var title: String
    public var message: String
    public var showsNewThread: Bool

    public init(symbol: String, title: String, message: String, showsNewThread: Bool) {
        self.symbol = symbol
        self.title = title
        self.message = message
        self.showsNewThread = showsNewThread
    }

    public static func make(tab: WorkspaceTab, settingsOpen: Bool) -> AdaptiveEmptyDetailContent? {
        if settingsOpen {
            return AdaptiveEmptyDetailContent(
                symbol: "sidebar.left",
                title: GoatL10n.string(forKey: "adaptive_empty_setting_title", defaultValue: "Select a setting"),
                message: GoatL10n.string(forKey: "adaptive_empty_setting_detail", defaultValue: "Choose a page from the sidebar."),
                showsNewThread: false
            )
        }
        switch tab {
        case .inbox, .library:
            return nil
        case .threads, .bots:
            return AdaptiveEmptyDetailContent(
                symbol: "sidebar.left",
                title: GoatL10n.string(forKey: "adaptive_empty_thread_title", defaultValue: "Select a thread"),
                message: GoatL10n.string(forKey: "adaptive_empty_thread_detail", defaultValue: "Choose a thread from the sidebar or start a new thread."),
                showsNewThread: true
            )
        }
    }
}
