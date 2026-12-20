import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Debounces and serializes live-event refreshes WITHOUT cancelling an already in-flight refresh
/// Task (preventing `CancellationError` from cancelling mid-flight `refreshSilently()` RPCs on send).
@MainActor
public final class LiveRefreshCoalescer {
    private var debounceTask: Task<Void, Never>?
    private var inFlightTask: Task<Void, Never>?
    private var pendingFollowUp: (@MainActor () async -> Void)?
    private var burstStart: ContinuousClock.Instant?

    public init() {}

    /// Schedules `action` after `debounceMs` if idle (bounded by `maxWaitMs` so sustained bursts never starve),
    /// or queues a single coalesced follow-up pass if a prior refresh is already executing — never cancelling
    /// the in-flight refresh.
    public func schedule(
        debounceMs: UInt64,
        maxWaitMs: UInt64 = 250,
        action: @escaping @MainActor () async -> Void
    ) {
        if inFlightTask != nil {
            pendingFollowUp = action
            return
        }
        let now = ContinuousClock.now
        let start = burstStart ?? now
        burstStart = start
        let elapsedMs: UInt64 = {
            let comps = (now - start).components
            let secs = max(0, comps.seconds)
            let attos = max(0, comps.attoseconds)
            return UInt64(secs) * 1_000 + UInt64(attos / 1_000_000_000_000_000)
        }()
        let remainingWait = elapsedMs >= maxWaitMs ? 0 : min(debounceMs, maxWaitMs - elapsedMs)
        debounceTask?.cancel()
        debounceTask = Task { @MainActor [weak self] in
            if remainingWait > 0 {
                try? await Task.sleep(for: .milliseconds(remainingWait))
            }
            guard let self, !Task.isCancelled else { return }
            self.debounceTask = nil
            self.burstStart = nil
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
        // Settings > Appearance & Language (device preferences): color scheme, theme per appearance, and locale.
        let appearance = SettingsPreferences.app.document.appearance
        let resolvedScheme = appearance.colorScheme ?? systemColorScheme
        let palette = GoatColorPalette.resolved(theme: appearance.theme(for: resolvedScheme), for: resolvedScheme)
        let activeLocale = GoatL10n.resolveAppLocale(preference: SettingsPreferences.app.document.resolvedLanguage)
        let _ = GoatL10n.syncActiveLocaleIfNeeded(activeLocale)
        WorkspaceShellView(viewModel: workspaceViewModel)
            .environment(\.goatPalette, palette)
            .environment(\.locale, activeLocale)
            .preferredColorScheme(appearance.colorScheme)
            .settingsTextSize(appearance.dynamicTypeSize)
            .tint(palette.focus.color)
            .settingsMemoryUndoObserver(workspace: workspaceViewModel)
            .onChange(of: scenePhase) { _, phase in
                ComposerDraftLifecycle.handleScenePhaseChange(phase, store: draftStore)
                if phase == .active {
                    (workspaceViewModel.client as? any LiveReconnectLifecycleClient)?.handleSceneDidBecomeActive()
                } else if phase == .background {
                    GoatImageCache.shared.trimMemory()
                }
                reportPresence(for: phase)
            }
            #if canImport(UIKit)
            .onReceive(NotificationCenter.default.publisher(for: UIApplication.didReceiveMemoryWarningNotification)) { _ in
                GoatImageCache.shared.trimMemory()
            }
            #endif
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
            .onReceive(
                NotificationCenter.default.publisher(for: .goatNotificationDeepLinkDidReceive)
                    .receive(on: DispatchQueue.main)
            ) { notification in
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
            .onReceive(
                NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)
                    .receive(on: DispatchQueue.main)
            ) { _ in
                // Live clients already observe `.goatLiveWorkspaceDidChange` directly on `WorkspaceViewModel`;
                // avoid queueing a duplicate refresh pass when both are active.
                if !workspaceViewModel.autoObservesLiveWorkspaceChanges {
                    workspaceViewModel.scheduleLiveRefresh(debounceMs: 80)
                }
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatLiveThreadDidChange)
                    .receive(on: DispatchQueue.main)
            ) { notification in
                guard !workspaceViewModel.isBlockedByCutover,
                      let info = notification.userInfo,
                      let scopedID = info["threadId"] as? String else { return }
                let rawID = (info["rawThreadId"] as? String) ?? HostScopedThreadID.rawThreadID(from: scopedID)
                let envID = info["environmentId"] as? String
                let activeOpen = Self.activeOpenThreadTarget(
                    in: workspaceViewModel,
                    scopedID: scopedID,
                    rawID: rawID,
                    envID: envID
                )
                guard let activeOpen,
                      let detailVM = workspaceViewModel.existingDetailViewModel(
                          for: activeOpen.threadID,
                          machineID: activeOpen.machineID
                      ) else { return }
                detailVM.handleLiveThreadNotification(info)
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

    private static func activeOpenThreadTarget(
        in workspace: WorkspaceViewModel,
        scopedID: String,
        rawID: String,
        envID: String?
    ) -> (threadID: String, machineID: String?)? {
        func matches(_ candidateThreadID: String, candidateEnv: String?) -> Bool {
            let idMatches = candidateThreadID == scopedID
                || candidateThreadID == rawID
                || HostScopedThreadID.rawThreadID(from: candidateThreadID) == rawID
            guard idMatches else { return false }
            if let envID, !envID.isEmpty,
               let candidateEnv, !candidateEnv.isEmpty,
               candidateEnv != envID
            {
                return false
            }
            return true
        }
        if let selected = workspace.selectedThreadID {
            let selectedEnv = workspace.selectedThreadMachineID ?? HostScopedThreadID.environmentID(from: selected)
            if matches(selected, candidateEnv: selectedEnv) {
                return (selected, selectedEnv ?? envID)
            }
        }
        for layer in workspace.navigator.presentations.reversed() {
            for route in (layer.path + [layer.root]).reversed() {
                if case .thread(.existing(let ref)) = route {
                    let refEnv = ref.environmentId.isEmpty ? nil : ref.environmentId
                    if matches(ref.threadId, candidateEnv: refEnv) {
                        return (ref.threadId, refEnv ?? envID)
                    }
                }
            }
        }
        for route in workspace.navigator.path.reversed() {
            if case .thread(.existing(let ref)) = route {
                let refEnv = ref.environmentId.isEmpty ? nil : ref.environmentId
                if matches(ref.threadId, candidateEnv: refEnv) {
                    return (ref.threadId, refEnv ?? envID)
                }
            }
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
