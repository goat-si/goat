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

/// Lazy root state holder created strictly once per mounted `GoatAppRootView` via `@StateObject`'s
/// `@autoclosure`, preventing SwiftUI `WindowGroup` re-evaluations from eagerly allocating and leaking
/// throwaway `WorkspaceViewModel` + `GoatNavigator` + destination registries on every frame.
@MainActor
private final class GoatAppRootContainer: ObservableObject {
    let workspaceViewModel: WorkspaceViewModel
    let draftLifecycleObserver: ComposerDraftLifecycleObserver
    let incomingShareViewModel: IncomingShareInboxViewModel

    init(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity,
        protectedDataGate: ProtectedDataGate?,
        cutoverGate: BootstrapCutoverGate?,
        migrator: LegacyExpoSecureStoreMigrator?,
        draftStore: ComposerDraftStore,
        hotShellStore: NativeHotShellSnapshotStore?,
        incomingShareViewModel: IncomingShareInboxViewModel?
    ) {
        GoatAppRootView.rootContainerCreationCountForTesting &+= 1
        self.workspaceViewModel = GoatAppRootView.makeWorkspaceViewModel(
            client: client,
            identity: identity,
            protectedDataGate: protectedDataGate,
            cutoverGate: cutoverGate,
            migrator: migrator,
            hotShellStore: hotShellStore
        )
        self.draftLifecycleObserver = ComposerDraftLifecycleObserver(store: draftStore)
        self.incomingShareViewModel = incomingShareViewModel
            ?? IncomingShareDraftRouter.makeDefaultInboxViewModel(client: client, identity: identity)
    }
}

/// `#6373` status-bar `scrollsToTop` policy (`B18-UX-01`): bottom-anchored chat feeds (Thread and
/// GoatBot) must disable UIKit's status-bar scroll-to-top so accidental taps near the transparent
/// header never yank a long chat back to its oldest row, while top-level list tabs keep it enabled.
public enum GoatStatusBarScrollPolicy {
    public static func shouldAllowStatusBarScrollToTop(activeRouteName: GoatRouteName?) -> Bool {
        switch activeRouteName {
        case .thread, .goatBot:
            return false
        default:
            return true
        }
    }

    @MainActor
    public static func activeRouteName(in navigator: GoatNavigator) -> GoatRouteName? {
        if let topPresentation = navigator.presentations.last {
            return topPresentation.path.last?.name ?? topPresentation.root.name
        }
        return navigator.path.last?.name
    }

    @MainActor
    public static func shouldAllowStatusBarScrollToTop(navigator: GoatNavigator) -> Bool {
        shouldAllowStatusBarScrollToTop(activeRouteName: activeRouteName(in: navigator))
    }
}

/// Reusable SwiftUI modifier setting `UIScrollView.scrollsToTop` on the nearest enclosing scroll view
/// (for bottom-anchored chat feeds on iOS, `#6373`).
public struct GoatScrollsToTopModifier: ViewModifier {
    public let enabled: Bool

    public init(enabled: Bool) {
        self.enabled = enabled
    }

    public func body(content: Content) -> some View {
        #if canImport(UIKit) && !os(watchOS)
        content.background(
            GoatScrollsToTopBridgeView(enabled: enabled, scope: .enclosingScrollView)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
        )
        #else
        content
        #endif
    }
}

public extension View {
    /// Controls iOS status-bar scroll-to-top on the enclosing `UIScrollView` (`#6373`).
    func goatScrollsToTop(_ enabled: Bool) -> some View {
        modifier(GoatScrollsToTopModifier(enabled: enabled))
    }
}

#if canImport(UIKit) && !os(watchOS)
private struct GoatScrollsToTopBridgeView: UIViewRepresentable {
    enum Scope {
        case enclosingScrollView
        case windowScrollViews(usesColumns: Bool)
    }

    @MainActor
    private enum ExplicitOptOutRegistry {
        static let scrollViews = NSHashTable<UIScrollView>.weakObjects()
    }

    final class Coordinator {
        private let disabledScrollViews = NSHashTable<UIScrollView>.weakObjects()
        private var generation: UInt64 = 0
        private var isDismantled: Bool = false

