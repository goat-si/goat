import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Resolved on-screen presence bundle emitted to both `SetClientPresence` RPCs (`S1-01`)
/// and local `ForegroundPresenceStore` (`S5-02` foreground push suppression).
public struct ResolvedOnScreenPresence: Sendable, Equatable {
    public let presence: ClientPresenceState
    public let foregroundSnapshot: ForegroundPresenceSnapshot

    public init(presence: ClientPresenceState, foregroundSnapshot: ForegroundPresenceSnapshot) {
        self.presence = presence
        self.foregroundSnapshot = foregroundSnapshot
    }
}

/// Pure resolver computing which thread or GOAT Bot session is actively visible on screen (`S1-01`)
/// from scene phase, tab/settings state, navigation stack/modals, and hydrated bot roster items.
public enum OnScreenPresenceResolver {
    public static func resolve(
        scenePhase: AppSceneLifecyclePhase,
        selectedTab: WorkspaceTab,
        isSettingsOpen: Bool,
        path: [GoatRoute],
        presentations: [GoatPresentedLayer],
        bots: [BotRosterItem]
    ) -> ResolvedOnScreenPresence {
        let isActive = (scenePhase == .active)
        let isVisible = (scenePhase != .background)
        let mode = isSettingsOpen ? "settings" : selectedTab.rawValue

        guard isVisible, !isSettingsOpen else {
            let presence = ClientPresenceState(
                focused: isActive,
                visible: isVisible,
                mode: mode,
                activeThreadIDs: []
            )
            let snapshot = ForegroundPresenceSnapshot(
                isAppActive: isActive,
                isVisible: isVisible,
                mode: mode,
                activeThreadIDs: [],
                activeBotID: nil,
                activeEnvironmentID: nil
            )
            return ResolvedOnScreenPresence(presence: presence, foregroundSnapshot: snapshot)
        }

        let topRoute: GoatRoute? = {
            if let topLayer = presentations.last {
                return topLayer.path.last ?? topLayer.root
            }
            return path.last
        }()

        var activeThreads: [String] = []
        var activeBotID: String?
        var activeEnvironmentID: String?

        switch topRoute {
        case .thread(.existing(let ref)):
            let scoped = hostScopedThreadID(threadID: ref.threadId, environmentID: ref.environmentId)
            if !scoped.isEmpty {
                activeThreads = [scoped]
            }
            activeEnvironmentID = ref.environmentId.isEmpty
                ? HostScopedThreadID.environmentID(from: scoped)
                : ref.environmentId

        case .goatBot(let requestedBotID, let rosterEnvironmentID):
            let matchedBot = resolveVisibleBot(
                requestedBotID: requestedBotID,
                rosterEnvironmentID: rosterEnvironmentID,
                bots: bots
            )
            let resolvedBotID = matchedBot?.id ?? requestedBotID?.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedEnvID = matchedBot?.machineID ?? rosterEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines)
            activeBotID = (resolvedBotID?.isEmpty == false) ? resolvedBotID : nil
            activeEnvironmentID = (resolvedEnvID?.isEmpty == false) ? resolvedEnvID : nil
            if let sessionThread = matchedBot?.activeThreadID?.trimmingCharacters(in: .whitespacesAndNewlines),
               !sessionThread.isEmpty {
                let scoped = hostScopedThreadID(threadID: sessionThread, environmentID: activeEnvironmentID ?? "")
                if !scoped.isEmpty {
                    activeThreads = [scoped]
                }
            }

        default:
            break
        }

        let presence = ClientPresenceState(
            focused: isActive,
            visible: isVisible,
            mode: mode,
            activeThreadIDs: activeThreads
        )
        let snapshot = ForegroundPresenceSnapshot(
            isAppActive: isActive,
            isVisible: isVisible,
            mode: mode,
            activeThreadIDs: activeThreads,
            activeBotID: activeBotID,
            activeEnvironmentID: activeEnvironmentID
        )
        return ResolvedOnScreenPresence(presence: presence, foregroundSnapshot: snapshot)
    }

    private static func resolveVisibleBot(
        requestedBotID: String?,
        rosterEnvironmentID: String?,
        bots: [BotRosterItem]
    ) -> BotRosterItem? {
        let trimmedBot = requestedBotID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedEnv = rosterEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let hasEnv = (trimmedEnv?.isEmpty == false)
        if let trimmedBot, !trimmedBot.isEmpty {
            if let trimmedEnv, hasEnv {
                // Strictly require both botId and environmentId match to prevent cross-host collision.
                return bots.first(where: { $0.id == trimmedBot && $0.machineID == trimmedEnv })
            }
            return bots.first(where: { $0.id == trimmedBot })
        }
        let pool: [BotRosterItem] = if let trimmedEnv, hasEnv {
            bots.filter { $0.machineID == trimmedEnv }
        } else {
            bots
        }
        return pool.first(where: { Self.isMainBotID($0.id) }) ?? pool.first
    }

    private static func isMainBotID(_ id: String) -> Bool {
        let lower = id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return lower == "goat" || lower == "bot-main" || lower == "main"
    }

    private static func hostScopedThreadID(threadID: String, environmentID: String) -> String {
        let trimmedThread = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedThread.isEmpty else { return "" }
        if HostScopedThreadID.environmentID(from: trimmedThread) != nil {
            return trimmedThread
        }
        let trimmedEnv = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedEnv.isEmpty else { return trimmedThread }
        return HostScopedThreadID.format(environmentID: trimmedEnv, threadID: trimmedThread)
    }
}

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

