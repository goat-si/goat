import SwiftUI

/// Adaptive 4-tab workspace shell:
/// - Compact width (`< 720pt`): RN-exact floating `WorkspaceMuseDock` (`28pt` radius on Bots/Threads with Row 1 composer pill; `30pt` on Inbox/Library) + full-slot sliding capsule indicator (`Bots · Threads · Inbox · Library`).
/// - Regular / iPad width (`>= 720pt`): `NavigationSplitView` sidebar + primary column + thread detail column.
public struct WorkspaceShellView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: WorkspaceViewModel
    @Namespace private var museDockNamespace
    @State private var destinationAfterDismiss: AccountMenuDestination?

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
            .overlay {
                if viewModel.isAccountMenuPresented && !viewModel.isBlockedByCutover {
                    AccountMenuPopover(workspace: viewModel)
                        .transition(.opacity)
                }
            }
            .animation(.easeOut(duration: 0.16), value: viewModel.isAccountMenuPresented)
            // In columns a tab reopens the page it last showed (`workspace-tab-navigation.ts:186-210`).
            .onAppear { viewModel.navigator.usesColumns = useSplitView }
            .onChange(of: useSplitView) { _, next in viewModel.navigator.usesColumns = next }
        }
        .goatPresentations(viewModel.navigator)
        .environment(viewModel.navigator)
        .sheet(
            item: Binding(
                get: { viewModel.activePairingViewModel },
                set: { next in
                    if next == nil {
                        viewModel.dismissPairing()
                    }
                }
            )
        ) { pairingViewModel in
            PairingSheetView(
                viewModel: pairingViewModel,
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
        .sheet(
            item: $viewModel.accountMenuDestination,
            onDismiss: {
                if let next = destinationAfterDismiss {
                    destinationAfterDismiss = nil
                    viewModel.accountMenuDestination = next
                }
            }
        ) { destination in
            Group {
                switch destination {
                case .pullRequests:
                    WorkspacePullRequestsSheet(client: viewModel.client) { detail in
                        destinationAfterDismiss = viewModel.resolvePullRequestDiff(detail)
                    }
                case .diff(let threadID, let initialFilePath):
                    WorkspacePullRequestDiffSheet(
                        threadID: threadID,
                        initialFilePath: initialFilePath,
                        client: viewModel.client
                    )
                }
            }
            .environment(\.goatPalette, palette)
        }
        .task {
            if case .idle = viewModel.loadState {
                await viewModel.refresh()
            }
            if case .idle = viewModel.deviceSettings.settingsState, !viewModel.isBlockedByCutover {
                await viewModel.loadDeviceSettings()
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
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.screen.color)
    }

    // MARK: - iPhone Compact Shell (< 720pt)

    private var iPhoneCompactShell: some View {
        @Bindable var navigator = viewModel.navigator
        return NavigationStack(path: $navigator.path) {
            VStack(spacing: 0) {
                statusBanners
                retainedSlots
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.screen.color.ignoresSafeArea())
            .safeAreaInset(edge: .bottom, spacing: 0) {
                // No opaque backing: list content scrolls beneath the floating glass dock.
                workspaceMuseDock
                    .padding(.horizontal, 14)
                    .padding(.top, 6)
                    .padding(.bottom, 6)
            }
            .goatRouteDestinations()
        }
    }

    /// Exact 1:1 RN `WorkspaceMuseDock` (`WorkspaceMuseDock.tsx:188-310`) on floating glass
    /// (native Liquid Glass on iOS 26, frosted fallback elsewhere; see `WorkspaceGlassChrome`).
    private var workspaceMuseDock: some View {
        let settingsOpen = viewModel.navigator.isSettingsOpen
        // RN hides the composer row while Settings is open (`WorkspaceMuseDock.tsx:146`).
        let showComposer = !settingsOpen && viewModel.selectedTab.showsMuseComposer
        let cornerRadius: CGFloat = showComposer ? 28 : 30
        let isDark = RNWorkspaceSurfaces.isDark(palette)

        return WorkspaceGlassGroup(spacing: 6) {
        VStack(spacing: showComposer ? 6 : 0) {
            if showComposer, let placeholder = viewModel.selectedTab.museComposerPlaceholder {
                Button {
                    viewModel.triggerMuseComposerAction()
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "plus")
                            .font(.system(size: 17, weight: .medium))
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 24, height: 24)
                            .accessibilityHidden(true)
                        Text(placeholder)
                            .font(.system(size: 15, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 12)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.screen.color.opacity(isDark ? 0.42 : 0.55))
                    .clipShape(Capsule())
                    .overlay(
                        Capsule()
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(placeholder)
            }

            HStack(spacing: 0) {
                ForEach(WorkspaceTab.allCases) { tab in
                    // With Settings open no dock tab is selected (`WorkspaceMuseDock.tsx:89`).
                    let isSelected = !settingsOpen && viewModel.selectedTab == tab
                    Button {
                        withAnimation(.snappy(duration: 0.22)) {
                            viewModel.navigator.dockSelect(tab)
                        }
                    } label: {
                        VStack(spacing: 2) {
                            ZStack(alignment: .topTrailing) {
                                tabGlyph(for: tab, isSelected: isSelected)
                                    .frame(width: 20, height: 20)

                                if tab.showsAttentionDot(needsYouCount: viewModel.needsYouCount) {
                                    Circle()
                                        .fill(palette.attention.color)
                                        .frame(
                                            width: GoatTokens.Layout.attentionDotSize,
                                            height: GoatTokens.Layout.attentionDotSize
                                        )
                                        .offset(x: 8, y: -4)
                                }
                            }
                            Text(tab.title)
                                .font(.system(size: 12, weight: isSelected ? .medium : .regular))
                                .foregroundStyle(
                                    isSelected ? palette.foreground.color : palette.foregroundMuted.color
                                )
                                .lineLimit(1)
                        }
                        .padding(.vertical, 4)
                        .frame(maxWidth: .infinity, minHeight: 48)
                        .background {
                            if isSelected {
                                Capsule()
                                    .fill(RNWorkspaceSurfaces.threadSelected(for: palette))
                                    .overlay(
                                        Capsule()
                                            .strokeBorder(WorkspaceGlassChrome.highlight(for: palette), lineWidth: 0.75)
                                    )
                                    .shadow(color: Color.black.opacity(isDark ? 0.28 : 0.08), radius: 4, x: 0, y: 1)
                                    .matchedGeometryEffect(id: "muse-dock-active-pill", in: museDockNamespace)
                            }
                        }
                        .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(tabAccessibilityLabel(tab))
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                }
            }
        }
        .padding(7)
        .workspaceFloatingGlass(
            palette,
            in: RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        )
        }
    }

    // MARK: - iPad Adaptive Split Shell (>= 720pt)

    private var iPadSplitShell: some View {
        @Bindable var navigator = viewModel.navigator
        return NavigationSplitView {
            List(WorkspaceTab.allCases, selection: Binding(
                get: { viewModel.selectedTab },
                set: { if let next = $0 { viewModel.navigator.selectTab(next) } }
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
                .accessibilityElement(children: .combine)
                .accessibilityLabel(tabAccessibilityLabel(tab))
                .tag(tab)
            }
            .navigationTitle(viewModel.identity.displayName)
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        if viewModel.selectedTab == .bots {
                            viewModel.triggerMuseComposerAction()
                        } else {
                            viewModel.triggerNewThreadFromSplitView()
                        }
                    } label: {
                        Label(
                            viewModel.selectedTab == .bots ? "Message GOAT" : "New thread",
                            systemImage: "square.and.pencil"
                        )
                    }
                    .accessibilityLabel(viewModel.selectedTab == .bots ? "Message GOAT" : "New thread")
                }
            }
        } content: {
            VStack(spacing: 0) {
                statusBanners
                retainedSlots
            }
            .background(palette.screen.color)
        } detail: {
            NavigationStack(path: $navigator.path) {
                GoatEmptyStateView(
                    symbolName: "text.alignleft",
                    title: "Select a thread",
                    subtitle: "Choose a thread or bot conversation from the list, or start a new thread.",
                    actionTitle: viewModel.selectedTab == .bots ? "Message GOAT" : "New thread",
                    onAction: {
                        if viewModel.selectedTab == .bots {
                            viewModel.triggerMuseComposerAction()
                        } else {
                            viewModel.triggerNewThreadFromSplitView()
                        }
                    }
                )
                .background(palette.screen.color)
                .goatRouteDestinations()
            }
        }
    }

    // MARK: - Status Banners & Tab Router

    @ViewBuilder
    private var statusBanners: some View {
        if let diffNotice = viewModel.pullRequestDiffNotice {
            pullRequestDiffNoticeView(diffNotice)
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.top, 8)
        }

        if viewModel.cutoverState.needsAttentionBanner {
            KeychainCutoverMigrationBanner(state: viewModel.cutoverState) {
                Task { await viewModel.retryCutoverMigration() }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 8)
        }

        if let bannerMessage = viewModel.connectionBannerMessage {
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: "exclamationmark.triangle")
                        .foregroundStyle(palette.danger.color)
                        .accessibilityHidden(true)
                    Text(bannerMessage)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(3)
                    Spacer(minLength: 4)
                    GoatCardIconButton(
                        systemImage: "xmark",
                        accessibilityLabel: "Dismiss connection notice"
                    ) {
                        viewModel.dismissConnectionBanner()
                    }
                }
                HStack(spacing: 8) {
                    GoatCardActionButton("Retry", systemImage: "arrow.clockwise") {
                        Task { await viewModel.refresh() }
                    }
                    GoatCardActionButton("Pair") {
                        viewModel.presentPairing()
                    }
                    Spacer()
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .goatCardStyle(palette)
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 8)
        }
    }

    /// Every visited slot stays mounted so its scroll position, search and view models survive a tab switch
    /// (RN `RetainedWorkspaceTab`, `WorkspaceNativeTabs.ios.tsx:76-79,141-143`). Only the active slot is
    /// visible, hit-testable and in the accessibility tree.
    private var retainedSlots: some View {
        let navigator = viewModel.navigator
        return ZStack {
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

    /// Shown when a Pull request opened from the account menu has no uniquely linked thread for its diff.
    private func pullRequestDiffNoticeView(_ diffNotice: (message: String, externalURL: URL?)) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: "info.circle")
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
                Text(diffNotice.message)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 4)
                GoatCardIconButton(
                    systemImage: "xmark",
                    accessibilityLabel: "Dismiss pull request diff notice"
                ) {
                    viewModel.dismissPullRequestDiffNotice()
                }
            }
            if let externalURL = diffNotice.externalURL {
                Link(destination: externalURL) {
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.up.right.square")
                            .font(.system(size: 14, weight: .medium))
                        Text("Open PR in browser")
                            .font(GoatTokens.Typography.pill)
                    }
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 14)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    @ViewBuilder
    private func tabGlyph(for tab: WorkspaceTab, isSelected: Bool) -> some View {
        let tint = isSelected ? palette.icon.color : palette.iconMuted.color
        if tab.usesCustomGoatGlyph {
            GoatBotGlyphView(
                size: 20,
                inkColor: tint,
                eyeColor: isSelected ? RNWorkspaceSurfaces.threadSelected(for: palette) : palette.card.color
            )
        } else if let symbol = tab.sfSymbolName {
            Image(systemName: symbol)
                .font(.system(size: 19, weight: isSelected ? .medium : .regular))
                .foregroundStyle(tint)
        }
    }

    private func tabAccessibilityLabel(_ tab: WorkspaceTab) -> String {
        if tab.showsAttentionDot(needsYouCount: viewModel.needsYouCount) {
            return "\(tab.title), \(viewModel.needsYouCount) waiting"
        }
        return tab.title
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
