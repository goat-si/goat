import SwiftUI

/// iPad and compact workspace chrome: sidebar, detail, and inspector columns.
/// Column geometry comes from `AdaptiveWorkspaceState`, never from view-local state.
public struct IPadAdaptiveWorkspaceView<
    SidebarList: View,
    Detail: View,
    Inspector: View,
    Settings: View
>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @SceneStorage(AdaptiveSceneSnapshot.sceneStorageKey) private var persistedSceneJSON: String = ""
    @SceneStorage(AdaptiveSceneSnapshot.sceneIDStorageKey) private var storedSceneID: String = ""
    @State private var hasRestoredSceneState = false

    private let state: AdaptiveWorkspaceState
    private let viewportSource: ViewportSource
    private let accountInitials: String
    private let detailTitle: String
    private let needsYouCount: Int
    private let onAccountTap: () -> Void
    private let onNewThread: () -> Void
    private let sidebarList: (WorkspaceTab) -> SidebarList
    private let detail: (String) -> Detail
    private let inspector: () -> Inspector
    private let settings: () -> Settings
    private let keyboard: AdaptiveKeyboardBinding?
    private let existingAttachmentCount: ((String) -> Int)?
    private let onDropAttachments: ((String, AdaptiveDropBatchResult) -> Void)?
    private let sceneID: String?
    private let sceneStore: AdaptiveSceneStateStore?
    private let onOpenNewWindow: ((AdaptiveSceneSnapshot) -> Void)?

    public init(
        state: AdaptiveWorkspaceState,
        viewport: AdaptiveViewport,
        accountInitials: String,
        detailTitle: String,
        needsYouCount: Int,
        onAccountTap: @escaping () -> Void,
        onNewThread: @escaping () -> Void,
        sidebarList: @escaping (WorkspaceTab) -> SidebarList,
        detail: @escaping (String) -> Detail,
        inspector: @escaping () -> Inspector,
        settings: @escaping () -> Settings,
        keyboard: AdaptiveKeyboardBinding? = nil,
        existingAttachmentCount: ((String) -> Int)? = nil,
        onDropAttachments: ((String, AdaptiveDropBatchResult) -> Void)? = nil,
        sceneID: String? = nil,
        sceneStore: AdaptiveSceneStateStore? = nil,
        onOpenNewWindow: ((AdaptiveSceneSnapshot) -> Void)? = nil
    ) {
        self.init(
            state: state,
            viewportSource: .fixed(viewport),
            accountInitials: accountInitials,
            detailTitle: detailTitle,
            needsYouCount: needsYouCount,
            onAccountTap: onAccountTap,
            onNewThread: onNewThread,
            sidebarList: sidebarList,
            detail: detail,
            inspector: inspector,
            settings: settings,
            keyboard: keyboard,
            existingAttachmentCount: existingAttachmentCount,
            onDropAttachments: onDropAttachments,
            sceneID: sceneID,
            sceneStore: sceneStore,
            onOpenNewWindow: onOpenNewWindow
        )
    }

    public init(
        state: AdaptiveWorkspaceState,
        sizeClass: AdaptiveHorizontalSizeClass,
        horizontalSafeArea: CGFloat = 0,
        accountInitials: String,
        detailTitle: String,
        needsYouCount: Int,
        onAccountTap: @escaping () -> Void,
        onNewThread: @escaping () -> Void,
        sidebarList: @escaping (WorkspaceTab) -> SidebarList,
        detail: @escaping (String) -> Detail,
        inspector: @escaping () -> Inspector,
        settings: @escaping () -> Settings,
        keyboard: AdaptiveKeyboardBinding? = nil,
        existingAttachmentCount: ((String) -> Int)? = nil,
        onDropAttachments: ((String, AdaptiveDropBatchResult) -> Void)? = nil,
        sceneID: String? = nil,
        sceneStore: AdaptiveSceneStateStore? = nil,
        onOpenNewWindow: ((AdaptiveSceneSnapshot) -> Void)? = nil
    ) {
        self.init(
            state: state,
            viewportSource: .measured(sizeClass: sizeClass, horizontalSafeArea: horizontalSafeArea),
            accountInitials: accountInitials,
            detailTitle: detailTitle,
            needsYouCount: needsYouCount,
            onAccountTap: onAccountTap,
            onNewThread: onNewThread,
            sidebarList: sidebarList,
            detail: detail,
            inspector: inspector,
            settings: settings,
            keyboard: keyboard,
            existingAttachmentCount: existingAttachmentCount,
            onDropAttachments: onDropAttachments,
            sceneID: sceneID,
            sceneStore: sceneStore,
            onOpenNewWindow: onOpenNewWindow
        )
    }

    private init(
        state: AdaptiveWorkspaceState,
        viewportSource: ViewportSource,
        accountInitials: String,
        detailTitle: String,
        needsYouCount: Int,
        onAccountTap: @escaping () -> Void,
        onNewThread: @escaping () -> Void,
        sidebarList: @escaping (WorkspaceTab) -> SidebarList,
        detail: @escaping (String) -> Detail,
        inspector: @escaping () -> Inspector,
        settings: @escaping () -> Settings,
        keyboard: AdaptiveKeyboardBinding?,
        existingAttachmentCount: ((String) -> Int)?,
        onDropAttachments: ((String, AdaptiveDropBatchResult) -> Void)?,
        sceneID: String?,
        sceneStore: AdaptiveSceneStateStore?,
        onOpenNewWindow: ((AdaptiveSceneSnapshot) -> Void)?
    ) {
        self.state = state
        self.viewportSource = viewportSource
        self.accountInitials = accountInitials
        self.detailTitle = detailTitle
        self.needsYouCount = needsYouCount
        self.onAccountTap = onAccountTap
        self.onNewThread = onNewThread
        self.sidebarList = sidebarList
        self.detail = detail
        self.inspector = inspector
        self.settings = settings
        self.keyboard = keyboard
        self.existingAttachmentCount = existingAttachmentCount
        self.onDropAttachments = onDropAttachments
        self.sceneID = sceneID
        self.sceneStore = sceneStore
        self.onOpenNewWindow = onOpenNewWindow
    }

    private var effectiveSceneID: String {
        if let sceneID, !sceneID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return sceneID
        }
        return storedSceneID.isEmpty ? "adaptive-scene-pending" : storedSceneID
    }

    private var canOpenNewWindow: Bool {
        onOpenNewWindow != nil || GoatMultiWindowLauncher.supportsMultipleScenes
    }

    private var sceneSyncSignature: String {
        "\(state.selectedTab.rawValue)|\(state.isSettingsOpen)|\(state.selectedThreadID ?? "")|\(state.preferences.sidebarPreferredVisible)|\(state.inspectorRequested && state.preferences.inspectorPreferredVisible)|\(Int((state.preferences.inspectorFraction * 100).rounded()))"
    }

    public var body: some View {
        measuredRoot
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.screen.color)
            .onAppear {
                restoreSceneStateIfNeeded()
            }
            .onChange(of: sceneSyncSignature) { _, _ in
                persistSceneState()
            }
            .onContinueUserActivity(AdaptiveSceneSnapshot.userActivityType) { activity in
                handleSceneHandoff(activity)
            }
    }

    private func ensurePerSceneID() {
        if sceneID == nil && storedSceneID.isEmpty {
            storedSceneID = UUID().uuidString
        }
    }

    private func restoreSceneStateIfNeeded() {
        guard !hasRestoredSceneState else { return }
        hasRestoredSceneState = true
        ensurePerSceneID()
        guard state.selectedThreadID == nil, !state.isSettingsOpen, state.selectedTab == .threads else {
            persistSceneState()
            return
        }
        if let snapshot = AdaptiveSceneSnapshot.decoded(from: persistedSceneJSON) {
            if sceneID == nil && !snapshot.sceneID.isEmpty {
                storedSceneID = snapshot.sceneID
            }
            snapshot.apply(to: state)
        }
    }

    private func handleSceneHandoff(_ activity: NSUserActivity) {
        guard let snapshot = AdaptiveSceneSnapshot.from(userActivity: activity) else { return }
        hasRestoredSceneState = true
        if sceneID == nil && !snapshot.sceneID.isEmpty {
            storedSceneID = snapshot.sceneID
        }
        snapshot.apply(to: state)
        if let json = snapshot.encodedJSON() {
            persistedSceneJSON = json
        }
        sceneStore?.save(snapshot: snapshot)
    }

    private func persistSceneState() {
        ensurePerSceneID()
        let snapshot = AdaptiveSceneSnapshot.capture(sceneID: effectiveSceneID, from: state)
        if let json = snapshot.encodedJSON() {
            persistedSceneJSON = json
        }
        sceneStore?.save(snapshot: snapshot)
    }

    private func openInNewWindow() {
        ensurePerSceneID()
        let newSnapshot: AdaptiveSceneSnapshot
        if let sceneStore {
            newSnapshot = sceneStore.makeNewWindowSnapshot(
                from: effectiveSceneID,
                targetThreadID: state.selectedThreadID
            )
        } else {
            newSnapshot = AdaptiveSceneSnapshot.capture(
                sceneID: UUID().uuidString,
                from: state
            )
        }
        if let onOpenNewWindow {
            onOpenNewWindow(newSnapshot)
        } else {
            _ = GoatMultiWindowLauncher.openNewWindow(snapshot: newSnapshot)
        }
    }

    @ViewBuilder
    private func keyboardCommandsHost(for viewport: AdaptiveViewport) -> some View {
        if let keyboard {
            let layout = state.layout(for: viewport)
            AdaptiveWorkspaceKeyboardHost(
                binding: keyboard,
                sidebarPinned: AdaptiveWorkspaceLayout.isPrimarySidebarPinned(
                    isListRoot: state.isListRoot,
                    usesSplitView: layout.usesSplitView
                ),
                usesSplitView: layout.usesSplitView,
                onToggleSidebar: { state.toggleSidebar(in: viewport) },
                onNewThread: onNewThread
            )
        }
    }

    @ViewBuilder
    private var measuredRoot: some View {
        switch viewportSource {
        case .fixed(let viewport):
            workspace(for: viewport)
        case .measured(let sizeClass, let horizontalSafeArea):
            GeometryReader { proxy in
                workspace(
                    for: AdaptiveViewport(
                        width: proxy.size.width,
                        height: proxy.size.height,
                        sizeClass: sizeClass,
                        horizontalSafeArea: horizontalSafeArea
                    )
                )
            }
        }
    }

    @ViewBuilder
    private func workspace(for viewport: AdaptiveViewport) -> some View {
        let layout = state.layout(for: viewport)
        let columns = Group {
            if layout.usesSplitView {
                splitColumns(layout, viewport: viewport)
            } else if state.compactColumn == .detail, !state.isSettingsOpen {
                detailColumn(layout, viewport: viewport, showsBack: true)
            } else {
                sidebarColumn(usesSplitView: layout.usesSplitView)
            }
        }
        columns.background(alignment: .topLeading) {
            keyboardCommandsHost(for: viewport)
        }
    }

    private func splitColumns(_ layout: AdaptiveWorkspaceLayout, viewport: AdaptiveViewport) -> some View {
        HStack(spacing: 0) {
            if layout.sidebarVisible {
                sidebarColumn(usesSplitView: true)
                    .frame(width: layout.listPaneWidth ?? AdaptiveSplitMetrics.sidebarMinWidth)
                columnHairline
            }
            detailColumn(layout, viewport: viewport, showsBack: false)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            if layout.inspectorVisible {
                columnHairline
                inspectorColumn()
                    .frame(width: layout.inspectorWidth ?? AdaptiveSplitMetrics.auxiliaryPaneMinWidth)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var columnHairline: some View {
        Rectangle()
            .fill(palette.hairlineColor)
            .frame(width: GoatTokens.Layout.hairlineWidth)
            .frame(maxHeight: .infinity)
            .accessibilityHidden(true)
    }

    private func sidebarColumn(usesSplitView: Bool) -> some View {
        GeometryReader { proxy in
            let metrics = AdaptiveSidebarTabBarMetrics.compute(
                boundsWidth: proxy.size.width,
                boundsHeight: proxy.size.height,
                safeAreaBottom: proxy.safeAreaInsets.bottom,
                tabCount: AdaptiveSidebarTabBarMetrics.destinationCount,
                showsCompose: showsCompose(usesSplitView: usesSplitView)
            )
            VStack(spacing: 0) {
                sidebarHeader
                sidebarBody
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    .padding(.bottom, metrics.contentClearance(boundsHeight: proxy.size.height))
            }
            .frame(width: proxy.size.width, height: proxy.size.height, alignment: .top)
            .overlay(alignment: .bottom) {
                AdaptiveSidebarTabBar(
                    boundsWidth: proxy.size.width,
                    boundsHeight: proxy.size.height,
                    safeAreaBottom: proxy.safeAreaInsets.bottom,
                    selectedTab: state.selectedTab,
                    settingsOpen: state.isSettingsOpen,
                    showsCompose: showsCompose(usesSplitView: usesSplitView),
                    needsYouCount: needsYouCount,
                    onSelect: { state.select(tab: $0) },
                    onOpenSettings: { state.openSettings() },
                    onCompose: onNewThread
                )
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.screen.color)
    }

    /// Account avatar, then the selected destination title. RN primary column header is the
    /// tab title, or Settings while `settingsOpen` (`navigation-tab-order.ts:69-76`).
    private var sidebarHeader: some View {
        HStack(spacing: 4) {
            AdaptiveAccountAvatarButton(initials: accountInitials, action: onAccountTap)
            Text(sidebarTitle)
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 8)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    private var sidebarTitle: String {
        state.isSettingsOpen
            ? GoatL10n.string(.settingsTitle, locale: effectiveLocale)
            : state.selectedTab.localizedTitle(locale: effectiveLocale)
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    /// Compose follows the RN `onNewTask` gate: compact sidebar, Threads selected, Settings closed
    /// (`WorkspaceNativeTabs.ios.tsx:401-404`, `workspace-tabs-state.ts:333`).
    private func showsCompose(usesSplitView: Bool) -> Bool {
        !usesSplitView && state.selectedTab == .threads && !state.isSettingsOpen
    }

    @ViewBuilder
    private var sidebarBody: some View {
        if state.isSettingsOpen {
            settings()
        } else {
            sidebarList(state.selectedTab)
        }
    }

    private func detailColumn(
        _ layout: AdaptiveWorkspaceLayout,
        viewport: AdaptiveViewport,
        showsBack: Bool
    ) -> some View {
        VStack(spacing: 0) {
            detailHeader(layout, viewport: viewport, showsBack: showsBack)
            detailBody(layout)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        // RN's empty detail is bg-screen under a transparent native bar (WorkspaceEmptyDetail.tsx:19-21),
        // so the column only rises to the card surface while a thread is open.
        .background(state.selectedThreadID == nil ? palette.screen.color : palette.card.color)
    }

    private func detailHeader(
        _ layout: AdaptiveWorkspaceLayout,
        viewport: AdaptiveViewport,
        showsBack: Bool
    ) -> some View {
        HStack(spacing: 0) {
            floatingCluster {
                if showsBack {
                    AdaptiveFloatingHeaderButton(
                        systemName: "chevron.left",
                        accessibilityLabel: GoatL10n.string(.actionBack, locale: effectiveLocale)
                    ) {
                        state.back()
                    }
                } else {
                    AdaptiveFloatingHeaderButton(
                        systemName: layout.sidebarToggleSymbol,
                        accessibilityLabel: layout.sidebarToggleLabel(locale: effectiveLocale)
                    ) {
                        state.toggleSidebar(in: viewport)
                    }
                }
            }
            if state.selectedThreadID != nil {
                Text(detailTitle)
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .padding(.leading, 4)
            }
            Spacer(minLength: 0)
            if state.selectedThreadID != nil, (layout.inspectorSupported || (layout.usesSplitView && canOpenNewWindow)) {
                floatingCluster {
                    HStack(spacing: 4) {
                        if layout.usesSplitView && canOpenNewWindow {
                            AdaptiveFloatingHeaderButton(
                                systemName: "rectangle.badge.plus",
                                accessibilityLabel: GoatL10n.sourceText("Open in new window", locale: effectiveLocale)
                            ) {
                                openInNewWindow()
                            }
                        }
                        if layout.inspectorSupported {
                            AdaptiveFloatingHeaderButton(
                                systemName: "sidebar.right",
                                accessibilityLabel: layout.inspectorVisible
                                    ? GoatL10n.sourceText("Hide inspector", locale: effectiveLocale)
                                    : GoatL10n.sourceText("Show inspector", locale: effectiveLocale)
                            ) {
                                state.toggleInspector()
                            }
                        }
                    }
                }
            }
        }
        .padding(.horizontal, 8)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    @ViewBuilder
    private func detailBody(_ layout: AdaptiveWorkspaceLayout) -> some View {
        if let threadID = state.selectedThreadID {
            detail(threadID)
                .frame(maxWidth: layout.chatContentWidth, maxHeight: .infinity, alignment: .top)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                .adaptiveSplitDropTarget(
                    threadID: threadID,
                    state: state,
                    existingAttachmentCount: existingAttachmentCount?(threadID) ?? 0,
                    onDropAttachments: onDropAttachments
                )
        } else if let content = AdaptiveEmptyDetailContent.make(
            tab: state.selectedTab,
            settingsOpen: state.isSettingsOpen
        ) {
            AdaptiveEmptyDestinationDetail(content: content, onNewThread: onNewThread)
        } else {
            palette.screen.color
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func inspectorColumn() -> some View {
        inspector()
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(palette.screen.color)
    }

    @ViewBuilder
    private func floatingCluster<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            GlassEffectContainer {
                content()
            }
        } else {
            content()
        }
        #else
        content()
        #endif
    }

    private enum ViewportSource {
        case fixed(AdaptiveViewport)
        case measured(sizeClass: AdaptiveHorizontalSizeClass, horizontalSafeArea: CGFloat)
    }
}

private enum AdaptiveEmptyDetailMetrics {
    static let textMaxWidth: CGFloat = 360
    static let horizontalPadding: CGFloat = 40
    static let symbolSize: CGFloat = 34
    static let stackSpacing: CGFloat = 12
}

private struct AdaptiveAccountAvatarButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    let initials: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(initials)
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.primaryForeground.color)
                .lineLimit(1)
                .minimumScaleFactor(0.6)
                .frame(
                    width: AdaptiveSplitMetrics.accountAvatarDiameter,
                    height: AdaptiveSplitMetrics.accountAvatarDiameter
                )
                .background(palette.primary.color, in: Circle())
                .frame(
                    width: AdaptiveSplitMetrics.accountAvatarFrame,
                    height: AdaptiveSplitMetrics.accountAvatarFrame
                )
                .frame(
                    width: AdaptiveSplitMetrics.headerHitTarget,
                    height: AdaptiveSplitMetrics.headerHitTarget
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        // AccountAvatarButton, AccountMenuPopover.tsx:36.
        .accessibilityLabel(GoatL10n.string(
            forKey: "adaptive_account_menu", defaultValue: "Account menu",
            locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        ))
    }
}

private struct AdaptiveEmptyDestinationDetail: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @ScaledMetric(relativeTo: .largeTitle) private var symbolSize: CGFloat = AdaptiveEmptyDetailMetrics.symbolSize
    let content: AdaptiveEmptyDetailContent
    let onNewThread: () -> Void

    var body: some View {
        let newThread = GoatL10n.string(.actionNewThread, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        VStack(spacing: AdaptiveEmptyDetailMetrics.stackSpacing) {
            Image(systemName: content.symbol)
                .font(.largeTitle)
                .imageScale(.medium)
                .frame(minWidth: symbolSize, minHeight: symbolSize)
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(content.title)
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(content.message)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
            if content.showsNewThread {
                Button(action: onNewThread) {
                    Text(newThread)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.primaryForeground.color)
                        .padding(.horizontal, 20)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.primary.color, in: Capsule())
                }
                .buttonStyle(.plain)
                .padding(.top, 8)
                .accessibilityLabel(newThread)
            }
        }
        .frame(maxWidth: AdaptiveEmptyDetailMetrics.textMaxWidth)
        .padding(.horizontal, AdaptiveEmptyDetailMetrics.horizontalPadding)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.screen.color)
    }
}

private struct AdaptiveFloatingHeaderButton: View {
    @Environment(\.goatPalette) private var palette
    @ScaledMetric(relativeTo: .body) private var actionButtonSize: CGFloat = GoatTokens.Layout.headerActionButtonSize

    let systemName: String
    let accessibilityLabel: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.body.weight(.medium))
                .foregroundStyle(palette.icon.color)
                .frame(
                    width: max(GoatTokens.Layout.headerActionButtonSize, actionButtonSize),
                    height: max(GoatTokens.Layout.headerActionButtonSize, actionButtonSize)
                )
                .modifier(AdaptiveFloatingChromeModifier(shape: Circle()))
                .frame(
                    width: AdaptiveSplitMetrics.headerHitTarget,
                    height: AdaptiveSplitMetrics.headerHitTarget
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityLabel)
    }
}