        @MainActor
        func scheduleApply(enabled: Bool, scope: Scope, from anchorView: UIView) {
            guard !isDismantled else { return }
            generation &+= 1
            let token = generation
            apply(enabled: enabled, scope: scope, from: anchorView)
            // NavigationStack pushes and sheet presentations mount their UIScrollViews asynchronously;
            // re-sweep across bounded post-transition checkpoints, guarded by generation and dismantle state.
            let delaysMs: [Int] = enabled ? [0] : [0, 150, 350]
            for delayMs in delaysMs {
                let runBlock: @MainActor () -> Void = { [weak self, weak anchorView] in
                    guard let self, !self.isDismantled, self.generation == token, let anchorView else { return }
                    self.apply(enabled: enabled, scope: scope, from: anchorView)
                }
                if delayMs == 0 {
                    DispatchQueue.main.async { MainActor.assumeIsolated(runBlock) }
                } else {
                    DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(delayMs)) {
                        MainActor.assumeIsolated(runBlock)
                    }
                }
            }
        }

        @MainActor
        private func apply(enabled: Bool, scope: Scope, from anchorView: UIView) {
            switch scope {
            case .enclosingScrollView:
                var cursor: UIView? = anchorView.superview
                while let view = cursor {
                    if let scrollView = view as? UIScrollView {
                        scrollView.scrollsToTop = enabled
                        if enabled {
                            ExplicitOptOutRegistry.scrollViews.remove(scrollView)
                        } else {
                            ExplicitOptOutRegistry.scrollViews.add(scrollView)
                        }
                        return
                    }
                    cursor = view.superview
                }
            case .windowScrollViews(let usesColumns):
                guard let window = anchorView.window else { return }
                if !enabled {
                    disableScrollViewsRecursively(in: window, window: window, usesColumns: usesColumns)
                } else {
                    restoreDisabledScrollViews()
                }
            }
        }

        @MainActor
        private func disableScrollViewsRecursively(in root: UIView, window: UIWindow, usesColumns: Bool) {
            if let scrollView = root as? UIScrollView, scrollView.scrollsToTop {
                // On iPad split view (`usesColumns == true`), preserve the leading sidebar column's
                // list scroll-to-top while disabling status-bar yank on the detail/presented chat column.
                let frameInWindow = scrollView.convert(scrollView.bounds, to: window)
                let isLeadingSidebar = usesColumns
                    && frameInWindow.minX <= window.bounds.minX + 40
                    && frameInWindow.width < window.bounds.width * 0.55
                if !isLeadingSidebar {
                    scrollView.scrollsToTop = false
                    disabledScrollViews.add(scrollView)
                }
            }
            for child in root.subviews {
                disableScrollViewsRecursively(in: child, window: window, usesColumns: usesColumns)
            }
        }

        @MainActor
        func dismantle() {
            isDismantled = true
            generation &+= 1
            restoreDisabledScrollViews()
        }

        @MainActor
        func restoreDisabledScrollViews() {
            for scrollView in disabledScrollViews.allObjects {
                guard !ExplicitOptOutRegistry.scrollViews.contains(scrollView) else { continue }
                scrollView.scrollsToTop = true
            }
            disabledScrollViews.removeAllObjects()
        }
    }

    let enabled: Bool
    let scope: Scope
    let routeKey: String

    init(enabled: Bool, scope: Scope, routeKey: String = "") {
        self.enabled = enabled
        self.scope = scope
        self.routeKey = routeKey
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UIView {
        let view = UIView(frame: .zero)
        view.isHidden = true
        view.isUserInteractionEnabled = false
        return view
    }

    func updateUIView(_ uiView: UIView, context: Context) {
        context.coordinator.scheduleApply(enabled: enabled, scope: scope, from: uiView)
    }

    static func dismantleUIView(_ uiView: UIView, coordinator: Coordinator) {
        coordinator.dismantle()
    }
}
#endif

