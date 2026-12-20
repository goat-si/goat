import SwiftUI

/// Debounces and serializes live-event refreshes WITHOUT cancelling an already in-flight refresh
/// Task (preventing `CancellationError` from cancelling mid-flight `refreshSilently()` RPCs on send).
@MainActor
public final class LiveRefreshCoalescer {
    private var debounceTask: Task<Void, Never>?
    private var inFlightTask: Task<Void, Never>?
    private var pendingFollowUp: (@MainActor () async -> Void)?

    public init() {}

    /// Schedules `action` after `debounceMs` if idle, or queues a single coalesced follow-up pass
    /// if a prior refresh is already executing — never cancelling the in-flight refresh.
    public func schedule(debounceMs: UInt64, action: @escaping @MainActor () async -> Void) {
        if inFlightTask != nil {
            pendingFollowUp = action
            return
        }
        debounceTask?.cancel()
        debounceTask = Task { @MainActor [weak self] in
            if debounceMs > 0 {
                try? await Task.sleep(for: .milliseconds(debounceMs))
            }
            guard let self, !Task.isCancelled else { return }
            self.debounceTask = nil
            self.runSerialLoop(initial: action)
        }
    }

    private func runSerialLoop(initial: @escaping @MainActor () async -> Void) {
        inFlightTask = Task { @MainActor [weak self] in
            var next: (@MainActor () async -> Void)? = initial
            while let current = next {
                await current()
                guard let self else { break }
                next = self.pendingFollowUp
                self.pendingFollowUp = nil
            }
            self?.inFlightTask = nil
        }
    }

    public func waitForIdle() async {
        while debounceTask != nil || inFlightTask != nil {
            if let task = debounceTask { await task.value }
            if let task = inFlightTask { await task.value }
        }
    }
}

/// Root SwiftUI container connecting `GoatAppIdentity`, `ProtectedDataGate`, shared `BootstrapCutoverGate`,
/// `GoatCoreClientProtocol`, and `WorkspaceShellView`.
public struct GoatAppRootView: View {
    @Environment(\.colorScheme) private var systemColorScheme
    @Environment(\.scenePhase) private var scenePhase
    @State private var workspaceViewModel: WorkspaceViewModel
    @State private var workspaceRefreshCoalescer = LiveRefreshCoalescer()
    @State private var threadRefreshCoalescer = LiveRefreshCoalescer()
    @State private var draftLifecycleObserver: ComposerDraftLifecycleObserver
    private let draftStore: ComposerDraftStore

    public init(
        client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient(),
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil,
        cutoverGate: BootstrapCutoverGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil,
        draftStore: ComposerDraftStore = .live
    ) {
        let resolvedGate = cutoverGate ?? migrator.map { BootstrapCutoverGate(migrator: $0) }
        let workspace = WorkspaceViewModel(
            client: client,
            identity: identity,
            protectedDataGate: protectedDataGate,
            cutoverGate: resolvedGate
        )
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        _workspaceViewModel = State(initialValue: workspace)
        self.draftStore = draftStore
        _draftLifecycleObserver = State(initialValue: ComposerDraftLifecycleObserver(store: draftStore))
    }

