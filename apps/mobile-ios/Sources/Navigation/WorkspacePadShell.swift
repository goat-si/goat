import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// iPad workspace (RN `createWorkspaceStackNavigator.ios.tsx:340-445`, `WorkspaceNativeTabs.ios.tsx:376-405`):
/// the selected tab fills the primary column with the tab bar at its bottom (four tabs and Settings), the
/// workspace page fills the detail column, and a `sidebar.left` button in the detail bar toggles the column.
/// Without room for columns the primary column shows alone and pages push over it. Both are the same split view, which folds
/// into one column, so an open page keeps its state (a draft in an editor) while the window is resized.
struct WorkspacePadShell: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @SceneStorage(AdaptiveSceneSnapshot.padShellStorageKey) private var persistedSceneJSON: String = ""
    @SceneStorage(AdaptiveSceneSnapshot.padShellSceneIDStorageKey) private var storedSceneID: String = ""
    @ScaledMetric(relativeTo: .title3) private var composeButtonDiameter: CGFloat = 56
    let viewModel: WorkspaceViewModel
    /// The window has room for one column only.
    private let isNarrow: Bool
    let explicitSceneID: String?
    let onOpenNewWindow: ((AdaptiveSceneSnapshot) -> Void)?
    /// The split view is folded into one column. It follows `isNarrow` when no page is moving.
    @State private var collapsed: Bool
    /// The files column stays closed until UIKit has unfolded the split view, which it does a moment after `collapsed` ends.
    /// Opened before that, the column never shows, and the list can be missing too.
    @State private var holdsFilesColumn: Bool
    /// Counts the changes of `collapsed`, so that each one waits for UIKit anew.
    @State private var foldChanges = 0
    @State private var pageMotion = WorkspacePageMotion()
    @State private var columnVisibility: NavigationSplitViewVisibility = WorkspaceSidebarChoice.visible
    /// Bumped when the split view must be told the suppressed visibility again.
    @State private var visibilityReasserts = 0
    @State private var hasRestoredPadScene = false
    /// The open command palette, or nil.
    @State private var commandPalette: WorkspaceCommandPaletteModel?
    @State private var listPresence = WorkspaceListPresence()

    init(
        viewModel: WorkspaceViewModel,
        collapsed: Bool,
        sceneID: String? = nil,
        onOpenNewWindow: ((AdaptiveSceneSnapshot) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        isNarrow = collapsed
        _collapsed = State(initialValue: collapsed)
        _holdsFilesColumn = State(initialValue: collapsed)
        self.explicitSceneID = sceneID
        self.onOpenNewWindow = onOpenNewWindow
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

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
        let shownCompactColumn: NavigationSplitViewColumn = navigator.path.isEmpty ? .sidebar : .detail
        NavigationSplitView(
            columnVisibility: splitVisibility(suppressed: suppressed), preferredCompactColumn: compactColumn(shownCompactColumn)
        ) {
            primaryColumn
                .onAppear { if listPresence.appear(), collapsed { navigator.path.removeAll() } }
                .onDisappear { listPresence.isOnScreen = false }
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
                    .toolbar { if !collapsed { detailToolbar } }
                    .goatRouteDestinations()
            }
        }
        .navigationSplitViewStyle(.balanced)
        // The split view's own trailing column, as RN's UIKit inspector column is the split controller's
        // (`createWorkspaceStackNavigator.ios.tsx:364-382`): pages pushed in the detail column do not hide it.
        .workspaceFilesInspector(viewModel, isFolded: holdsFilesColumn)
        .task(id: foldChanges) {
            guard !collapsed else { return }
            await pageMotion.untilUnfolded()
            if !Task.isCancelled { holdsFilesColumn = false }
        }
        // A window can be too narrow for two columns and still have a regular width.
        .environment(\.horizontalSizeClass, collapsed ? .compact : .regular)
        .background { WorkspacePageMotionReader(motion: pageMotion) }
        .onChange(of: isNarrow) { _, narrow in
            pageMotion.whenStill { fold(narrow) }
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
            GoatHardwareKeyboardCommandsHost(enabledCommands: enabledKeyboardCommands, onCommand: handleKeyboardCommand)
                .allowsHitTesting(false)
        }
        .background { WorkspacePadShortcutButtons(enabled: enabledKeyboardCommands, perform: handleKeyboardCommand) }
        .overlay {
            if let commandPalette {
                WorkspaceCommandPaletteView(model: commandPalette, onRun: runPaletteItem, onClose: closePalette)
                    .transition(.opacity)
            }
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: commandPalette == nil)
        .onChange(of: isWorkspaceUnobstructed) { _, unobstructed in
            if !unobstructed { closePalette() }
        }
    }

    private func fold(_ narrow: Bool) {
        guard collapsed != narrow else { return }
        collapsed = narrow
        holdsFilesColumn = true
        foldChanges += 1
    }

    private var commands: WorkspacePadCommands { WorkspacePadCommands(workspace: viewModel, collapsed: collapsed) }

    @ToolbarContentBuilder
    private var detailToolbar: some ToolbarContent {
        ToolbarItem(placement: .navigation) {
            Button {
                withAnimation { columnVisibility = viewModel.toggledPadSidebar(from: columnVisibility) }
            } label: {
                Image(systemName: "sidebar.left")
            }
            .tint(palette.icon.color)
            .accessibilityLabel(GoatL10n.sourceText("Toggle sidebar", locale: effectiveLocale))
        }
        if canOpenNewWindow, sceneSyncSnapshot.selectedThreadID != nil || sceneSyncSnapshot.settingsRouteRawValue != nil {
            ToolbarItem(placement: .primaryAction) {
                Button(action: openCurrentInNewWindow) {
                    Image(systemName: "rectangle.badge.plus")
                }
                .tint(palette.icon.color)
                .accessibilityLabel(GoatL10n.sourceText("Open in new window", locale: effectiveLocale))
            }
        }
    }

    /// False while a sheet or popover covers the workspace, when the shell's shortcuts are off.
    private var isWorkspaceUnobstructed: Bool { commands.isUnobstructed }

    /// The open palette takes the numbers, arrows and Escape for its own rows.
    private var enabledKeyboardCommands: Set<GoatKeyboardCommand> {
        guard commandPalette != nil else { return commands.enabled }
        return Set((1...9).map { .threadJump($0) }).union([.commandPalette, .paletteNext, .palettePrevious, .paletteDismiss])
    }

    private func handleKeyboardCommand(_ command: GoatKeyboardCommand) {
        if let commandPalette {
            switch command {
            case .commandPalette, .paletteDismiss: closePalette()
            case .paletteNext: commandPalette.moveSelection(by: 1)
            case .palettePrevious: commandPalette.moveSelection(by: -1)
            case .threadJump(let number): commandPalette.item(numbered: number).map(runPaletteItem)
            default: break
            }
        } else {
            apply(commands.perform(command))
        }
    }

    private func apply(_ outcome: WorkspacePadCommands.Outcome) {
        switch outcome {
        case .ignored, .handled:
            break
        case .toggleSidebar:
            withAnimation { columnVisibility = viewModel.toggledPadSidebar(from: columnVisibility) }
        case .togglePalette:
            viewModel.navigator.effects.dismissKeyboard()
            commandPalette = WorkspaceCommandPaletteModel(items: WorkspaceCommandPalette.items(
                workspace: viewModel, commands: commands, locale: effectiveLocale
            ))
        case .focusSearch:
            if !collapsed, viewModel.inspectorSuppressesSidebar || columnVisibility == .detailOnly {
                withAnimation { columnVisibility = viewModel.toggledPadSidebar(from: columnVisibility) }
            }
            Task { await viewModel.focusThreadsSearch(collapsed: collapsed) }
        }
    }

    private func runPaletteItem(_ item: WorkspaceCommandPaletteItem) {
        closePalette()
        apply(viewModel.runPaletteItem(item, commands: commands))
    }

    private func closePalette() { commandPalette = nil }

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
                // Folding into one column is no choice of the person.
                guard !collapsed else { return }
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

    /// The column a window without room for two shows: the page when one is open, else the list. SwiftUI answers every step
    /// back with the list, also a step onto a page below, so the pages close only when the list itself came back.
    private func compactColumn(_ shown: NavigationSplitViewColumn) -> Binding<NavigationSplitViewColumn> {
        let navigator = viewModel.navigator
        return Binding(
            get: { shown },
            set: { column in
                guard collapsed, column == .sidebar else { return }
                if navigator.path.count == 1 || listPresence.isOnScreen {
                    navigator.path.removeAll()
                } else {
                    listPresence.expect()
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
                            .accessibilityLabel(GoatL10n.string(.actionNewThread, locale: effectiveLocale))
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

/// Whether the list column is on the screen, and whether it is about to be: holding Back jumps over the pages to the list, which
/// appears just after SwiftUI answers. A plain object, so that it draws nothing again.
@MainActor
private final class WorkspaceListPresence {
    var isOnScreen = false
    private var expectedUntil: ContinuousClock.Instant?

    func expect() { expectedUntil = .now + .milliseconds(500) }

    /// True when the list was expected.
    func appear() -> Bool {
        isOnScreen = true
        defer { expectedUntil = nil }
        return expectedUntil.map { .now < $0 } ?? false
    }
}

/// Tells when no page slides in or out. A split view that folds or unfolds while one does loses the step back, and ends with
/// nothing in either column of the wide window.
@MainActor
private final class WorkspacePageMotion {
    private var next: (() -> Void)?
    private var isWaiting = false
    #if canImport(UIKit)
    weak var view: UIView?
    #endif

    /// Runs the action when the pages are still, at once when they already are. A later action takes its place.
    func whenStill(_ action: @escaping () -> Void) {
        next = action
        if !isWaiting { check() }
    }

    /// Returns when UIKit shows the columns again and nothing in the split view moves. UIKit tells this only to the delegate of the
    /// split view, which belongs to SwiftUI, so it is asked here until it holds for two looks in a row.
    func untilUnfolded() async {
        #if canImport(UIKit)
        var calmLooks = 0
        while calmLooks < 2, !Task.isCancelled {
            calmLooks = isUnfolded ? calmLooks + 1 : 0
            try? await Task.sleep(for: .milliseconds(20))
        }
        #endif
    }

    private func check() {
        isWaiting = waitForPage()
        guard !isWaiting else { return }
        let action = next
        next = nil
        action?()
    }

    /// False when no page moves.
    private func waitForPage() -> Bool {
        #if canImport(UIKit)
        guard let move = view?.window?.rootViewController.flatMap(Self.pageTransition(in:)) else { return false }
        // The next turn, when UIKit has put the page in its place.
        return move.animate(alongsideTransition: nil) { [weak self] _ in Task { self?.check() } }
        #else
        return false
        #endif
    }

    #if canImport(UIKit)
    private var isUnfolded: Bool {
        guard let split = view?.window?.rootViewController.flatMap(Self.splitView(in:)) else { return false }
        return !split.isCollapsed && split.transitionCoordinator == nil
    }

    private static func splitView(in controller: UIViewController) -> UISplitViewController? {
        controller as? UISplitViewController ?? controller.children.lazy.compactMap(splitView(in:)).first
    }

    /// A window that turns or is resized has a transition too, without a page that leaves.
    private static func pageTransition(in controller: UIViewController) -> (any UIViewControllerTransitionCoordinator)? {
        if controller is UINavigationController, let move = controller.transitionCoordinator, move.viewController(forKey: .from) != nil {
            return move
        }
        return controller.children.lazy.compactMap(pageTransition(in:)).first
    }
    #endif
}

/// Gives `WorkspacePageMotion` a view in the window of the workspace.
private struct WorkspacePageMotionReader: View {
    let motion: WorkspacePageMotion

    var body: some View {
        #if canImport(UIKit)
        Reader(motion: motion).allowsHitTesting(false).accessibilityHidden(true)
        #else
        Color.clear
        #endif
    }

    #if canImport(UIKit)
    private struct Reader: UIViewRepresentable {
        let motion: WorkspacePageMotion

        func makeUIView(context: Context) -> UIView {
            let view = UIView()
            view.isUserInteractionEnabled = false
            motion.view = view
            return view
        }

        func updateUIView(_ view: UIView, context: Context) { motion.view = view }
    }
    #endif
}

/// RN `WorkspaceEmptyDetail` (`features/layout/WorkspaceEmptyDetail.tsx:11-79`), which leaves Inbox and Library blank. Here
/// every tab says what to choose from its list; Bots and Threads also offer New thread.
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

    struct Prompt: Equatable {
        let title: String
        let detail: String
        var offersNewThread = false
    }

    static func prompt(for slot: WorkspaceSlot, locale: Locale) -> Prompt {
        switch slot {
        case .tab(.inbox):
            Prompt(
                title: GoatL10n.sourceText("Select a request", ko: "요청을 선택하세요", locale: locale),
                detail: GoatL10n.sourceText("Choose a request from the inbox to open it here.", ko: "받은함에서 요청을 선택하면 여기에 열립니다.", locale: locale)
            )
        case .tab(.library):
            Prompt(
                title: GoatL10n.sourceText("Select an item", ko: "항목을 선택하세요", locale: locale),
                detail: GoatL10n.sourceText(
                    "Choose something from the library to open it here.", ko: "라이브러리에서 항목을 선택하면 여기에 열립니다.", locale: locale
                )
            )
        case .settings:
            Prompt(title: GoatL10n.string(.adaptiveEmptySettingTitle, locale: locale), detail: GoatL10n.string(.adaptiveEmptySettingDetail, locale: locale))
        case .tab(.bots), .tab(.threads):
            Prompt(
                title: GoatL10n.string(.adaptiveEmptyThreadTitle, locale: locale),
                detail: GoatL10n.string(.adaptiveEmptyThreadDetail, locale: locale), offersNewThread: true
            )
        }
    }

    var body: some View {
        let prompt = Self.prompt(for: slot, locale: effectiveLocale)
        VStack(spacing: 12) {
            Image(systemName: "sidebar.left")
                .font(.largeTitle)
                .symbolRenderingMode(.hierarchical)
                .frame(minWidth: symbolFrameSize, minHeight: symbolFrameSize)
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(prompt.title)
                .font(.title3.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(prompt.detail)
                .font(.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
            if prompt.offersNewThread, let onStartNewTask {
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
