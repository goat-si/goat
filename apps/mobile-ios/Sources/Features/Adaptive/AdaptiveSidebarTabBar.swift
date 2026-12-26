import SwiftUI

/// Layout of the floating sidebar tab pill and its New chat circle.
/// Port of `SidebarTabBarLayoutMetrics.compute` in
/// `apps/mobile/modules/goat-native-controls/ios/GoatSidebarTabBarView.swift`.
public struct AdaptiveSidebarTabBarMetrics: Equatable, Sendable {
    public static let minTouchTarget: CGFloat = 44
    public static let pillHeight: CGFloat = 56
    public static let standardComposeSize: CGFloat = 52
    public static let compactComposeSize: CGFloat = 44
    public static let standardComposeGap: CGFloat = 10
    public static let minComposeGap: CGFloat = 4
    public static let standardHorizontalMargin: CGFloat = 12
    public static let minHorizontalMargin: CGFloat = 4
    public static let standardPillInsetX: CGFloat = 6
    public static let minPillInsetX: CGFloat = 2
    public static let pillInsetY: CGFloat = 6
    public static let defaultSpacing: CGFloat = 2
    public static let preferredTabWidth: CGFloat = 54
    /// bots, threads, inbox, library, settings. `WorkspaceSidebarTabs.ios.tsx` appends settings.
    public static let destinationCount: Int = 5

    public var pillFrame: CGRect
    public var composeFrame: CGRect?
    public var showsComposeButton: Bool
    public var pillInsetX: CGFloat
    public var pillInsetY: CGFloat
    public var spacing: CGFloat
    public var tabButtonWidth: CGFloat
    public var tabButtonHeight: CGFloat
    public var contentWidth: CGFloat
    public var scrollEnabled: Bool

    /// `GoatSidebarTabBarView` and `WorkspaceSidebarTabs.ios.tsx` draw no inbox badge.
    /// The count is accepted so existing workspace call sites keep compiling.
    public static func showsInboxBadge(needsYouCount: Int) -> Bool {
        _ = needsYouCount
        return false
    }

    public static func compute(
        boundsWidth: CGFloat,
        boundsHeight: CGFloat,
        safeAreaBottom: CGFloat,
        tabCount: Int,
        showsCompose: Bool
    ) -> AdaptiveSidebarTabBarMetrics {
        let count = CGFloat(max(tabCount, 1))
        let bottomOffset = max(safeAreaBottom, 12) + 8
        let pillY = max(0, boundsHeight - bottomOffset - pillHeight)
        let tabButtonHeight = pillHeight - pillInsetY * 2
        let standardMinWidth = standardMinimumWidth(tabCount: tabCount, showsCompose: showsCompose)
        let effectiveWidth = max(0, boundsWidth).rounded(.down)

        if effectiveWidth >= standardMinWidth {
            return wideMetrics(
                boundsWidth: boundsWidth,
                count: count,
                pillY: pillY,
                tabButtonHeight: tabButtonHeight,
                showsCompose: showsCompose
            )
        }
        return narrowMetrics(
            effectiveWidth: effectiveWidth,
            standardMinWidth: standardMinWidth,
            count: count,
            pillY: pillY,
            tabButtonHeight: tabButtonHeight,
            showsCompose: showsCompose
        )
    }

    func bottomPadding(boundsHeight: CGFloat) -> CGFloat {
        max(0, boundsHeight - pillFrame.maxY)
    }

    func contentClearance(boundsHeight: CGFloat) -> CGFloat {
        max(0, boundsHeight - pillFrame.minY)
    }

    func clusterLeadingAdjustment(boundsWidth: CGFloat) -> CGFloat {
        let clusterMaxX = composeFrame?.maxX ?? pillFrame.maxX
        let clusterWidth = clusterMaxX - pillFrame.minX
        let centeredMinX = (boundsWidth - clusterWidth) / 2
        return pillFrame.minX - centeredMinX
    }

    private static func standardMinimumWidth(tabCount: Int, showsCompose: Bool) -> CGFloat {
        let count = CGFloat(max(tabCount, 1))
        let composeReserve: CGFloat = showsCompose ? (standardComposeSize + standardComposeGap) : 0
        return count * minTouchTarget
            + standardPillInsetX * 2
            + standardHorizontalMargin * 2
            + composeReserve
    }