extension IPadAdaptiveWorkspaceView where Settings == EmptyView {
    /// Keeps the call sites that do not pass a Settings column compiling.
    public init(
        state: AdaptiveWorkspaceState,
        viewport: AdaptiveViewport,
        accountInitials: String,
        detailTitle: String,
        needsYouCount: Int,
        onAccountTap: @escaping () -> Void,
        onNewThread: @escaping () -> Void,
        sidebarList: @escaping (WorkspaceTab) -> SidebarList,
        detail: @escaping (String) -> Detail,
        inspector: @escaping () -> Inspector,
        keyboard: AdaptiveKeyboardBinding? = nil,
        existingAttachmentCount: ((String) -> Int)? = nil,
        onDropAttachments: ((String, AdaptiveDropBatchResult) -> Void)? = nil
    ) {
        self.init(
            state: state,
            viewport: viewport,
            accountInitials: accountInitials,
            detailTitle: detailTitle,
            needsYouCount: needsYouCount,
            onAccountTap: onAccountTap,
            onNewThread: onNewThread,
            sidebarList: sidebarList,
            detail: detail,
            inspector: inspector,
            settings: { EmptyView() },
            keyboard: keyboard,
            existingAttachmentCount: existingAttachmentCount,
            onDropAttachments: onDropAttachments
        )
    }

