import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The workspace shell (RN `WorkspaceRootScreen` + `AdaptiveWorkspaceLayout`):
/// - iPhone: one stack over the selected tab, with the floating `WorkspaceMuseDock` that leaves while the
///   keyboard is up. Pages push over the whole screen, dock included.
/// - iPad: `WorkspacePadShell`, the selected tab in the primary column and the workspace page in the detail.
/// The account popover overlays every tab. RN has no connection banner here; a lost connection shows as the
/// quiet status pill beside the Threads wordmark.
public struct WorkspaceShellView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    #endif
    @Bindable public var viewModel: WorkspaceViewModel
    @State private var pairAfterMachinesDismiss = false
    @State private var didKickInitialRefresh = false

    public init(viewModel: WorkspaceViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        GeometryReader { proxy in
            let layout = resolvedLayout(proxy)
            Group {
                if viewModel.isBlockedByCutover {
                    cutoverBlockingView
                } else {
                    switch layout {
                    case .phoneDock:
                        phoneShell
                    case .padSplit, .padCollapsed:
                        WorkspacePadShell(viewModel: viewModel, collapsed: layout == .padCollapsed)
                    }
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
            .onAppear {
                viewModel.navigator.usesColumns = layout.usesColumns
                viewModel.inspectorViewportWidth = windowWidth(proxy)
                viewModel.inspectorHorizontalSafeArea = proxy.safeAreaInsets.leading + proxy.safeAreaInsets.trailing
            }
            .onChange(of: layout) { _, next in viewModel.navigator.usesColumns = next.usesColumns }
            .onChange(of: windowWidth(proxy)) { _, width in viewModel.inspectorViewportWidth = width }
            .onChange(of: proxy.safeAreaInsets.leading + proxy.safeAreaInsets.trailing) { _, inset in
                viewModel.inspectorHorizontalSafeArea = inset
            }
        }
        .goatPresentations(viewModel.navigator)
        .environment(viewModel.navigator)
        .onChange(of: viewModel.navigator.path) { _, _ in
            // RN closes the popover when its screen loses focus (`AccountMenuPopover.tsx:117-124`).
            if viewModel.isAccountMenuPresented { viewModel.dismissAccountMenu() }
            // Enforce detail VM LRU cap after nested thread routes pop.
            viewModel.trimDetailViewModelsToLRUCap()
        }
        // Add Environment is the RN `SettingsEnvironmentNew` card, opened through the navigator
        // (`WorkspaceViewModel.presentPairing(route:)`, registered in `GoatAppDestinations`).
        .sheet(isPresented: $viewModel.isMachinePickerPresented, onDismiss: {
            // Pair machine closes Machines first, then opens Add Environment (FleetSwitcherSheet.tsx:135-138).
            if pairAfterMachinesDismiss {
                pairAfterMachinesDismiss = false
                let hasMachines = !viewModel.machines.isEmpty
                viewModel.presentPairing(route: AddEnvironmentRoute(intent: hasMachines ? .addServer : .hub))
            }
        }) {
            // Machines sheet (lane S1b). Library lists no "All machines" row (LibraryTabScreen.tsx:711).
            let surface = viewModel.selectedTab.machinePillSurface
            let fleetUI = viewModel.fleetUI
            let sheet = MachinesSheetConfiguration.make(
                surface: surface,
                machines: viewModel.machines,
                threads: viewModel.threads,
                sharedSelection: fleetUI.selectedEnvironmentId,
                librarySelection: viewModel.librarySelectedMachineID?(),
                activeMachineID: viewModel.activeMachine?.id
            )
            FleetSwitcherSheetView(
                machines: sheet.machines,
                selectedEnvironmentId: sheet.selectedEnvironmentId,
                pinnedIds: fleetUI.pinnedIds,
                recentIds: fleetUI.recentIds,
                allowAllOption: sheet.allowAllOption,
                preserveOrder: sheet.preserveOrder,
                onSelectMachine: { environmentID in
                    switch fleetUI.recordPick(environmentID, from: surface) {
                    case .shared(let machineID):
                        Task { await viewModel.selectMachine(id: machineID) }
                    case .libraryOnly(let machineID):
                        if let pick = viewModel.libraryMachinePick {
                            pick(machineID)
                        } else {
                            // Until the Library tab registers its pick, Library follows the workspace machine.
                            Task { await viewModel.selectMachine(id: machineID) }
                        }
                    case .allMachines, .ignored:
                        // recordPick already cleared the shared pick, which Threads, Inbox and Bots filter on.
                        break
                    }
                },
                onTogglePin: { fleetUI.togglePin($0) },
                onPairMachine: { pairAfterMachinesDismiss = true }
            )
            .environment(\.goatPalette, palette)
        }
        // RN `NewTerminalSheet`: a form sheet with its own title bar and close (`ModalSheet.tsx:26-31`), opened from the
        // dock pill and the Terminals roster (`WorkspaceRootScreen.tsx:529,557-561`).
        .sheet(isPresented: $viewModel.isNewTerminalLauncherPresented) {
            NewTerminalSheetView(workspace: viewModel)
                .environment(\.goatPalette, palette)
        }
        .task {
            if !didKickInitialRefresh && (viewModel.loadPhase == .idle || viewModel.didHydrateFromHotShell) {
                await viewModel.refresh()
                if !Task.isCancelled {
                    didKickInitialRefresh = true
                }
            }
        }
    }

    /// The whole window's width, safe areas included (RN `useWindowDimensions`, used by the inspector rule).
    private func windowWidth(_ proxy: GeometryProxy) -> CGFloat {
        proxy.size.width + proxy.safeAreaInsets.leading + proxy.safeAreaInsets.trailing
    }

    private func resolvedLayout(_ proxy: GeometryProxy) -> WorkspaceShellLayout {
        #if os(iOS)
        let isPad = UIDevice.current.userInterfaceIdiom == .pad
        let regular = horizontalSizeClass == .regular
        #else
        let isPad = false
        let regular = true
        #endif
        return WorkspaceShellLayout.resolve(
            isPad: isPad,
            horizontalSizeClassIsRegular: regular,
            width: proxy.size.width + proxy.safeAreaInsets.leading + proxy.safeAreaInsets.trailing,
            height: proxy.size.height + proxy.safeAreaInsets.top + proxy.safeAreaInsets.bottom,
            horizontalSafeArea: proxy.safeAreaInsets.leading + proxy.safeAreaInsets.trailing
        )
    }

    // MARK: - Cutover Blocking Gate

    private var cutoverBlockingView: some View {
        VStack(spacing: 16) {
            BotDrawnFace(drawing: .goat(), size: 40)
            Text(GoatL10n.sourceText("Keychain cutover required", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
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

    // MARK: - iPhone

    private var phoneShell: some View {
        @Bindable var navigator = viewModel.navigator
        return NavigationStack(path: $navigator.path) {
            VStack(spacing: 0) {
                if viewModel.cutoverState.needsAttentionBanner {
                    KeychainCutoverMigrationBanner(state: viewModel.cutoverState) {
                        Task { await viewModel.retryCutoverMigration() }
                    }
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.top, 8)
                }
                WorkspaceRetainedSlots(viewModel: viewModel)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.screen.color.ignoresSafeArea())
            .modifier(WorkspaceDockBar {
                WorkspaceMuseDock(viewModel: viewModel)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 6)
            })
            .goatRouteDestinations()
        }
    }
}

/// Mounts the floating dock at the bottom and isolates iPhone keyboard visibility notifications strictly
/// to this modifier so keyboard show/hide inside a thread or bot chat never re-evaluates `WorkspaceShellView`
/// or any retained tab root (1:1 parity with RN `WorkspaceRootScreen.keyboard-perf.test.tsx`).
/// The 4 `.onReceive` subscriptions live on a persistent zero-size `.background { Color.clear ... }` attached
/// to the always-mounted `content` so hiding the dock when the keyboard opens NEVER tears down the listeners.
/// RN returns no dock while the keyboard is up (`WorkspaceMuseDock.tsx:143`). Lists scroll beneath the dock
/// with no opaque bar behind it; on iOS 26 the dock is a safe-area bar, so scroll views fade their content
/// with a soft edge before it reaches the glass.
private struct WorkspaceDockBar<Dock: View>: ViewModifier {
    @State private var keyboard = WorkspaceKeyboardState()
    @ViewBuilder let dock: () -> Dock

    func body(content: Content) -> some View {
        let observed = content.background {
            Color.clear
                #if canImport(UIKit)
                .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { note in
                    handleShow(.willShow, note)
                }
                .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidShowNotification)) { note in
                    handleShow(.didShow, note)
                }
                .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidHideNotification)) { _ in
                    keyboard.handle(.didHide)
                }
                .onReceive(NotificationCenter.default.publisher(for: UIApplication.didEnterBackgroundNotification)) { _ in
                    keyboard.handle(.enteredBackground)
                }
                #endif
        }
        #if os(iOS)
        if #available(iOS 26.0, *) {
            observed
                .scrollEdgeEffectStyle(.soft, for: .bottom)
                .safeAreaBar(edge: .bottom, spacing: 0) {
                    if !keyboard.isVisible {
                        dock()
                    }
                }
        } else {
            fallback(observed)
        }
        #else
        fallback(observed)
        #endif
    }

    private func fallback<V: View>(_ content: V) -> some View {
        content.safeAreaInset(edge: .bottom, spacing: 0) {
            if !keyboard.isVisible {
                dock()
            }
        }
    }

    #if canImport(UIKit)
    /// UIKit sends the screen the keyboard is on as the notification's object, with its bounds already turned.
    private func handleShow(_ event: WorkspaceKeyboardState.Event, _ note: Notification) {
        keyboard.handle(
            event,
            endFrame: note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect,
            screen: (note.object as? UIScreen)?.bounds,
            isTyping: UIResponder.workspaceFocused() is any UIKeyInput
        )
    }
    #endif
}

#if canImport(UIKit)
private extension UIResponder {
    private static weak var workspaceReported: UIResponder?

    static func workspaceFocused() -> UIResponder? {
        workspaceReported = nil
        // An action sent to nil goes to the first responder.
        UIApplication.shared.sendAction(#selector(workspaceReportFocus), to: nil, from: nil, for: nil)
        return workspaceReported
    }

    @objc func workspaceReportFocus() { UIResponder.workspaceReported = self }
}
#endif

