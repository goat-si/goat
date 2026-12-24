import SwiftUI

private struct WorkspaceTabActiveKey: EnvironmentKey {
    static let defaultValue: Bool = true
}

public extension EnvironmentValues {
    /// True when the enclosing retained workspace tab is visible to the user (selected slot, and either
    /// on split-view iPad columns or with no pushed phone screen covering the tab). Hidden retained tabs
    /// pause `TimelineView` ticks and background refresh storms while preserving scroll/search state.
    var workspaceTabActive: Bool {
        get { self[WorkspaceTabActiveKey.self] }
        set { self[WorkspaceTabActiveKey.self] = newValue }
    }
}

/// Every visited slot stays mounted so its scroll position, search and view models survive a tab switch
/// (RN `RetainedWorkspaceTab`, `WorkspaceNativeTabs.ios.tsx:76-79,141-143`). Only the active slot is
/// visible, hit-testable and in the accessibility tree.
struct WorkspaceRetainedSlots: View {
    let viewModel: WorkspaceViewModel

    var body: some View {
        let navigator = viewModel.navigator
        let rootUncovered = navigator.usesColumns || navigator.path.isEmpty
        ZStack {
            ForEach(WorkspaceTab.allCases) { tab in
                if navigator.isMounted(.tab(tab)) {
                    let isActive = navigator.activeSlot == .tab(tab)
                    tabBody(tab)
                        .environment(\.workspaceTabActive, isActive && rootUncovered)
                        .workspaceSlotVisibility(active: isActive)
                }
            }
            if navigator.isMounted(.settings) {
                let isActive = navigator.activeSlot == .settings
                GoatRouteView(route: .settings)
                    .environment(\.workspaceTabActive, isActive && rootUncovered)
                    .workspaceSlotVisibility(active: isActive)
            }
        }
    }

    @ViewBuilder
    private func tabBody(_ tab: WorkspaceTab) -> some View {
        switch tab {
        case .bots:
            BotsTabView(workspace: viewModel)
        case .threads:
            ThreadsTabView(workspace: viewModel, viewModel: viewModel.threadsListModel)
        case .inbox:
            InboxTabView(workspace: viewModel)
        case .library:
            LibraryTabView(workspace: viewModel)
        }
    }
}

extension View {
    /// Shows a retained workspace slot only while it is the active one.
    func workspaceSlotVisibility(active: Bool) -> some View {
        opacity(active ? 1 : 0)
            .allowsHitTesting(active)
            .accessibilityHidden(!active)
            .zIndex(active ? 1 : 0)
            .transaction { $0.animation = nil }
    }
}

/// The tab row shared by the iPhone dock and the iPad primary column's bottom bar: glyph over label, the
/// selected slot on a sliding capsule, the Inbox attention dot.
struct WorkspaceTabStrip: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Namespace private var pillNamespace
    let slots: [WorkspaceSlot]
    /// `nil` shows no selection (RN's dock while Settings is open).
    let selected: WorkspaceSlot?
    let needsYouCount: Int
    let onSelect: (WorkspaceSlot) -> Void

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        WorkspaceTabRowLayout {
            ForEach(slots, id: \.self) { slot in
                slotView(slot, isSelected: selected == slot)
            }
        }
        // RN marks the row a tab list and each slot a tab with its selected state (`WorkspaceMuseDock.tsx:217-245`).
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isTabBar)
    }

    /// One `tab` per slot with RN's tab name and its selected state (`WorkspaceMuseDock.tsx:250-262`). A Button shows its
    /// icon and text to accessibility snapshots as children of their own, which the tab-bar trait then announces as more
    /// tabs, so the slot is a single element that ignores its children.
    private func slotView(_ slot: WorkspaceSlot, isSelected: Bool) -> some View {
        let select = { withAnimation(.snappy(duration: 0.22)) { onSelect(slot) } }
        let traits: AccessibilityTraits = isSelected ? [.isButton, .isSelected] : .isButton
        return slotContent(slot, isSelected: isSelected)
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, minHeight: 48)
            .background { selectedPill(isSelected) }
            .contentShape(Capsule())
            .onTapGesture(perform: select)
            .accessibilityRepresentation {
                Button(accessibilityLabel(slot), action: select)
                    .accessibilityAddTraits(traits)
            }
    }

    private func slotContent(_ slot: WorkspaceSlot, isSelected: Bool) -> some View {
        VStack(spacing: 2) {
            ZStack(alignment: .topTrailing) {
                glyph(slot, isSelected: isSelected)
                    .frame(width: 20, height: 20)
                if case .tab(let tab) = slot, tab.showsAttentionDot(needsYouCount: needsYouCount) {
                    Circle()
                        .fill(palette.attention.color)
                        .frame(width: GoatTokens.Layout.attentionDotSize, height: GoatTokens.Layout.attentionDotSize)
                        .offset(x: 8, y: -4)
                }
            }
            Text(title(slot))
                .font(.system(size: 12, weight: isSelected ? .medium : .regular))
                .foregroundStyle(isSelected ? palette.foreground.color : palette.foregroundMuted.color)
                .lineLimit(1)
                // Five German or French tabs in the narrowest list.
                .minimumScaleFactor(0.6)
                // A smaller label is less high, and its icon must not leave the line of the others.
                .frame(height: 15)
                .padding(.horizontal, 1)
        }
    }

    @ViewBuilder
    private func selectedPill(_ isSelected: Bool) -> some View {
        if isSelected {
            Capsule()
                .fill(RNWorkspaceSurfaces.threadSelected(for: palette))
                .overlay(Capsule().strokeBorder(WorkspaceGlassChrome.highlight(for: palette), lineWidth: 0.75))
                .shadow(color: Color.black.opacity(RNWorkspaceSurfaces.isDark(palette) ? 0.28 : 0.08), radius: 4, x: 0, y: 1)
                .matchedGeometryEffect(id: "workspace-tab-strip-pill", in: pillNamespace)
        }
    }

    private func title(_ slot: WorkspaceSlot) -> String {
        switch slot {
        case .tab(let tab): return tab.localizedTitle(locale: effectiveLocale)
        case .settings: return GoatL10n.string(.settingsTitle, locale: effectiveLocale)
        }
    }

    private func accessibilityLabel(_ slot: WorkspaceSlot) -> String {
        if case .tab(let tab) = slot, tab.showsAttentionDot(needsYouCount: needsYouCount) {
            let tabTitle = tab.localizedTitle(locale: effectiveLocale)
            if GoatL10n.isKoreanLocale(effectiveLocale) {
                return "\(tabTitle), \(GoatL10n.format(.adaptivePendingBadge, locale: effectiveLocale, needsYouCount))"
            }
            return "\(tabTitle), \(needsYouCount) waiting"
        }
        return title(slot)
    }

    @ViewBuilder
    private func glyph(_ slot: WorkspaceSlot, isSelected: Bool) -> some View {
        let tint = isSelected ? palette.icon.color : palette.iconMuted.color
        switch slot {
        case .tab(let tab) where tab.usesCustomGoatGlyph:
            GoatBotGlyphView(
                size: 20,
                inkColor: tint,
                eyeColor: isSelected ? RNWorkspaceSurfaces.threadSelected(for: palette) : palette.card.color
            )
        case .tab(let tab):
            Image(systemName: tab.sfSymbolName ?? "circle")
                .font(.system(size: 19, weight: isSelected ? .medium : .regular))
                .foregroundStyle(tint)
        case .settings:
            Image(systemName: "gearshape")
                .font(.system(size: 19, weight: isSelected ? .medium : .regular))
                .foregroundStyle(tint)
        }
    }
}