    public init(
        state: AdaptiveWorkspaceState,
        sizeClass: AdaptiveHorizontalSizeClass,
        horizontalSafeArea: CGFloat = 0,
        accountInitials: String,
        detailTitle: String,
        needsYouCount: Int,
        onAccountTap: @escaping () -> Void,
        onNewThread: @escaping () -> Void,
        sidebarList: @escaping (WorkspaceTab) -> SidebarList,
        detail: @escaping (String) -> Detail,
        inspector: @escaping () -> Inspector,
        keyboard: AdaptiveKeyboardBinding? = nil,
        existingAttachmentCount: ((String) -> Int)? = nil,
        onDropAttachments: ((String, AdaptiveDropBatchResult) -> Void)? = nil
    ) {
        self.init(
            state: state,
            sizeClass: sizeClass,
            horizontalSafeArea: horizontalSafeArea,
            accountInitials: accountInitials,
            detailTitle: detailTitle,
            needsYouCount: needsYouCount,
            onAccountTap: onAccountTap,
            onNewThread: onNewThread,
            sidebarList: sidebarList,
            detail: detail,
            inspector: inspector,
            settings: { EmptyView() },
            keyboard: keyboard,
            existingAttachmentCount: existingAttachmentCount,
            onDropAttachments: onDropAttachments
        )
    }
}