    private static func wideMetrics(
        boundsWidth: CGFloat,
        count: CGFloat,
        pillY: CGFloat,
        tabButtonHeight: CGFloat,
        showsCompose: Bool
    ) -> AdaptiveSidebarTabBarMetrics {
        let pillInsetX = standardPillInsetX
        let composeSize = standardComposeSize
        let composeGap = standardComposeGap
        let availableWidth = max(0, boundsWidth - standardHorizontalMargin * 2)
        let reservedForCompose: CGFloat = showsCompose ? (composeSize + composeGap) : 0
        let maxPillWidth = max(0, availableWidth - reservedForCompose)
        let minWidthWithSpacing =
            count * minTouchTarget + pillInsetX * 2 + max(0, count - 1) * defaultSpacing
        let spacing: CGFloat = minWidthWithSpacing <= maxPillWidth ? defaultSpacing : 0
        let minPillWidth = count * minTouchTarget + pillInsetX * 2 + max(0, count - 1) * spacing
        let preferredPillWidth =
            count * preferredTabWidth + pillInsetX * 2 + max(0, count - 1) * spacing
        let pillWidth = min(maxPillWidth, max(min(minPillWidth, maxPillWidth), preferredPillWidth))
        let totalWidth = pillWidth + reservedForCompose
        let startX = max(standardHorizontalMargin, ((boundsWidth - totalWidth) / 2).rounded(.down))
        let pillFrame = CGRect(x: startX, y: pillY, width: pillWidth, height: pillHeight)
        let composeFrame: CGRect? = showsCompose
            ? CGRect(
                x: pillFrame.maxX + composeGap,
                y: pillFrame.midY - composeSize / 2,
                width: composeSize,
                height: composeSize
            )
            : nil
        let innerWidth = max(0, pillWidth - pillInsetX * 2 - max(0, count - 1) * spacing)
        return AdaptiveSidebarTabBarMetrics(
            pillFrame: pillFrame,
            composeFrame: composeFrame,
            showsComposeButton: showsCompose,
            pillInsetX: pillInsetX,
            pillInsetY: pillInsetY,
            spacing: spacing,
            tabButtonWidth: innerWidth / count,
            tabButtonHeight: tabButtonHeight,
            contentWidth: pillWidth,
            scrollEnabled: false
        )
    }

    private static func narrowMetrics(
        effectiveWidth: CGFloat,
        standardMinWidth: CGFloat,
        count: CGFloat,
        pillY: CGFloat,
        tabButtonHeight: CGFloat,
        showsCompose: Bool
    ) -> AdaptiveSidebarTabBarMetrics {
        var deficit = max(0, standardMinWidth - effectiveWidth)
        let marginCut = min(standardHorizontalMargin - minHorizontalMargin, (deficit / 2).rounded(.up))
        let horizontalMargin = standardHorizontalMargin - marginCut
        deficit = max(0, deficit - marginCut * 2)

        let insetCut = min(standardPillInsetX - minPillInsetX, (deficit / 2).rounded(.up))
        let pillInsetX = standardPillInsetX - insetCut
        deficit = max(0, deficit - insetCut * 2)

        var composeGap = standardComposeGap
        var composeSize = standardComposeSize
        if showsCompose {
            let gapCut = min(standardComposeGap - minComposeGap, deficit.rounded(.up))
            composeGap -= gapCut
            deficit = max(0, deficit - gapCut)
            let sizeCut = min(standardComposeSize - compactComposeSize, deficit.rounded(.up))
            composeSize -= sizeCut
        }

        let availableWidth = max(0, effectiveWidth - horizontalMargin * 2)
        let minSingleTabPill = minTouchTarget + pillInsetX * 2
        let canShowCompose =
            showsCompose && (availableWidth - (composeSize + composeGap) >= minSingleTabPill)
        let reservedForCompose: CGFloat = canShowCompose ? (composeSize + composeGap) : 0
        let maxPillWidth = max(0, availableWidth - reservedForCompose)
        let requiredPillWidth = count * minTouchTarget + pillInsetX * 2
        let scrollEnabled = requiredPillWidth > maxPillWidth
        let pillWidth = scrollEnabled
            ? maxPillWidth
            : min(maxPillWidth, max(requiredPillWidth, count * preferredTabWidth + pillInsetX * 2))
        let contentWidth = scrollEnabled ? requiredPillWidth : pillWidth
        let tabButtonWidth = scrollEnabled
            ? minTouchTarget
            : max(minTouchTarget, (pillWidth - pillInsetX * 2) / count)
        let totalWidth = pillWidth + reservedForCompose
        let startX = max(horizontalMargin, ((effectiveWidth - totalWidth) / 2).rounded(.down))
        let pillFrame = CGRect(x: startX, y: pillY, width: pillWidth, height: pillHeight)
        let composeFrame: CGRect? = canShowCompose
            ? CGRect(
                x: pillFrame.maxX + composeGap,
                y: pillFrame.midY - composeSize / 2,
                width: composeSize,
                height: composeSize
            )
            : nil
        return AdaptiveSidebarTabBarMetrics(
            pillFrame: pillFrame,
            composeFrame: composeFrame,
            showsComposeButton: canShowCompose,
            pillInsetX: pillInsetX,
            pillInsetY: pillInsetY,
            spacing: 0,
            tabButtonWidth: tabButtonWidth,
            tabButtonHeight: tabButtonHeight,
            contentWidth: contentWidth,
            scrollEnabled: scrollEnabled
        )
    }
}

