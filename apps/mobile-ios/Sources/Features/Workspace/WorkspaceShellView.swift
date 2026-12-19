import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The workspace shell (RN `WorkspaceRootScreen` + `AdaptiveWorkspaceLayout`):
/// - iPhone: one stack over the selected tab, with the floating `WorkspaceMuseDock` that leaves while the
///   keyboard is up. Pages push over the whole screen, dock included.
/// - iPad: `WorkspacePadShell`, the selected tab in the primary column and the workspace page in the detail.
/// The account popover overlays every tab. RN has no connection banner here; degraded connections show as the
/// quiet status pill beside the Threads wordmark.
public struct WorkspaceShellView: View {
    @Environment(\.goatPalette) private var palette
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    #endif
    @Bindable public var viewModel: WorkspaceViewModel
    @State private var keyboard = WorkspaceKeyboardState()
    @State private var pairAfterMachinesDismiss = false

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
            .onAppear { viewModel.navigator.usesColumns = layout.usesColumns }
            .onChange(of: layout) { _, next in viewModel.navigator.usesColumns = next.usesColumns }
        }
        .goatPresentations(viewModel.navigator)
        .environment(viewModel.navigator)
        .onChange(of: viewModel.navigator.path) { _, _ in
            // RN closes the popover when its screen loses focus (`AccountMenuPopover.tsx:117-124`).
            if viewModel.isAccountMenuPresented { viewModel.dismissAccountMenu() }
        }
        #if canImport(UIKit)
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
            keyboard.handle(.willShow)
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidShowNotification)) { _ in
            keyboard.handle(.didShow)
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidHideNotification)) { _ in
            keyboard.handle(.didHide)
        }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didEnterBackgroundNotification)) { _ in
            keyboard.handle(.enteredBackground)
        }
        #endif
        // Add Environment is the RN `SettingsEnvironmentNew` card, opened through the navigator
        // (`WorkspaceViewModel.presentPairing(route:)`, registered in `GoatAppDestinations`).
        .sheet(isPresented: $viewModel.isMachinePickerPresented, onDismiss: {
            // Pair machine closes Machines first, then opens Add Environment (FleetSwitcherSheet.tsx:135-138).
            if pairAfterMachinesDismiss {
                pairAfterMachinesDismiss = false
                viewModel.presentPairing()
            }
        }) {
            // Machines sheet (lane S1b). Library lists no "All machines" row (LibraryTabScreen.tsx:711).
            let surface = viewModel.selectedTab.machinePillSurface
            let fleetUI = viewModel.fleetUI
            FleetSwitcherSheetView(
                machines: FleetMachineSummary.fleet(
                    from: viewModel.snapshot?.machines ?? [],
                    threads: viewModel.snapshot?.threads ?? []
                ),
                selectedEnvironmentId: surface.allowsAllMachines
                    ? fleetUI.selectedEnvironmentId
                    : viewModel.librarySelectedMachineID?() ?? viewModel.snapshot?.activeMachine?.id,
                pinnedIds: fleetUI.pinnedIds,
                recentIds: fleetUI.recentIds,
                allowAllOption: surface.allowsAllMachines,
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
                        break
                    }
                },
                onTogglePin: { fleetUI.togglePin($0) },
                onPairMachine: { pairAfterMachinesDismiss = true }
            )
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
            .modifier(WorkspaceDockBar(isHidden: keyboard.isVisible) {
                WorkspaceMuseDock(viewModel: viewModel)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 6)
            })
            .goatRouteDestinations()
        }
    }
}

/// Mounts the floating dock at the bottom. RN returns no dock while the keyboard is up
/// (`WorkspaceMuseDock.tsx:143`). Lists scroll beneath the dock with no opaque bar behind it; on iOS 26 the dock
/// is a safe-area bar, so scroll views fade their content with a soft edge before it reaches the glass.
private struct WorkspaceDockBar<Dock: View>: ViewModifier {
    let isHidden: Bool
    @ViewBuilder let dock: () -> Dock

    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            content
                .scrollEdgeEffectStyle(.soft, for: .bottom)
                .safeAreaBar(edge: .bottom, spacing: 0) {
                    if !isHidden { dock() }
                }
        } else {
            fallback(content)
        }
        #else
        fallback(content)
        #endif
    }

    private func fallback(_ content: Content) -> some View {
        content.safeAreaInset(edge: .bottom, spacing: 0) {
            if !isHidden { dock() }
        }
    }
}

