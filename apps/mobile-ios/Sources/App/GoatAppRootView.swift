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
        draftStore: ComposerDraftStore,
        hotShellStore: NativeHotShellSnapshotStore?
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

    private var workspaceViewModel: WorkspaceViewModel {
        container.workspaceViewModel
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
        haptics: GoatHaptics? = nil
    ) {
        self.draftStore = draftStore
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
            hotShellStore: hotShellStore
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
            .modifier(GoatRootHapticsModifier(
                haptics: haptics,
                syncGlobalPreference: syncsGlobalHapticsPreference
            ))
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
                workspaceViewModel.markColdStartUserInteraction()
                reportPresence(for: scenePhase)
            }
            .onChange(of: workspaceViewModel.selectedThreadID) { _, _ in
                workspaceViewModel.markColdStartUserInteraction()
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
                if let pending = PendingNotificationDeepLinkStore.shared.takePending() {
                    workspaceViewModel.markColdStartUserInteraction()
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