/// Injects the live `GoatHaptics` instance into `\.goatHaptics` at app root and keeps its
/// enabled/accessibility state synchronized with user preferences and SwiftUI Reduce Motion (`iOS P0-2`).
public struct GoatRootHapticsModifier: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var accessibilityReduceMotion
    @Environment(\.scenePhase) private var scenePhase

    private let haptics: GoatHaptics
    private let syncGlobalPreference: Bool
    private let preferencesStorage: any SettingsPreferenceStorage
    private let rustPreferences: RustPreferencesStore

    public init(
        haptics: GoatHaptics = .shared,
        syncGlobalPreference: Bool = true,
        preferencesStorage: any SettingsPreferenceStorage = UserDefaultsPreferenceStorage(),
        rustPreferences: RustPreferencesStore = .shared
    ) {
        self.haptics = haptics
        self.syncGlobalPreference = syncGlobalPreference
        self.preferencesStorage = preferencesStorage
        self.rustPreferences = rustPreferences
    }

    public func body(content: Content) -> some View {
        content
            .environment(\.goatHaptics, haptics)
            .onAppear {
                syncHaptics()
            }
            .onChange(of: accessibilityReduceMotion) { _, reduceMotion in
                haptics.syncPreferences(accessibilityReduceMotion: reduceMotion)
            }
            .onChange(of: SettingsPreferences.app.isHydrated) { _, _ in
                syncHaptics()
            }
            .onChange(of: SettingsPreferences.app.document) { _, _ in
                syncHaptics()
            }
            .onChange(of: scenePhase) { _, phase in
                if phase == .active {
                    syncHaptics()
                }
            }
    }

    private func syncHaptics() {
        let preferredEnabled: Bool? = syncGlobalPreference
            ? GoatHaptics.resolvePreferredEnabled(
                preferencesJSON: preferencesStorage.loadData(),
                rustPreferences: rustPreferences
            )
            : nil
        haptics.syncPreferences(
            isEnabled: preferredEnabled,
            accessibilityReduceMotion: accessibilityReduceMotion
        )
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
    private let haptics: GoatHaptics
    private let syncsGlobalHapticsPreference: Bool
    private let firstNotificationPrompt: FirstNotificationPrompt?
    @State private var hostThemes = HostThemeStore()

    private var workspaceViewModel: WorkspaceViewModel {
        container.workspaceViewModel
    }

    private var incomingShareViewModel: IncomingShareInboxViewModel {
        container.incomingShareViewModel
    }

    @MainActor
    internal static func makeWorkspaceViewModel(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil,
        cutoverGate: BootstrapCutoverGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil,
        hotShellStore: NativeHotShellSnapshotStore? = nil
    ) -> WorkspaceViewModel {
        let resolvedGate = cutoverGate ?? migrator.map { BootstrapCutoverGate(migrator: $0) }
        let resolvedHotShellStore = hotShellStore ?? resolvedGate?.hotShellStore
        let workspace = WorkspaceViewModel(
            client: client,
            identity: identity,
            protectedDataGate: protectedDataGate,
            cutoverGate: resolvedGate,
            hotShellStore: resolvedHotShellStore
        )
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        return workspace
    }

    public init(
        client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient(),
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil,
        cutoverGate: BootstrapCutoverGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil,
        draftStore: ComposerDraftStore = .live,
        memoryPressureHandler: GoatMemoryPressureHandler? = nil,
        hotShellStore: NativeHotShellSnapshotStore? = nil,
        haptics: GoatHaptics? = nil,
        incomingShareViewModel: IncomingShareInboxViewModel? = nil,
        firstNotificationPrompt: FirstNotificationPrompt? = nil
    ) {
        self.draftStore = draftStore
        self.firstNotificationPrompt = firstNotificationPrompt
        self.memoryPressureHandler = memoryPressureHandler
        self.haptics = haptics ?? .shared
        self.syncsGlobalHapticsPreference = (haptics == nil)
        _container = StateObject(wrappedValue: GoatAppRootContainer(
            client: client,
            identity: identity,
            protectedDataGate: protectedDataGate,
            cutoverGate: cutoverGate,
            migrator: migrator,
            draftStore: draftStore,
            hotShellStore: hotShellStore,
            incomingShareViewModel: incomingShareViewModel
        ))
    }

    public var body: some View {
        // Settings > Appearance & Language (device preferences): color scheme, theme per appearance, and locale.
        let appearance = SettingsPreferences.app.document.appearance
        let resolvedScheme = appearance.colorScheme ?? systemColorScheme
        // The computer's colors are laid over the phone's own choice, which stays as it was saved.
        let palette = hostThemes.palette(for: resolvedScheme, document: SettingsPreferences.app.document)
            ?? GoatColorPalette.resolved(theme: appearance.theme(for: resolvedScheme), for: resolvedScheme)
        let activeLocale = GoatL10n.resolveAppLocale(preference: SettingsPreferences.app.document.resolvedLanguage)
        let _ = GoatL10n.syncActiveLocaleIfNeeded(activeLocale)
        WorkspaceShellView(viewModel: workspaceViewModel)
            .liveVoiceOverlayMount(store: .shared, navigator: workspaceViewModel.navigator)
            .overlay(alignment: .top) { hostThemeReview }
            .environment(\.goatPalette, palette)
            .environment(\.locale, activeLocale)
            .modifier(GoatRootHapticsModifier(
                haptics: haptics,
                syncGlobalPreference: syncsGlobalHapticsPreference
            ))
            .preferredColorScheme(appearance.colorScheme)
            .settingsTextSize(appearance.dynamicTypeSize)
            .tint(palette.focus.color)
            .settingsMemoryUndoObserver(workspace: workspaceViewModel)
            .notesOutboxWorker(workspace: workspaceViewModel)
            .incomingShareImportAlerts(viewModel: incomingShareViewModel)
            .refusedOfflineApprovalAlert { _ = workspaceViewModel.navigator.open(.detail(.thread(.existing($0)))) }
            .task(id: hostThemeFocus) {
                let client = workspaceViewModel.client
                await hostThemes.follow(hostThemeFocus) { try await mobileLiveClient(client).readHostAppearanceJSON(environmentID: $0) }
            }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveAppearanceDidChange)) { notification in
                if let event = notification.userInfo?["event"] as? HostAppearanceUpdatedEvent { hostThemes.ingest(event) }
            }
            .onChange(of: mayAskForNotifications, initial: true) { _, mayAsk in
                if mayAsk { Task { await (firstNotificationPrompt ?? .app).askOnce() } }
            }
            .onChange(of: scenePhase) { _, phase in
                ComposerDraftLifecycle.handleScenePhaseChange(phase, store: draftStore)
                if phase == .active {
                    (workspaceViewModel.client as? any LiveReconnectLifecycleClient)?.handleSceneDidBecomeActive()
                    refreshIncomingShareInbox()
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
                workspaceViewModel.markColdStartUserInteraction()
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.selectedThreadID) { _, _ in
                workspaceViewModel.markColdStartUserInteraction()
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.navigator.path) { _, _ in
                reportPresence(for: scenePhase)
                syncIncomingShareSheetState()
            }
            .onChange(of: workspaceViewModel.navigator.presentations) { _, _ in
                reportPresence(for: scenePhase)
                syncIncomingShareSheetState()
            }
            .onChange(of: workspaceViewModel.navigator.isSettingsOpen) { _, _ in
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.bots) { _, _ in
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.machines, initial: true) { _, machines in
                GoatMachineNameDirectory.shared.update(machines)
                syncMultiHostBadge()
            }
            .onChange(of: workspaceViewModel.inboxItems) { _, _ in
                syncMultiHostBadge()
            }
            .onChange(of: workspaceViewModel.loadPhase) { _, _ in
                syncMultiHostBadge()
                reportPresence(for: scenePhase)
            }
            .task {
                await Task.yield()
                workspaceViewModel.markColdStartFirstFrameRendered()
            }
            #if canImport(UIKit) && !os(watchOS)
            .background(
                GoatScrollsToTopBridgeView(
                    enabled: GoatStatusBarScrollPolicy.shouldAllowStatusBarScrollToTop(
                        navigator: workspaceViewModel.navigator
                    ),
                    scope: .windowScrollViews(usesColumns: workspaceViewModel.navigator.usesColumns),
                    routeKey: "\(GoatStatusBarScrollPolicy.activeRouteName(in: workspaceViewModel.navigator)?.rawValue ?? "root")|\(workspaceViewModel.navigator.path.count)|\(workspaceViewModel.navigator.presentations.count)"
                )
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            )
            #endif
            .onAppear {
                if let pending = PendingNotificationDeepLinkStore.shared.takePending() { openNotificationLink(pending) }
                let pendingShare = PendingIncomingShareHandoffStore.shared.takePending()
                if pendingShare.hasPending {
                    workspaceViewModel.markColdStartUserInteraction()
                    refreshIncomingShareInbox(preferredHandoffID: pendingShare.handoffID)
                }
                reportPresence(for: scenePhase)
                syncMultiHostBadge()
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatNotificationDeepLinkDidReceive)
                    .receive(on: DispatchQueue.main)
            ) { notification in
                if let link = PendingNotificationDeepLinkStore.shared.takePending()
                    ?? (notification.userInfo?["link"] as? GoatDeepLink) { openNotificationLink(link) }
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatIncomingShareHandoffDidReceive)
                    .receive(on: DispatchQueue.main)
            ) { notification in
                let pending = PendingIncomingShareHandoffStore.shared.takePending()
                let handoffID = pending.handoffID ?? (notification.userInfo?["handoffID"] as? String)
                workspaceViewModel.markColdStartUserInteraction()
                refreshIncomingShareInbox(preferredHandoffID: handoffID)
            }
            .onContinueUserActivity(NSUserActivityTypeBrowsingWeb) { userActivity in
                _ = UniversalLinkActivityRouter.handle(userActivity: userActivity) { link in
                    workspaceViewModel.markColdStartUserInteraction()
                    _ = workspaceViewModel.navigator.open(link)
                }
            }
            // RN app links (`App.tsx:231-257`): goat2://inbox, goat2://threads/<machine>/<thread>, settings/...,
            // plus Pen pairing links routed via `#6695` + `#6705` (`navigator.open(url:)`).
            .onOpenURL { url in
                workspaceViewModel.markColdStartUserInteraction()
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

    private var hostThemeFocus: HostThemeStore.Focus {
        let machine = workspaceViewModel.activeMachine
        return HostThemeStore.Focus(
            machineID: machine?.id,
            isConnected: machine?.status == .online || machine?.status == .degraded,
            follows: SettingsPreferences.app.document.resolvedSyncHostTheme && scenePhase != .background
        )
    }

    /// A paired computer is connected, the app is in front, and bot alerts on this device are on.
    private var mayAskForNotifications: Bool {
        scenePhase == .active && SettingsPreferences.app.isHydrated
            && SettingsPreferences.app.document.resolvedGoatBotLocalAlerts
            && workspaceViewModel.client is any LiveReconnectLifecycleClient
            && workspaceViewModel.machines.contains { $0.status == .online }
    }

    @ViewBuilder
    private var hostThemeReview: some View {
        if SettingsPreferences.app.document.resolvedSyncHostTheme, let review = hostThemes.review {
            HostThemeReviewBanner(review: review, isAnswering: hostThemes.isAnswering, error: hostThemes.answerError) { keep in
                let client = workspaceViewModel.client
                Task {
                    await hostThemes.answer(keep: keep) { machineID, generation, keep in
                        try await mobileLiveClient(client).answerHostThemeReview(environmentID: machineID, generation: generation, keep: keep)
                    }
                }
            }
            .id(review.generation)
        }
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

    private func syncIncomingShareSheetState() {
        incomingShareViewModel.setSheetOpen(
            IncomingShareDraftRouter.isDraftThreadOpen(in: workspaceViewModel.navigator)
        )
        presentIncomingShareIfPending()
    }

    /// A push names its machine by another id than the app does, so the link is translated before it opens.
    private func openNotificationLink(_ link: GoatDeepLink) {
        workspaceViewModel.markColdStartUserInteraction()
        Task { @MainActor in
            let resolved = await link.resolvingPushMachine(with: workspaceViewModel.client)
            _ = workspaceViewModel.navigator.open(resolved)
        }
    }

    private func refreshIncomingShareInbox(preferredHandoffID: String? = nil) {
        let shareVM = incomingShareViewModel
        Task { @MainActor in
            if let appGroupSource = shareVM.nativeSource as? AppGroupIncomingShareNativeSource {
                await appGroupSource.setPreferredHandoffID(preferredHandoffID)
            }
            await shareVM.refresh(ingestNative: true)
            presentIncomingShareIfPending()
        }
    }

    private func presentIncomingShareIfPending() {
        guard let shareID = incomingShareViewModel.shareIDToPresent,
              let draft = incomingShareViewModel.drafts.first(where: { $0.id == shareID })
        else {
            return
        }
        let route = GoatRoute.thread(.draft(IncomingShareDraftRouter.makeThreadDraft(from: draft)))
        if workspaceViewModel.navigator.selectDetail(route) {
            incomingShareViewModel.setSheetOpen(true)
            let shareVM = incomingShareViewModel
            Task { @MainActor in
                await shareVM.consume(id: shareID)
            }
        }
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
