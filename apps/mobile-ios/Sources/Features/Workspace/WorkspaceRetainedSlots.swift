import SwiftUI

/// Every visited slot stays mounted so its scroll position, search and view models survive a tab switch
/// (RN `RetainedWorkspaceTab`, `WorkspaceNativeTabs.ios.tsx:76-79,141-143`). Only the active slot is
/// visible, hit-testable and in the accessibility tree.
struct WorkspaceRetainedSlots: View {
    let viewModel: WorkspaceViewModel

    var body: some View {
        let navigator = viewModel.navigator
        ZStack {
            ForEach(WorkspaceTab.allCases) { tab in
                if navigator.isMounted(.tab(tab)) {
                    tabBody(tab)
                        .workspaceSlotVisibility(active: navigator.activeSlot == .tab(tab))
                }
            }
            if navigator.isMounted(.settings) {
                GoatRouteView(route: .settings)
                    .workspaceSlotVisibility(active: navigator.activeSlot == .settings)
            }
        }
    }

    @ViewBuilder
    private func tabBody(_ tab: WorkspaceTab) -> some View {
        switch tab {
        case .bots:
            BotsTabView(workspace: viewModel)
        case .threads:
            ThreadsTabView(workspace: viewModel)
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
    }
}

/// The tab row shared by the iPhone dock and the iPad primary column's bottom bar: glyph over label, the
/// selected slot on a sliding capsule, the Inbox attention dot.
struct WorkspaceTabStrip: View {
    @Environment(\.goatPalette) private var palette
    @Namespace private var pillNamespace
    let slots: [WorkspaceSlot]
    /// `nil` shows no selection (RN's dock while Settings is open).
    let selected: WorkspaceSlot?
    let needsYouCount: Int
    let onSelect: (WorkspaceSlot) -> Void

    var body: some View {
        HStack(spacing: 0) {
            ForEach(slots, id: \.self) { slot in
                let isSelected = selected == slot
                Button {
                    withAnimation(.snappy(duration: 0.22)) { onSelect(slot) }
                } label: {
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
                    }
                    .padding(.vertical, 4)
                    .frame(maxWidth: .infinity, minHeight: 48)
                    .background {
                        if isSelected {
                            Capsule()
                                .fill(RNWorkspaceSurfaces.threadSelected(for: palette))
                                .overlay(
                                    Capsule().strokeBorder(WorkspaceGlassChrome.highlight(for: palette), lineWidth: 0.75)
                                )
                                .shadow(color: Color.black.opacity(RNWorkspaceSurfaces.isDark(palette) ? 0.28 : 0.08), radius: 4, x: 0, y: 1)
                                .matchedGeometryEffect(id: "workspace-tab-strip-pill", in: pillNamespace)
                        }
                    }
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                // One `tab` per slot, labelled with RN's tab name and carrying its selected state; the icon and the text are
                // not elements of their own (`WorkspaceMuseDock.tsx:250-262`).
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(accessibilityLabel(slot))
                .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
            }
        }
        // RN marks the row a tab list and each slot a tab with its selected state (`WorkspaceMuseDock.tsx:217-245`).
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isTabBar)
    }

    private func title(_ slot: WorkspaceSlot) -> String {
        switch slot {
        case .tab(let tab): return tab.title
        case .settings: return "Settings"
        }
    }

    private func accessibilityLabel(_ slot: WorkspaceSlot) -> String {
        if case .tab(let tab) = slot, tab.showsAttentionDot(needsYouCount: needsYouCount) {
            return "\(tab.title), \(needsYouCount) waiting"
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
