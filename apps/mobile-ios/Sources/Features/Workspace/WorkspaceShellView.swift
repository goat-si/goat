import SwiftUI

/// Adaptive 4-tab workspace shell:
/// - Compact width (`< 720pt`): floating neutral dock (`29pt` radius) with `Bots`, `Threads`, `Inbox`, `Library`.
/// - Regular / iPad width (`>= 720pt`): `NavigationSplitView` sidebar + primary column + thread detail column.
public struct WorkspaceShellView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable public var viewModel: WorkspaceViewModel

    public init(viewModel: WorkspaceViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        let palette = GoatColorPalette.resolved(for: colorScheme)
        GeometryReader { proxy in
            let useSplitView = proxy.size.width >= GoatTokens.Layout.iPadSplitBreakpoint
            Group {
                if useSplitView {
                    iPadSplitShell(palette: palette)
                } else {
                    iPhoneCompactShell(palette: palette)
                }
            }
            .background(palette.screen.color.ignoresSafeArea())
        }
        .sheet(isPresented: $viewModel.isPairingSheetPresented) {
            PairingSheetView(
                viewModel: PairingViewModel(
                    client: viewModel.client,
                    identity: viewModel.identity
                ),
                onPaired: {
                    Task { await viewModel.refresh() }
                }
            )
        }
        .confirmationDialog(
            "Switch Machine",
            isPresented: $viewModel.isMachinePickerPresented,
            titleVisibility: .visible
        ) {
            if let machines = viewModel.snapshot?.machines {
                ForEach(machines) { machine in
                    Button("\(machine.name) (\(machine.transportLabel))") {
                        Task { await viewModel.selectMachine(id: machine.id) }
                    }
                }
            }
            Button("Pair new machine") {
                viewModel.presentPairing()
            }
            Button("Cancel", role: .cancel) {}
        }
        .task {
            if case .idle = viewModel.loadState {
                await viewModel.refresh()
            }
        }
    }

    // MARK: - iPhone Compact Shell (< 720pt)

    private func iPhoneCompactShell(palette: GoatColorPalette) -> some View {
        NavigationStack {
            ZStack(alignment: .bottom) {
                VStack(spacing: 0) {
                    tabContent(palette: palette)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .padding(.bottom, 74)

                floatingGlassDock(palette: palette)
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.bottom, 10)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationDestination(item: $viewModel.selectedThreadID) { threadID in
                ThreadDetailView(
                    viewModel: ThreadDetailViewModel(
                        threadID: threadID,
                        client: viewModel.client
                    )
                )
            }
        }
    }

    private func floatingGlassDock(palette: GoatColorPalette) -> some View {
        HStack(spacing: 4) {
            ForEach(WorkspaceTab.allCases) { tab in
                let isSelected = viewModel.selectedTab == tab
                Button {
                    viewModel.selectedTab = tab
                } label: {
                    VStack(spacing: 3) {
                        ZStack(alignment: .topTrailing) {
                            tabGlyph(for: tab, isSelected: isSelected, palette: palette)
                                .frame(width: 22, height: 22)

                            if tab.showsAttentionDot(needsYouCount: viewModel.needsYouCount) {
                                Circle()
                                    .fill(palette.attention.color)
                                    .frame(
                                        width: GoatTokens.Layout.attentionDotSize,
                                        height: GoatTokens.Layout.attentionDotSize
                                    )
                                    .overlay(
                                        Circle()
                                            .strokeBorder(palette.card.color, lineWidth: 1.5)
                                    )
                                    .offset(x: 4, y: -2)
                            }
                        }
                        Text(tab.title)
                            .font(.system(size: 11, weight: isSelected ? .semibold : .medium))
                            .foregroundStyle(
                                isSelected ? palette.primary.color : palette.foregroundMuted.color
                            )
                            .lineLimit(1)
                    }
                    .frame(maxWidth: .infinity)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .padding(.vertical, 6)
                    .background(
                        isSelected
                            ? palette.groupedCard.color
                            : Color.clear
                    )
                    .clipShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(tabAccessibilityLabel(tab))
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(.ultraThinMaterial)
        .background(palette.card.color.opacity(0.86))
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.floatingDock, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.floatingDock, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    // MARK: - iPad Adaptive Split Shell (>= 720pt)

    private func iPadSplitShell(palette: GoatColorPalette) -> some View {
        NavigationSplitView {
            List(WorkspaceTab.allCases, selection: Binding(
                get: { viewModel.selectedTab },
                set: { if let next = $0 { viewModel.selectedTab = next } }
            )) { tab in
                HStack(spacing: 12) {
                    tabGlyph(for: tab, isSelected: viewModel.selectedTab == tab, palette: palette)
                        .frame(width: 20, height: 20)
                    Text(tab.title)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                    Spacer()
                    if tab.showsAttentionDot(needsYouCount: viewModel.needsYouCount) {
                        HStack(spacing: 6) {
                            Circle()
                                .fill(palette.attention.color)
                                .frame(
                                    width: GoatTokens.Layout.attentionDotSize,
                                    height: GoatTokens.Layout.attentionDotSize
                                )
                            Text("\(viewModel.needsYouCount)")
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(palette.attention.color)
                                .goatTabularDigits()
                        }
                    }
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .tag(tab)
            }
            .navigationTitle(viewModel.identity.displayName)
        } content: {
            tabContent(palette: palette)
                .background(palette.screen.color)
        } detail: {
            if let threadID = viewModel.selectedThreadID {
                ThreadDetailView(
                    viewModel: ThreadDetailViewModel(
                        threadID: threadID,
                        client: viewModel.client
                    )
                )
            } else {
                VStack(spacing: 10) {
                    Image(systemName: "text.alignleft")
                        .font(.system(size: 28, weight: .regular))
                        .foregroundStyle(palette.iconMuted.color)
                    Text("Select a thread")
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text("Choose a thread or bot conversation from the list to inspect activity and reply.")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 300)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(palette.screen.color)
            }
        }
    }

    // MARK: - Shared Tab Router

    @ViewBuilder
    private func tabContent(palette: GoatColorPalette) -> some View {
        switch viewModel.selectedTab {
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

    @ViewBuilder
    private func tabGlyph(
        for tab: WorkspaceTab,
        isSelected: Bool,
        palette: GoatColorPalette
    ) -> some View {
        let tint = isSelected ? palette.primary.color : palette.iconMuted.color
        if tab.usesCustomGoatGlyph {
            GoatBotGlyphView(size: 20, inkColor: tint, eyeColor: palette.card.color)
        } else if let symbol = tab.sfSymbolName {
            Image(systemName: symbol)
                .font(.system(size: 18, weight: isSelected ? .semibold : .regular))
                .foregroundStyle(tint)
        }
    }

    private func tabAccessibilityLabel(_ tab: WorkspaceTab) -> String {
        if tab.showsAttentionDot(needsYouCount: viewModel.needsYouCount) {
            return "\(tab.title), \(viewModel.needsYouCount) awaiting your attention"
        }
        return tab.title
    }
}
