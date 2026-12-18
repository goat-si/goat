import SwiftUI

/// Adaptive 4-tab workspace shell:
/// - Compact width (`< 720pt`): floating neutral dock (`29pt` radius) with `Bots`, `Threads`, `Inbox`, `Library`.
/// - Regular / iPad width (`>= 720pt`): `NavigationSplitView` sidebar + primary column + thread detail column.
public struct WorkspaceShellView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: WorkspaceViewModel

    public init(viewModel: WorkspaceViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        GeometryReader { proxy in
            let useSplitView = proxy.size.width >= GoatTokens.Layout.iPadSplitBreakpoint
            Group {
                if viewModel.isBlockedByCutover {
                    cutoverBlockingView
                } else if useSplitView {
                    iPadSplitShell
                } else {
                    iPhoneCompactShell
                }
            }
            .background(palette.screen.color.ignoresSafeArea())
        }
        .sheet(isPresented: $viewModel.isPairingSheetPresented) {
            PairingSheetView(
                viewModel: PairingViewModel(
                    client: viewModel.client,
                    identity: viewModel.identity,
                    cutoverGate: viewModel.cutoverGate,
                    initialCutoverState: viewModel.cutoverState
                ),
                onPaired: {
                    Task { await viewModel.refresh() }
                }
            )
            .environment(\.goatPalette, palette)
        }
        .sheet(isPresented: $viewModel.isMachinePickerPresented) {
            MachineSwitcherSheetView(
                machines: viewModel.snapshot?.machines ?? [],
                activeMachineID: viewModel.snapshot?.activeMachine?.id,
                onSelect: { machine in
                    Task { await viewModel.selectMachine(id: machine.id) }
                },
                onReconnect: { machine in
                    Task { await viewModel.reconnectMachine(id: machine.id) }
                },
                onRemove: { machine in
                    Task { await viewModel.removeMachine(id: machine.id) }
                },
                onPairNew: {
                    viewModel.presentPairing()
                }
            )
            .environment(\.goatPalette, palette)
        }
        .task {
            if case .idle = viewModel.loadState {
                await viewModel.refresh()
            }
        }
    }

    // MARK: - Cutover Blocking Gate

    private var cutoverBlockingView: some View {
        VStack(spacing: 16) {
            GoatBotGlyphView(size: 40, inkColor: palette.icon.color, eyeColor: palette.screen.color)
            Text("Keychain cutover required")
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(palette.foreground.color)
            KeychainCutoverMigrationBanner(state: viewModel.cutoverState) {
                Task { await viewModel.retryCutoverMigration() }
            }
            if case .idle = viewModel.cutoverState {
                GoatPrimaryButton("Check Keychain cutover") {
                    Task { await viewModel.refresh() }
                }
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.screen.color)
    }

    // MARK: - iPhone Compact Shell (< 720pt)

    private var iPhoneCompactShell: some View {
        NavigationStack {
            ZStack(alignment: .bottom) {
                VStack(spacing: 0) {
                    statusBanners
                    tabContent
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .padding(.bottom, 74)

                floatingGlassDock
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.bottom, 10)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationDestination(item: $viewModel.selectedThreadID) { threadID in
                ThreadDetailView(viewModel: viewModel.detailViewModel(for: threadID))
            }
        }
    }

    private var floatingGlassDock: some View {
        HStack(spacing: 4) {
            ForEach(WorkspaceTab.allCases) { tab in
                let isSelected = viewModel.selectedTab == tab
                Button {
                    viewModel.selectedTab = tab
                } label: {
                    VStack(spacing: 3) {
                        ZStack(alignment: .topTrailing) {
                            tabGlyph(for: tab, isSelected: isSelected)
                                .frame(width: 22, height: 22)

                            if tab.showsAttentionDot(needsYouCount: viewModel.needsYouCount) {
                                Text("\(viewModel.needsYouCount)")
                                    .font(.system(size: 10, weight: .bold))
                                    .foregroundStyle(palette.primaryForeground.color)
                                    .goatTabularDigits()
                                    .padding(.horizontal, 4)
                                    .frame(minWidth: 16, minHeight: 16)
                                    .background(palette.attention.color)
                                    .clipShape(Capsule())
                                    .overlay(
                                        Capsule()
                                            .strokeBorder(palette.card.color, lineWidth: 1.5)
                                    )
                                    .offset(x: 10, y: -5)
                            }
                        }
                        Text(tab.title)
                            .font(.system(size: 12, weight: isSelected ? .semibold : .medium))
                            .foregroundStyle(
                                isSelected ? palette.primary.color : palette.foregroundMuted.color
                            )
                            .lineLimit(1)
                    }
                    .frame(maxWidth: .infinity)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                    .padding(.vertical, 6)
                    .background(isSelected ? palette.groupedCard.color : Color.clear)
                    .clipShape(Capsule())
                    .contentShape(Rectangle())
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

    private var iPadSplitShell: some View {
        NavigationSplitView {
            List(WorkspaceTab.allCases, selection: Binding(
                get: { viewModel.selectedTab },
                set: { if let next = $0 { viewModel.selectedTab = next } }
            )) { tab in
                HStack(spacing: 12) {
                    tabGlyph(for: tab, isSelected: viewModel.selectedTab == tab)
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
            VStack(spacing: 0) {
                statusBanners
                tabContent
            }
            .background(palette.screen.color)
        } detail: {
            if let threadID = viewModel.selectedThreadID {
                ThreadDetailView(viewModel: viewModel.detailViewModel(for: threadID))
            } else {
                GoatEmptyStateView(
                    symbolName: "text.alignleft",
                    title: "Select a thread",
                    subtitle: "Choose a thread or bot conversation from the list to inspect activity and reply."
                )
                .background(palette.screen.color)
            }
        }
    }

    // MARK: - Status Banners & Tab Router

    @ViewBuilder
    private var statusBanners: some View {
        if viewModel.cutoverState.needsAttentionBanner {
            KeychainCutoverMigrationBanner(state: viewModel.cutoverState) {
                Task { await viewModel.retryCutoverMigration() }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 8)
        }

        if let bannerMessage = viewModel.connectionBannerMessage {
            HStack(spacing: 10) {
                Image(systemName: "exclamationmark.triangle")
                    .foregroundStyle(palette.danger.color)
                Text(bannerMessage)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
                Spacer()
                GoatSecondaryButton("Pair") {
                    viewModel.presentPairing()
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .goatCardStyle(palette)
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 8)
        }
    }

    @ViewBuilder
    private var tabContent: some View {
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
    private func tabGlyph(for tab: WorkspaceTab, isSelected: Bool) -> some View {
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
