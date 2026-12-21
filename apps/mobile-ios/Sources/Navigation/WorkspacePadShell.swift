import SwiftUI

/// iPad workspace (RN `createWorkspaceStackNavigator.ios.tsx:340-445`, `WorkspaceNativeTabs.ios.tsx:376-405`):
/// the selected tab fills the primary column with the tab bar at its bottom (four tabs and Settings), the
/// workspace page fills the detail column, and a `sidebar.left` button in the detail bar toggles the column.
/// Without room for columns the primary column shows alone and pages push over it.
struct WorkspacePadShell: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @SceneStorage(AdaptiveSceneSnapshot.padShellStorageKey) private var persistedSceneJSON: String = ""
    @SceneStorage(AdaptiveSceneSnapshot.padShellSceneIDStorageKey) private var storedSceneID: String = ""
    @ScaledMetric(relativeTo: .title3) private var composeButtonDiameter: CGFloat = 56
    let viewModel: WorkspaceViewModel
    let collapsed: Bool
    let explicitSceneID: String?
    let onOpenNewWindow: ((AdaptiveSceneSnapshot) -> Void)?
    @State private var columnVisibility: NavigationSplitViewVisibility = WorkspaceSidebarChoice.visible
    /// Bumped when the split view must be told the suppressed visibility again.
    @State private var visibilityReasserts = 0
    @State private var hasRestoredPadScene = false

    init(
        viewModel: WorkspaceViewModel,
        collapsed: Bool,
        sceneID: String? = nil,
        onOpenNewWindow: ((AdaptiveSceneSnapshot) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.collapsed = collapsed
        self.explicitSceneID = sceneID
        self.onOpenNewWindow = onOpenNewWindow
    }

    private var effectiveSceneID: String {
        if let explicitSceneID, !explicitSceneID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return explicitSceneID
        }
        return storedSceneID.isEmpty ? "pad-scene-pending" : storedSceneID
    }

    private var canOpenNewWindow: Bool {
        onOpenNewWindow != nil || GoatMultiWindowLauncher.supportsMultipleScenes
    }

    private var sceneSyncSnapshot: AdaptiveSceneSnapshot {
        PadSceneRestorationCoordinator.capture(
            sceneID: effectiveSceneID,
            viewModel: viewModel,
            columnVisibility: columnVisibility,
            savedAtMs: 0
        )
    }

    var body: some View {
        @Bindable var navigator = viewModel.navigator
        // Read here so a change re-renders the split view with the suppressed visibility; the binding's getter runs
        // outside `body`, where Observation does not track it.
        let suppressed = viewModel.inspectorSuppressesSidebar
        let _ = visibilityReasserts
        Group {
            if collapsed {
                NavigationStack(path: $navigator.path) {
                    primaryColumn
                        .goatRouteDestinations()
                }
            } else {
                NavigationSplitView(columnVisibility: splitVisibility(suppressed: suppressed)) {
                    primaryColumn
                        .toolbar(removing: .sidebarToggle)
                        .navigationSplitViewColumnWidth(
                            min: WorkspaceInspectorLayout.listPaneMinWidth,
                            ideal: listPaneWidth,
                            max: max(WorkspaceInspectorLayout.listPaneMaxWidth, listPaneWidth)
                        )
                } detail: {
                    // The first workspace page is the detail column's root, with no Back to the empty detail: RN
                    // detaches the empty screen while a page is open (`createWorkspaceStackNavigator.ios.tsx:401-403`).
                    NavigationStack(path: detailTail) {
                        detailRoot
                            .toolbar {
                                ToolbarItem(placement: .navigation) {
                                    Button {
                                        withAnimation {
                                            columnVisibility = viewModel.toggledPadSidebar(from: columnVisibility)
                                        }
                                    } label: {
                                        Image(systemName: "sidebar.left")
                                    }
                                    .accessibilityLabel("Toggle sidebar")
                                }
                                if canOpenNewWindow,
                                   (sceneSyncSnapshot.selectedThreadID != nil || sceneSyncSnapshot.settingsRouteRawValue != nil) {
                                    ToolbarItem(placement: .primaryAction) {
                                        Button {
                                            openCurrentInNewWindow()
                                        } label: {
                                            Image(systemName: "rectangle.badge.plus")
                                        }
                                        .accessibilityLabel(
                                            GoatL10n.isKoreanLocale(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                                                ? "새 창에서 열기"
                                                : "Open in new window"
                                        )
                                    }
                                }
                            }
                            .goatRouteDestinations()
                    }
                }
                .navigationSplitViewStyle(.balanced)
                // The split view's own trailing column, as RN's UIKit inspector column is the split controller's
                // (`createWorkspaceStackNavigator.ios.tsx:364-382`): pages pushed in the detail column do not hide it.
                .workspaceFilesInspector(viewModel)
            }
        }
        .onAppear {
            restorePadSceneIfNeeded()
        }
        .onChange(of: sceneSyncSnapshot) { _, _ in
            persistPadSceneState()
        }
        .onContinueUserActivity(AdaptiveSceneSnapshot.userActivityType) { activity in
            handlePadSceneHandoff(activity)
        }
        .background {
            GoatHardwareKeyboardCommandsHost(
                enabledCommands: enabledPadKeyboardCommands,
                onCommand: handlePadKeyboardCommand
            )
            .allowsHitTesting(false)
        }
    }

    private var isWorkspaceUnobstructed: Bool {
        viewModel.navigator.presentations.isEmpty
            && !viewModel.isMachinePickerPresented
            && !viewModel.isAccountMenuPresented
    }

    private var enabledPadKeyboardCommands: Set<GoatKeyboardCommand> {
        var commands: Set<GoatKeyboardCommand> = []
        if isWorkspaceUnobstructed {
            if !collapsed {
                commands.insert(.toggleSidebar)
            }
            if viewModel.canStartNewTask {
                commands.insert(.newTask)
            }
            if viewModel.machines.count > 1 {
                commands.insert(.cycleHost)
            }
        }
        if canNavigateBack {
            commands.insert(.back)
        }
        return commands
    }

    private var canNavigateBack: Bool {
        if !viewModel.navigator.presentations.isEmpty {
            return true
        }
        return collapsed ? !viewModel.navigator.path.isEmpty : viewModel.navigator.path.count > 1
    }

    private func handlePadKeyboardCommand(_ command: GoatKeyboardCommand) {
        switch command {
        case .toggleSidebar where !collapsed && isWorkspaceUnobstructed:
            withAnimation {
                columnVisibility = viewModel.toggledPadSidebar(from: columnVisibility)
            }
        case .newTask where viewModel.canStartNewTask && isWorkspaceUnobstructed:
            viewModel.startNewTask()
        case .back where canNavigateBack:
            viewModel.navigator.goBack()
        case .cycleHost where viewModel.machines.count > 1 && isWorkspaceUnobstructed:
            viewModel.isMachinePickerPresented = true
        default:
            break
        }
    }

    /// RN's list column width for this window (`createWorkspaceStackNavigator.ios.tsx:314,373-377`).
    private var listPaneWidth: CGFloat {
        WorkspaceInspectorLayout.listPaneWidth(viewportWidth: viewModel.inspectorViewportWidth)
    }

    /// The person's sidebar choice, except while the inspector needs the room (RN suppresses the sidebar without
    /// changing the person's choice, `lib/layout.ts:308-322`).
    private func splitVisibility(suppressed: Bool) -> Binding<NavigationSplitViewVisibility> {
        Binding(
            get: { WorkspaceSidebarChoice.shown(preferred: columnVisibility, suppressed: suppressed) },
            set: {
                if WorkspaceSidebarChoice.needsReassert(written: $0, suppressed: suppressed) { visibilityReasserts += 1 }
                columnVisibility = WorkspaceSidebarChoice.afterWrite($0, preferred: columnVisibility, suppressed: suppressed)
            }
        )
    }

    @ViewBuilder
    private var detailRoot: some View {
        if let first = viewModel.navigator.path.first {
            GoatRouteView(route: first)
                .id(first.screenIdentity)
        } else {
            WorkspaceEmptyDetail(
                slot: viewModel.navigator.activeSlot,
                onStartNewTask: viewModel.canStartNewTask ? { viewModel.startNewTask() } : nil
            )
        }
    }

    /// The pages pushed above the detail column's root page.
    private var detailTail: Binding<[GoatRoute]> {
        let navigator = viewModel.navigator
        return Binding(
            get: { Array(navigator.path.dropFirst()) },
            set: { tail in
                if let first = navigator.path.first {
                    navigator.path = [first] + tail
                }
            }
        )
    }

    private var primaryColumn: some View {
        let navigator = viewModel.navigator
        return WorkspaceRetainedSlots(viewModel: viewModel)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.screen.color.ignoresSafeArea())
            .safeAreaInset(edge: .bottom, spacing: 0) {
                WorkspaceGlassGroup {
                    HStack(spacing: 8) {
                        WorkspaceTabStrip(
                            slots: viewModel.padTabSlots,
                            selected: navigator.activeSlot,
                            needsYouCount: viewModel.needsYouCount,
                            onSelect: { slot in
                                switch slot {
                                case .tab(let tab): navigator.selectTab(tab)
                                case .settings: navigator.selectSettingsTab()
                                }
                            }
                        )
                        .padding(7)
                        .workspaceFloatingGlass(palette, in: RoundedRectangle(cornerRadius: 30, style: .continuous))
                        if showsCompose {
                            Button {
                                viewModel.startNewTask()
                            } label: {
                                Image(systemName: "square.and.pencil")
                                    .font(.title3.weight(.medium))
                                    .foregroundStyle(palette.icon.color)
                                    .frame(width: max(56, composeButtonDiameter), height: max(56, composeButtonDiameter))
                                    .workspaceFloatingGlass(palette, in: Circle(), interactive: true)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(
                                GoatL10n.string(
                                    .actionNewThread,
                                    locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                                )
                            )
                        }
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
            }
    }

    /// RN gives the collapsed iPad tab bar a New thread button while Threads is showing
    /// (`WorkspaceNativeTabs.ios.tsx:401-404`, `WorkspaceSidebarTabs.ios.tsx:60-62`).
    private var showsCompose: Bool {
        collapsed && !viewModel.navigator.isSettingsOpen && viewModel.selectedTab == .threads && viewModel.canStartNewTask
    }

    private func ensurePerSceneID() {
        if explicitSceneID == nil && storedSceneID.isEmpty {
            storedSceneID = UUID().uuidString
        }
    }

    private func restorePadSceneIfNeeded() {
        guard !hasRestoredPadScene else { return }
        hasRestoredPadScene = true
        ensurePerSceneID()
        guard let snapshot = AdaptiveSceneSnapshot.decoded(from: persistedSceneJSON) else {
            persistPadSceneState()
            return
        }
        if explicitSceneID == nil && !snapshot.sceneID.isEmpty {
            storedSceneID = snapshot.sceneID
        }
        columnVisibility = PadSceneRestorationCoordinator.restore(snapshot: snapshot, into: viewModel)
    }

    private func handlePadSceneHandoff(_ activity: NSUserActivity) {
        guard let snapshot = AdaptiveSceneSnapshot.from(userActivity: activity) else { return }
        hasRestoredPadScene = true
        if explicitSceneID == nil && !snapshot.sceneID.isEmpty {
            storedSceneID = snapshot.sceneID
        }
        columnVisibility = PadSceneRestorationCoordinator.applyHandoff(snapshot: snapshot, into: viewModel)
        if let json = snapshot.encodedJSON() {
            persistedSceneJSON = json
        }
    }

    private func persistPadSceneState() {
        ensurePerSceneID()
        let snapshot = PadSceneRestorationCoordinator.capture(
            sceneID: effectiveSceneID,
            viewModel: viewModel,
            columnVisibility: columnVisibility
        )
        if let json = snapshot.encodedJSON() {
            persistedSceneJSON = json
        }
    }

    private func openCurrentInNewWindow() {
        ensurePerSceneID()
        let snapshot = PadSceneRestorationCoordinator.makeNewWindowSnapshot(
            from: viewModel,
            columnVisibility: columnVisibility
        )
        if let onOpenNewWindow {
            onOpenNewWindow(snapshot)
        } else {
            _ = GoatMultiWindowLauncher.openNewWindow(snapshot: snapshot)
        }
    }
}

/// RN `WorkspaceEmptyDetail` (`features/layout/WorkspaceEmptyDetail.tsx:11-79`): Inbox and Library show a
/// blank detail; Settings asks for a page; the other tabs ask for a thread and offer New thread.
struct WorkspaceEmptyDetail: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @ScaledMetric(relativeTo: .largeTitle) private var symbolFrameSize: CGFloat = 34
    let slot: WorkspaceSlot
    /// `nil` while New thread has no screen to open; the button then stays hidden.
    let onStartNewTask: (() -> Void)?

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        switch slot {
        case .tab(.inbox), .tab(.library):
            palette.screen.color.ignoresSafeArea()
        case .settings:
            prompt(
                title: GoatL10n.string(.adaptiveEmptySettingTitle, locale: effectiveLocale),
                detail: GoatL10n.string(.adaptiveEmptySettingDetail, locale: effectiveLocale),
                showsNewThread: false
            )
        case .tab:
            prompt(
                title: GoatL10n.string(.adaptiveEmptyThreadTitle, locale: effectiveLocale),
                detail: GoatL10n.string(.adaptiveEmptyThreadDetail, locale: effectiveLocale),
                showsNewThread: true
            )
        }
    }

    private func prompt(title: String, detail: String, showsNewThread: Bool) -> some View {
        VStack(spacing: 12) {
            Image(systemName: "sidebar.left")
                .font(.largeTitle)
                .symbolRenderingMode(.hierarchical)
                .frame(minWidth: symbolFrameSize, minHeight: symbolFrameSize)
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(title)
                .font(.title3.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(detail)
                .font(.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
            if showsNewThread, let onStartNewTask {
                Button(action: onStartNewTask) {
                    Text(GoatL10n.string(.actionNewThread, locale: effectiveLocale))
                        .font(.body.weight(.semibold))
                        .foregroundStyle(palette.primaryForeground.color)
                        .padding(.horizontal, 20)
                        .padding(.vertical, 12)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.primary.color, in: Capsule())
                }
                .buttonStyle(.plain)
                .padding(.top, 8)
            }
        }
        .frame(maxWidth: 360)
        .padding(.horizontal, 40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.screen.color.ignoresSafeArea())
    }
}