struct AdaptiveFloatingChromeModifier<S: InsettableShape>: ViewModifier {
    let shape: S

    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme

    func body(content: Content) -> some View {
        chromed(content)
    }

    @ViewBuilder
    private func chromed(_ content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            content.glassEffect(.regular.interactive(), in: shape)
        } else {
            material(content)
        }
        #else
        material(content)
        #endif
    }

    private func material(_ content: Content) -> some View {
        content
            .background(.ultraThinMaterial, in: shape)
            .overlay {
                shape.strokeBorder(specularGradient, lineWidth: 1)
            }
            .shadow(
                color: shadowColor,
                radius: AdaptiveSplitMetrics.floatingShadowRadius,
                x: 0,
                y: AdaptiveSplitMetrics.floatingShadowYOffset
            )
    }

    private var shadowColor: Color {
        let ink = colorScheme == .dark ? palette.primaryForeground.color : palette.foreground.color
        let opacity = colorScheme == .dark ? 0.35 : 0.10
        return ink.opacity(opacity)
    }

    private var specularGradient: LinearGradient {
        LinearGradient(
            colors: [
                palette.foreground.color.opacity(colorScheme == .dark ? 0.28 : 0.42),
                palette.border.color.opacity(0.55),
                palette.border.color.opacity(0.22),
            ],
            startPoint: .top,
            endPoint: .bottom
        )
    }
}