    public var body: some View {
        // Settings > Appearance (device preferences): color scheme and the theme per appearance.
        let appearance = SettingsPreferences.app.document.appearance
        let resolvedScheme = appearance.colorScheme ?? systemColorScheme
        let palette = GoatColorPalette.resolved(theme: appearance.theme(for: resolvedScheme), for: resolvedScheme)
        WorkspaceShellView(viewModel: workspaceViewModel)
            .environment(\.goatPalette, palette)
            .preferredColorScheme(appearance.colorScheme)
            .settingsTextSize(appearance.dynamicTypeSize)
            .tint(palette.focus.color)
            .settingsMemoryUndoObserver(workspace: workspaceViewModel)
            .onChange(of: scenePhase) { _, phase in
                ComposerDraftLifecycle.handleScenePhaseChange(phase, store: draftStore)
                if phase == .active {
                    (workspaceViewModel.client as? any LiveReconnectLifecycleClient)?.handleSceneDidBecomeActive()
                }
                reportPresence(for: phase)
            }
            .onChange(of: workspaceViewModel.selectedTab) { _, _ in
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.selectedThreadID) { _, _ in
                reportPresence(for: scenePhase)
            }
            .onAppear {
                if let pending = PendingNotificationDeepLinkStore.shared.takePending() {
                    _ = workspaceViewModel.navigator.open(pending)
                }
                reportPresence(for: scenePhase)
            }
            .onReceive(NotificationCenter.default.publisher(for: .goatNotificationDeepLinkDidReceive)) { notification in
                if let link = PendingNotificationDeepLinkStore.shared.takePending()
                    ?? (notification.userInfo?["link"] as? GoatDeepLink) {
                    _ = workspaceViewModel.navigator.open(link)
                }
            }
            // RN app links (`App.tsx:231-257`): goat2://inbox, goat2://threads/<machine>/<thread>, settings/...,
            // plus Pen pairing links routed via `#6695` + `#6705` (`navigator.open(url:)`).
            .onOpenURL { url in
                _ = workspaceViewModel.navigator.open(url: url)
            }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)) { _ in
                guard !workspaceViewModel.isBlockedByCutover else { return }
                let workspace = workspaceViewModel
                workspaceRefreshCoalescer.schedule(debounceMs: 120) {
                    await workspace.refresh()
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveThreadDidChange)) { notification in
                guard !workspaceViewModel.isBlockedByCutover,
                      let info = notification.userInfo,
                      let scopedID = info["threadId"] as? String else { return }
                let rawID = (info["rawThreadId"] as? String) ?? HostScopedThreadID.rawThreadID(from: scopedID)
                let envID = info["environmentId"] as? String
                let activeOpenThreadID = Self.activeOpenThreadID(
                    in: workspaceViewModel,
                    scopedID: scopedID,
                    rawID: rawID
                )
                guard let activeOpenThreadID else { return }
                let detailVM = workspaceViewModel.detailViewModel(for: activeOpenThreadID, machineID: envID)
                threadRefreshCoalescer.schedule(debounceMs: 100) {
                    await detailVM.refreshSilently(afterSave: false)
                }
            }
    }

    private func reportPresence(for phase: ScenePhase) {
        let activeThreads = workspaceViewModel.selectedThreadID.map { [$0] } ?? []
        let mode: String = workspaceViewModel.navigator.isSettingsOpen
            ? "settings"
            : workspaceViewModel.selectedTab.rawValue
        let presence = ClientPresenceState(
            focused: phase == .active,
            visible: phase != .background,
            mode: mode,
            activeThreadIDs: activeThreads
        )
        (workspaceViewModel.client as? any LivePresenceAndPushClient)?.updateClientPresence(presence)
    }

    private static func activeOpenThreadID(
        in workspace: WorkspaceViewModel,
        scopedID: String,
        rawID: String
    ) -> String? {
        if let selected = workspace.selectedThreadID,
           selected == scopedID || selected == rawID || HostScopedThreadID.rawThreadID(from: selected) == rawID {
            return selected
        }
        if case .thread(.existing(let ref)) = workspace.navigator.path.last,
           ref.threadId == scopedID || ref.threadId == rawID || HostScopedThreadID.rawThreadID(from: ref.threadId) == rawID {
            return ref.threadId
        }
        return nil
    }
}

#if DEBUG
#Preview("GOAT 2 Native — Dark") {
    GoatAppRootView(client: PreviewGoatCoreClient(), identity: .preview)
        .preferredColorScheme(.dark)
}

#Preview("GOAT 2 Native — Light") {
    GoatAppRootView(client: PreviewGoatCoreClient(), identity: .preview)
        .preferredColorScheme(.light)
}
#endif
