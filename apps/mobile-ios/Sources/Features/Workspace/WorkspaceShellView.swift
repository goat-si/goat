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
            .safeAreaInset(edge: .bottom, spacing: 0) {
                // RN returns no dock while the keyboard is up (`WorkspaceMuseDock.tsx:143`). No backing: lists
                // scroll beneath the floating dock.
                if !keyboard.isVisible {
                    WorkspaceMuseDock(viewModel: viewModel)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 6)
                }
            }
            .goatRouteDestinations()
        }
    }
}