/// Icon tab pill plus the New chat circle. Symbols and labels match
/// `NAVIGATION_TAB_ICONS` (`navigation-tabs.ts:19-24`) and `GoatSidebarTabBarView` tab symbols.
struct AdaptiveSidebarTabBar: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    let boundsWidth: CGFloat
    let boundsHeight: CGFloat
    let safeAreaBottom: CGFloat
    let selectedTab: WorkspaceTab
    let settingsOpen: Bool
    let showsCompose: Bool
    /// Retained for call-site compatibility. The RN bar does not draw it.
    let needsYouCount: Int
    let onSelect: (WorkspaceTab) -> Void
    let onOpenSettings: () -> Void
    let onCompose: () -> Void

    var body: some View {
        let metrics = AdaptiveSidebarTabBarMetrics.compute(
            boundsWidth: boundsWidth,
            boundsHeight: boundsHeight,
            safeAreaBottom: safeAreaBottom,
            tabCount: AdaptiveSidebarTabBarMetrics.destinationCount,
            showsCompose: showsCompose
        )
        glassGrouped {
            HStack(alignment: .center, spacing: composeGap(metrics)) {
                pill(metrics)
                if let compose = metrics.composeFrame, metrics.showsComposeButton {
                    composeButton(size: compose.width)
                }
            }
        }
        .padding(.bottom, metrics.bottomPadding(boundsHeight: boundsHeight))
        .offset(x: metrics.clusterLeadingAdjustment(boundsWidth: boundsWidth))
        .accessibilityElement(children: .contain)
    }

    private func composeGap(_ metrics: AdaptiveSidebarTabBarMetrics) -> CGFloat {
        guard let compose = metrics.composeFrame, metrics.showsComposeButton else { return 0 }
        return max(0, compose.minX - metrics.pillFrame.maxX)
    }

    @ViewBuilder
    private func glassGrouped<V: View>(@ViewBuilder content: () -> V) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            GlassEffectContainer(content: content)
        } else {
            content()
        }
        #else
        content()
        #endif
    }

    private func pill(_ metrics: AdaptiveSidebarTabBarMetrics) -> some View {
        let row = HStack(spacing: metrics.spacing) {
            ForEach(AdaptiveSidebarTabItem.allCases) { item in
                tabButton(item, metrics: metrics)
            }
        }
        .padding(.horizontal, metrics.pillInsetX)
        return Group {
            if metrics.scrollEnabled {
                ScrollView(.horizontal, showsIndicators: false) {
                    row.frame(minWidth: metrics.contentWidth)
                }
            } else {
                row
            }
        }
        .frame(width: metrics.pillFrame.width, height: metrics.pillFrame.height)
        .modifier(AdaptiveFloatingChromeModifier(shape: Capsule()))
    }

    private func tabButton(_ item: AdaptiveSidebarTabItem, metrics: AdaptiveSidebarTabBarMetrics) -> some View {
        let selected = isSelected(item)
        return Button {
            activate(item)
        } label: {
            Image(systemName: selected ? (item.selectedSymbolName ?? item.symbolName) : item.symbolName)
                .font(.system(size: 22, weight: selected ? .semibold : .regular))
                .foregroundStyle(selected ? palette.primary.color : palette.iconMuted.color)
                .frame(width: metrics.tabButtonWidth, height: metrics.tabButtonHeight)
                .background(selected ? palette.rowSelected.color : Color.clear, in: Capsule())
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityLabel(for: item))
        .accessibilityIdentifier("workspace-tab-" + item.rawValue)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func composeButton(size: CGFloat) -> some View {
        Button(action: onCompose) {
            Image(systemName: "square.and.pencil")
                .font(.system(size: 22, weight: .medium))
                .foregroundStyle(palette.primary.color)
                .frame(width: size, height: size)
                .modifier(AdaptiveFloatingChromeModifier(shape: Circle()))
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatL10n.string(forKey: "bots_new_chat", defaultValue: "New chat", locale: effectiveLocale))
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private func isSelected(_ item: AdaptiveSidebarTabItem) -> Bool {
        if settingsOpen { return item == .settings }
        return item.workspaceTab == selectedTab
    }

    private func activate(_ item: AdaptiveSidebarTabItem) {
        if item == .settings {
            onOpenSettings()
        } else if let tab = item.workspaceTab {
            onSelect(tab)
        }
    }

    private func accessibilityLabel(for item: AdaptiveSidebarTabItem) -> String {
        if item == .inbox, AdaptiveSidebarTabBarMetrics.showsInboxBadge(needsYouCount: needsYouCount) {
            return item.title(locale: effectiveLocale) + ", " + String(needsYouCount)
        }
        return item.title(locale: effectiveLocale)
    }
}

private enum AdaptiveSidebarTabItem: String, CaseIterable, Identifiable {
    case bots
    case threads
    case inbox
    case library
    case settings

    var id: String { rawValue }

    func title(locale: Locale) -> String {
        workspaceTab?.localizedTitle(locale: locale) ?? GoatL10n.string(.settingsTitle, locale: locale)
    }

    /// `GoatSidebarTabBarView` tab symbols, inbox selected image `tray.fill`.
    var symbolName: String {
        switch self {
        case .bots: "bubble.left.and.bubble.right"
        case .threads: "text.alignleft"
        case .inbox: "tray"
        case .library: "square.grid.2x2"
        case .settings: "gearshape"
        }
    }

    var selectedSymbolName: String? {
        self == .inbox ? "tray.fill" : nil
    }

    var workspaceTab: WorkspaceTab? {
        WorkspaceTab(rawValue: rawValue)
    }
}