/// Lazy root state holder created strictly once per mounted `GoatAppRootView` via `@StateObject`'s
/// `@autoclosure`, preventing SwiftUI `WindowGroup` re-evaluations from eagerly allocating and leaking
/// throwaway `WorkspaceViewModel` + `GoatNavigator` + destination registries on every frame.
@MainActor
private final class GoatAppRootContainer: ObservableObject {
    let workspaceViewModel: WorkspaceViewModel
    let draftLifecycleObserver: ComposerDraftLifecycleObserver

    init(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity,
        protectedDataGate: ProtectedDataGate?,
        cutoverGate: BootstrapCutoverGate?,
        migrator: LegacyExpoSecureStoreMigrator?,
        draftStore: ComposerDraftStore
    ) {
        GoatAppRootView.rootContainerCreationCountForTesting &+= 1
        let resolvedGate = cutoverGate ?? migrator.map { BootstrapCutoverGate(migrator: $0) }
        let workspace = WorkspaceViewModel(
            client: client,
            identity: identity,
            protectedDataGate: protectedDataGate,
            cutoverGate: resolvedGate
        )
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        self.workspaceViewModel = workspace
        self.draftLifecycleObserver = ComposerDraftLifecycleObserver(store: draftStore)
    }
}

/// Root SwiftUI container connecting `GoatAppIdentity`, `ProtectedDataGate`, shared `BootstrapCutoverGate`,
/// `GoatCoreClientProtocol`, and `WorkspaceShellView`.
public struct GoatAppRootView: View {
    @MainActor
    internal static var rootContainerCreationCountForTesting: Int = 0

    @Environment(\.colorScheme) private var systemColorScheme
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var container: GoatAppRootContainer
    private let draftStore: ComposerDraftStore
    private let memoryPressureHandler: GoatMemoryPressureHandler?

    private var workspaceViewModel: WorkspaceViewModel {
        container.workspaceViewModel
    }

    public init(
        client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient(),
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil,
        cutoverGate: BootstrapCutoverGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil,
        draftStore: ComposerDraftStore = .live,
        memoryPressureHandler: GoatMemoryPressureHandler? = nil
    ) {
        self.draftStore = draftStore
        self.memoryPressureHandler = memoryPressureHandler
        _container = StateObject(wrappedValue: GoatAppRootContainer(
            client: client,
            identity: identity,
            protectedDataGate: protectedDataGate,
            cutoverGate: cutoverGate,
            migrator: migrator,
            draftStore: draftStore
        ))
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
                // When hosted inside `GoatAppBootstrap`, its `memoryPressureHandler` already handles the
                // notification off `@MainActor`. Standalone/preview roots fall back to trimming off `@MainActor`.
                guard memoryPressureHandler == nil else { return }
                Task.detached(priority: .utility) {
                    _ = await GoatMemoryPressureHandler.standaloneFallback.handleMemoryWarningAsync()
                }
            }
            #endif
            .onChange(of: workspaceViewModel.selectedTab) { _, _ in
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.selectedThreadID) { _, _ in
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.navigator.path) { _, _ in
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.navigator.presentations) { _, _ in
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.navigator.isSettingsOpen) { _, _ in
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.bots) { _, _ in
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.machines) { _, _ in
                syncMultiHostBadge()
            }
            .onChange(of: workspaceViewModel.inboxItems) { _, _ in
                syncMultiHostBadge()
            }
            .onChange(of: workspaceViewModel.loadPhase) { _, _ in
                syncMultiHostBadge()
                reportPresence(for: scenePhase)
            }
            .onAppear {
                if let pending = PendingNotificationDeepLinkStore.shared.takePending() {
                    _ = workspaceViewModel.navigator.open(pending)
                }
                reportPresence(for: scenePhase)
                syncMultiHostBadge()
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
            // Note: `.goatLiveThreadDidChange` is observed exclusively by `ThreadScreenFocusEffects` on the
            // mounted `ThreadDetailView`, avoiding duplicate 2x delta dispatch to `ThreadDetailViewModel`.
    }

    private func reportPresence(for phase: ScenePhase) {
        let lifecyclePhase: AppSceneLifecyclePhase = switch phase {
        case .active: .active
        case .inactive: .inactive
        case .background: .background
        @unknown default: .inactive
        }
        let resolved = OnScreenPresenceResolver.resolve(
            scenePhase: lifecyclePhase,
            selectedTab: workspaceViewModel.selectedTab,
            isSettingsOpen: workspaceViewModel.navigator.isSettingsOpen,
            path: workspaceViewModel.navigator.path,
            presentations: workspaceViewModel.navigator.presentations,
            bots: workspaceViewModel.bots
        )
        ForegroundPresenceStore.shared.update(resolved.foregroundSnapshot)
        (workspaceViewModel.client as? any LivePresenceAndPushClient)?.updateClientPresence(resolved.presence)
    }

    private func syncMultiHostBadge() {
        let isLiveLoaded = (workspaceViewModel.loadPhase == .loaded) && !workspaceViewModel.didHydrateFromHotShell
        _ = MultiHostBadgeCoordinator.shared.syncWorkspaceHosts(
            machines: workspaceViewModel.machines,
            inboxItems: workspaceViewModel.inboxItems,
            isLiveWorkspaceLoaded: isLiveLoaded
        )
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
