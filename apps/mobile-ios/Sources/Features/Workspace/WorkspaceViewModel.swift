import Foundation
import Observation
import os
#if canImport(UIKit)
import UIKit
#endif

/// Thin presentation load state following UX-STATE-01 (explicit loading, loaded, and recoverable error states).
public enum WorkspaceLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(WorkspaceSnapshot)
    case failed(String)
}

/// Fine-grained phase slice of `WorkspaceLoadState` so views that only care about idle/loading/loaded/failed
/// do not re-render on every `.loaded -> .loaded` snapshot tick.
public enum WorkspaceLoadPhase: Sendable, Equatable {
    case idle
    case loading
    case loaded
    case failed(String)
}

/// Root coordinator ViewModel owning the 4 workspace tabs, startup protected-data gating,
/// Keychain cutover migration status, biometric approval gate, appearance theme preference,
/// generation-checked machine transitions, and stable machine-scoped per-thread detail ViewModels.
@Observable
@MainActor
public final class WorkspaceViewModel {
    private struct ThreadDetailKey: Hashable {
        let machineID: String?
        let threadID: String
    }

    public let client: any GoatCoreClientProtocol
    /// The board service each thread screen gets, when the client reaches boards (`GoatThreadBoardProviding`).
    public let threadBoardService: (any ThreadBoardServiceProtocol)?
    /// The live device & browser preview clients resolved for this workspace (zero pre-cutover I/O).
    public let liveSurfaceClients: LiveSurfaceClients
    /// The GOAT account calls behind the pairing page's account card, when the client serves them (`GoatCloudAccountProviding`).
    public let cloudAccountClient: (any CloudAccountClient)?
    /// Live host-backed QR approval client when the client serves it (`GoatQrApprovalProviding`).
    public let qrApprovalClient: (any QrApprovalClient)?
    public let identity: GoatAppIdentity
    public let protectedDataGate: ProtectedDataGate?
    public let cutoverGate: BootstrapCutoverGate?
    public let biometricAuthorizer: any BiometricApprovalAuthorizer
    /// The app's navigator: selected tab, hidden Settings tab, pushed routes and presented layers.
    public let navigator: GoatNavigator

    public var migrator: LegacyExpoSecureStoreMigrator? {
        cutoverGate?.migrator
    }

    /// The selected workspace tab (RN default Bots). Setting it selects the tab through the navigator.
    public var selectedTab: WorkspaceTab {
        get { navigator.selectedTab }
        set { navigator.selectTab(newValue) }
    }

    /// The thread on top of the workspace stack (phone) or in the detail column (iPad), if any.
    public var selectedThreadRef: GoatThreadRef? {
        navigator.path.last(where: { $0.name == .thread })?.threadRef
    }

    public var selectedThreadID: String? {
        get { selectedThreadRef?.threadId }
        set { if newValue == nil { closeSelectedThread() } }
    }

    public var selectedThreadMachineID: String? {
        get { selectedThreadRef.flatMap { $0.environmentId.isEmpty ? nil : $0.environmentId } }
        set { if newValue == nil { closeSelectedThread() } }
    }
    public private(set) var activePairingViewModel: PairingViewModel?
    public var isMachinePickerPresented: Bool = false
    /// Set by the Library tab: a pick in the Machines sheet opened from Library stays Library's own
    /// (`LibraryTabScreen.tsx:154-185`) and does not change the shared machine.
    @ObservationIgnored public var libraryMachinePick: ((String) -> Void)?
    /// Set by the Library tab: the machine Library shows, checked in the Machines sheet opened from Library
    /// (LibraryTabScreen.tsx:708 passes effectiveEnvId).
    @ObservationIgnored public var librarySelectedMachineID: (() -> String?)?
    /// Pinned, recent and selected machines (goat.fleet.ui.v1). Bots, Inbox and Threads filter on
    /// fleetUI.selectedEnvironmentId (nil = All machines).
    public let fleetUI: FleetUIStore
    /// Top-left account avatar menu (RN `AccountMenuPopover`), opened from every tab header.
    public var isAccountMenuPresented: Bool = false
    /// The popover shows its inline machine list for Media Studio (`AccountMenuPopover.tsx:194-204`).
    public var isPickingMediaMachine: Bool = false
    /// The Threads tab's All / Terminals choice (RN `useThreadsTabFilter`, `WorkspaceRootScreen.tsx:275,558`):
    /// while it is Terminals the Threads dock pill reads New terminal (`WorkspaceMuseDock.tsx:149-168`).
    @ObservationIgnored public var threadsTabFilter: ThreadsTabFilterStore = .shared
    /// Opens RN's `NewTerminalSheet` (`WorkspaceRootScreen.tsx:273-274,561`), shared by the dock pill and the
    /// Terminals roster. The shell sets it to present `NewTerminalSheetView`; nil hides both entry points.
    public var newTerminalAction: (@MainActor () -> Void)?
    /// RN `terminalLauncherOpen` (`WorkspaceRootScreen.tsx:273`): the shell presents `NewTerminalSheetView` while true.
    public var isNewTerminalLauncherPresented: Bool = false
    /// The window width the shell lays out in, for the iPad files inspector rule.
    public var inspectorViewportWidth: CGFloat = 0
    /// The window's leading plus trailing safe area, which RN takes off the width in the sidebar rule (`lib/layout.ts:315`).
    public var inspectorHorizontalSafeArea: CGFloat = 0
    /// The files column's width as drawn, which the person can drag (RN `nativeInspectorWidth`); nil before it shows.
    public var inspectorColumnWidth: CGFloat?
    /// RN `fileInspectorPreferredVisible` (`AdaptiveWorkspaceLayout.tsx:191`): starts open, closed by Close files.
    public var filesInspectorPreferredVisible: Bool = true
    /// The thread whose header asked for files (RN `inspectorSelection` with mode files).
    public var filesInspectorThread: GoatThreadRef?
    /// The open New task draft's files (its project's workspace), set by the New task registration.
    @ObservationIgnored public var draftFilesContext: (@MainActor () -> GoatFilesContext?)?
    /// RN `newTaskDestination` (`AdaptiveWorkspaceLayout.tsx:504-566`) picks a Thread draft or Choose project;
    /// set by the lane that owns the draft. Without it New thread opens Choose project.
    @ObservationIgnored public var newTaskDestination: (@MainActor () -> GoatRoute)?
    /// The Add project hand-off (#6549 `NewTaskDraftHandoff`, RN `openNewTaskDraft`): opens the new or cloning
    /// project's draft. Set by the New thread lane; the lane that registers Add project passes it to
    /// `AddProjectSourceView(onOpenNewTaskDraft:)`.
    @ObservationIgnored public var openNewTaskDraft: (@MainActor (NewTaskDraftHandoff) -> Void)?
    /// RN `usePendingNewTasks` drafts (`HomeScreen.tsx:809-812`, `pending-new-tasks-model.ts:125-170`): the unsent New
    /// thread drafts the Threads tab lists under Unsent. Set by the New thread lane.
    public var pendingNewTaskDrafts: NewTaskPendingDraftList?
    /// Library's selected segment, kept here so it survives tab switches (RN keeps the tab mounted).
    public var librarySegment: LibrarySegment = .memory

    // MARK: - Domain-Sliced @Observable State (iOS-Perf-C)
    public private(set) var loadPhase: WorkspaceLoadPhase = .idle
    public private(set) var machines: [MachineSummary] = []
    public private(set) var activeMachine: MachineSummary?
    public private(set) var bots: [BotRosterItem] = []
    public private(set) var threads: [ThreadSummary] = []
    public private(set) var inboxItems: [InboxDecisionItem] = []
    public private(set) var needsYouCount: Int = 0
    public private(set) var librarySections: [LibrarySectionSummary] = []
    /// Non-streaming thread title lookup updated ONLY when a thread's title changes (prevents Inbox re-renders on streaming ticks).
    public private(set) var threadTitlesByID: [String: String] = [:]
    private var snapshotRevision: UInt64 = 0
    @ObservationIgnored private var _latestSnapshot: WorkspaceSnapshot?
    /// True when `init` pre-hydrated cached hot-shell data from disk before the first `refresh()` dialed sockets.
    @ObservationIgnored internal var didHydrateFromHotShell: Bool = false

    public var loadState: WorkspaceLoadState {
        _ = snapshotRevision
        switch loadPhase {
        case .idle:
            return .idle
        case .loading:
            return .loading
        case .loaded:
            if let snap = _latestSnapshot {
                return .loaded(snap)
            }
            return .idle
        case .failed(let message):
            return .failed(message)
        }
    }

    public private(set) var cutoverState: KeychainCutoverMigrationState = .idle
    /// Receives failures RN shows nowhere (see each call site); the default writes them to the system log. A
    /// failure with nothing loaded yet shows as `loadState = .failed` instead.
    @ObservationIgnored public var reportFailure: @MainActor (_ operation: String, _ error: any Error) -> Void =
        WorkspaceViewModel.logFailure

    private static let logger = Logger(subsystem: "app.goat.mobile", category: "workspace")
    public static let maxCachedDetailViewModels = 10

    static func logFailure(_ operation: String, _ error: any Error) {
        logger.error("\(operation, privacy: .public) failed: \(error.localizedDescription)")
    }

    @ObservationIgnored private var detailViewModels: [ThreadDetailKey: ThreadDetailViewModel] = [:]
    @ObservationIgnored private var detailAccessOrder: [ThreadDetailKey] = []
    @ObservationIgnored private var workspaceGeneration: UInt64 = 0
    @ObservationIgnored private let liveRefreshCoalescer = LiveRefreshCoalescer()
    @ObservationIgnored private var liveWorkspaceObserver: LiveNotificationToken?
    @ObservationIgnored private var memoryWarningObserver: LiveNotificationToken?
    @ObservationIgnored private var backgroundObserver: LiveNotificationToken?
    @ObservationIgnored private let coldStartHotShellStore: NativeHotShellSnapshotStore?
    @ObservationIgnored internal var perfSnapshotApplyCount: Int = 0
    @ObservationIgnored internal var perfSnapshotSkippedIdenticalCount: Int = 0

    public init(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil,
        cutoverGate: BootstrapCutoverGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil,
        biometricAuthorizer: (any BiometricApprovalAuthorizer)? = nil,
        navigator: GoatNavigator? = nil,
        fleetUI: FleetUIStore? = nil,
        hotShellStore: NativeHotShellSnapshotStore? = nil
    ) {
        let explicitGate = cutoverGate ?? migrator.map { BootstrapCutoverGate(migrator: $0) }
        if let existingGated = client as? CutoverGatedGoatCoreClient {
            let finalGate = explicitGate ?? existingGated.cutoverGate
            self.cutoverGate = finalGate
            if existingGated.cutoverGate === finalGate {
                self.client = existingGated
            } else {
                var unwrapped: any GoatCoreClientProtocol = existingGated.underlying
                while let nested = unwrapped as? CutoverGatedGoatCoreClient { unwrapped = nested.underlying }
                self.client = CutoverGatedGoatCoreClient(underlying: unwrapped, cutoverGate: finalGate)
            }
        } else if let explicitGate {
            self.cutoverGate = explicitGate
            self.client = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: explicitGate)
        } else {
            self.cutoverGate = nil
            self.client = client
        }
        self.threadBoardService = (self.client as? any GoatThreadBoardProviding)?.makeThreadBoardService()
        self.liveSurfaceClients = LiveSurfaceClients.resolve(for: self.client)
        self.cloudAccountClient = (self.client as? any GoatCloudAccountProviding)?.makeCloudAccountClient()
        self.qrApprovalClient = (self.client as? any GoatQrApprovalProviding)?.makeQrApprovalClient()
        self.identity = identity
        self.coldStartHotShellStore = hotShellStore
            ?? (Bundle.main.bundleURL.pathExtension == "app"
                ? NativeHotShellSnapshotStore.liveDefault(bundleIdentifier: identity.bundleIdentifier)
                : nil)
        self.protectedDataGate = protectedDataGate
        self.navigator = navigator ?? GoatNavigator(registry: GoatDestinationRegistry())
        self.fleetUI = fleetUI ?? FleetUIStore()
        #if canImport(LocalAuthentication)
        self.biometricAuthorizer = biometricAuthorizer ?? LocalAuthenticationBiometricAuthorizer()
        #else
        self.biometricAuthorizer = biometricAuthorizer ?? FailClosedBiometricAuthorizer()
        #endif
        registerWorkspaceRoutes()
        newTerminalAction = { [weak self] in self?.isNewTerminalLauncherPresented = true }
        if Self.observesLiveWorkspaceChanges(client) {
            let token = NotificationCenter.default.addObserver(
                forName: .goatLiveWorkspaceDidChange,
                object: nil,
                queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated {
                    self?.scheduleLiveRefresh(debounceMs: 80)
                }
            }
            self.liveWorkspaceObserver = LiveNotificationToken(token)
        }
        #if canImport(UIKit)
        let memToken = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                _ = self?.evictInactiveDetails()
            }
        }
        self.memoryWarningObserver = LiveNotificationToken(memToken)
        let bgToken = NotificationCenter.default.addObserver(
            forName: UIApplication.didEnterBackgroundNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                _ = self?.evictInactiveDetails()
            }
        }
        self.backgroundObserver = LiveNotificationToken(bgToken)
        #endif

        // Cold-start hot-shell hydration: if a persisted hot-shell snapshot exists and cutover allows
        // client startup (or DeferredLiveGoatCoreClient wraps a returning post-cutover app cache),
        // pre-populate domain slices synchronously without opening SQLite or Keychain so Frame 0
        // renders cached machines, threads, and bots immediately instead of an offline empty state.
        hydrateFromHotShellIfAvailable()
    }

    private func hydrateFromHotShellIfAvailable() {
        guard !isBlockedByCutover, _latestSnapshot == nil else { return }
        if let liveClient = Self.unwrapReadyLiveClient(self.client),
           let cachedHotShell = liveClient.cachedHotShellWorkspaceSnapshot() {
            applySnapshot(cachedHotShell, previousMachineID: nil)
            didHydrateFromHotShell = true
            return
        }
        if Self.isDeferredLiveClient(self.client),
           let store = coldStartHotShellStore,
           let cachedHotShell = store.readSync()?.toColdWorkspaceSnapshot() {
            applySnapshot(cachedHotShell, previousMachineID: nil)
            didHydrateFromHotShell = true
        }
    }

    private static func unwrapReadyLiveClient(_ client: any GoatCoreClientProtocol) -> LiveGoatCoreClient? {
        if let live = client as? LiveGoatCoreClient {
            return live
        }
        if let deferred = client as? DeferredLiveGoatCoreClient {
            return deferred.resolvedClientIfReady() as? LiveGoatCoreClient
        }
        if let gated = client as? CutoverGatedGoatCoreClient {
            guard gated.cutoverGate.allowsClientStartupSync else { return nil }
            return unwrapReadyLiveClient(gated.underlying)
        }
        return nil
    }

    private static func isDeferredLiveClient(_ client: any GoatCoreClientProtocol) -> Bool {
        if client is DeferredLiveGoatCoreClient {
            return true
        }
        if let gated = client as? CutoverGatedGoatCoreClient {
            return isDeferredLiveClient(gated.underlying)
        }
        return false
    }

    private static func observesLiveWorkspaceChanges(_ client: any GoatCoreClientProtocol) -> Bool {
        if let gated = client as? CutoverGatedGoatCoreClient {
            return observesLiveWorkspaceChanges(gated.underlying)
        }
        return client is LiveGoatCoreClient || client is DeferredLiveGoatCoreClient
    }

    /// True when this view model already owns a live `.goatLiveWorkspaceDidChange` observer.
    var autoObservesLiveWorkspaceChanges: Bool {
        liveWorkspaceObserver != nil
    }

    /// Coalesces live workspace change notifications into a single serial `refresh()` on MainActor.
    public func scheduleLiveRefresh(debounceMs: UInt64 = 80) {
        guard !isBlockedByCutover else { return }
        liveRefreshCoalescer.schedule(debounceMs: debounceMs) { [weak self] in
            await self?.refresh()
        }
    }

    /// Awaits any scheduled or in-flight live workspace refresh (deterministic test hook).
    public func waitForLiveRefreshIdle() async {
        await liveRefreshCoalescer.waitForIdle()
    }

    /// True only when a configured startup Keychain cutover gate cannot finish (U1-16).
    /// While it runs, the shell shows and the gated client holds every call until it completes.
    public var isBlockedByCutover: Bool {
        guard cutoverGate != nil else { return false }
        return cutoverState.blocksShell
    }

    public var snapshot: WorkspaceSnapshot? {
        _ = snapshotRevision
        guard case .loaded = loadPhase else { return nil }
        return _latestSnapshot
    }

    /// Non-observing read of the latest threads array for fallback machine ordering in LibraryTabView
    /// so Library never re-renders on streaming thread ticks.
    var untrackedThreads: [ThreadSummary] {
        _latestSnapshot?.threads ?? []
    }

    public func threadTitle(forID id: String) -> String? {
        threadTitlesByID[id]
    }

    public var accountInitials: String {
        // RN's avatar shows "G" until GOAT 2 accounts land (`WorkspaceTabHeader.tsx:74`, `WorkspaceRootScreen.tsx:360`).
        "G"
    }

    /// Returns a stable `ThreadDetailViewModel` scoped by the thread's owning machine + thread ID
    /// with an LRU cache capped at `maxCachedDetailViewModels` (10) so browsing 50+ threads never
    /// retains unbounded conversation histories in memory.
    public func detailViewModel(for threadID: String, machineID explicitMachineID: String? = nil) -> ThreadDetailViewModel {
        let resolvedMachineID = explicitMachineID
            ?? (selectedThreadID == threadID ? selectedThreadMachineID : nil)
            ?? _latestSnapshot?.threads.first(where: { $0.id == threadID })?.machineID
            ?? _latestSnapshot?.activeMachine?.id
        let key = ThreadDetailKey(machineID: resolvedMachineID, threadID: threadID)
        if let existing = detailViewModels[key] {
            touchDetailAccessOrder(key)
            return existing
        }
        let created = ThreadDetailViewModel(
            threadID: threadID,
            machineID: resolvedMachineID,
            client: client,
            biometricAuthorizer: biometricAuthorizer,
            draftStore: .live,
            resolveLinkedThread: { [weak self] targetThreadID, currentEnvironmentID, currentThreadID in
                self?.resolveLinkedThread(
                    threadID: targetThreadID,
                    currentEnvironmentID: currentEnvironmentID,
                    currentThreadID: currentThreadID
                ) ?? .resolved(GoatThreadRef(environmentId: currentEnvironmentID, threadId: targetThreadID))
            }
        )
        detailViewModels[key] = created
        touchDetailAccessOrder(key)
        trimDetailViewModelsToLRUCap()
        return created
    }

    /// Looks up an already-mounted `ThreadDetailViewModel` without ever minting an orphan cache entry
    /// on background live-thread notifications.
    public func existingDetailViewModel(
        for threadID: String,
        machineID explicitMachineID: String? = nil
    ) -> ThreadDetailViewModel? {
        let resolvedMachineID = explicitMachineID
            ?? (selectedThreadID == threadID ? selectedThreadMachineID : nil)
            ?? _latestSnapshot?.threads.first(where: { $0.id == threadID })?.machineID
            ?? _latestSnapshot?.activeMachine?.id
        let exactKey = ThreadDetailKey(machineID: resolvedMachineID, threadID: threadID)
        if let exact = detailViewModels[exactKey] {
            return exact
        }
        let targetRaw = HostScopedThreadID.rawThreadID(from: threadID)
        return detailViewModels.values.first { vm in
            let vmRaw = HostScopedThreadID.rawThreadID(from: vm.threadID)
            guard vm.threadID == threadID || vmRaw == targetRaw else { return false }
            if let explicitMachineID, !explicitMachineID.isEmpty,
               let vmMachine = vm.machineID, !vmMachine.isEmpty
            {
                return vmMachine == explicitMachineID
            }
            return true
        }
    }

    /// Evicts all inactive cached `ThreadDetailViewModel` entries (keeping only mounted routes in
    /// `navigator.path` / `navigator.presentations` and VMs with active in-flight sends/decisions/attachments).
    @discardableResult
    public func evictInactiveDetails() -> Int {
        let protected = protectedDetailKeys()
        var evicted = 0
        for key in Array(detailViewModels.keys) where !protected.contains(key) {
            detailViewModels.removeValue(forKey: key)
            evicted += 1
        }
        if evicted > 0 {
            detailAccessOrder.removeAll { detailViewModels[$0] == nil }
        }
        return evicted
    }

    /// Enforces the LRU cache limit after routes pop off the navigation stack.
    func trimDetailViewModelsToLRUCap() {
        guard detailViewModels.count > Self.maxCachedDetailViewModels else { return }
        let protected = protectedDetailKeys()
        var idx = 0
        while detailViewModels.count > Self.maxCachedDetailViewModels && idx < detailAccessOrder.count {
            let candidate = detailAccessOrder[idx]
            if protected.contains(candidate) {
                idx += 1
                continue
            }
            detailViewModels.removeValue(forKey: candidate)
            detailAccessOrder.remove(at: idx)
        }
    }

    private func touchDetailAccessOrder(_ key: ThreadDetailKey) {
        detailAccessOrder.removeAll { $0 == key }
        detailAccessOrder.append(key)
    }

    private func protectedDetailKeys() -> Set<ThreadDetailKey> {
        var protected = Set<ThreadDetailKey>()
        var mountedThreadIDs = Set<String>()
        func collectRoute(_ route: GoatRoute) {
            guard let ref = route.threadRef else { return }
            mountedThreadIDs.insert(ref.threadId)
            mountedThreadIDs.insert(HostScopedThreadID.rawThreadID(from: ref.threadId))
            let envID = ref.environmentId.isEmpty ? nil : ref.environmentId
            protected.insert(ThreadDetailKey(machineID: envID, threadID: ref.threadId))
            if envID != nil {
                protected.insert(ThreadDetailKey(machineID: nil, threadID: ref.threadId))
            }
        }
        for route in navigator.path { collectRoute(route) }
        for layer in navigator.presentations {
            collectRoute(layer.root)
            for route in layer.path { collectRoute(route) }
        }
        for (key, vm) in detailViewModels {
            if mountedThreadIDs.contains(key.threadID)
                || mountedThreadIDs.contains(HostScopedThreadID.rawThreadID(from: key.threadID))
                || vm.isSending
                || !vm.inFlightOutboxIDs.isEmpty
                || !vm.inFlightDecisionIDs.isEmpty
                || vm.isStagingAttachments
                || !vm.pendingOptimisticMessages.isEmpty {
                protected.insert(key)
            }
        }
        return protected
    }

    public func refresh() async {
        workspaceGeneration &+= 1
        let requestGen = workspaceGeneration
        let previousMachineID = _latestSnapshot?.activeMachine?.id

        if loadPhase == .idle {
            loadPhase = .loading
        }
        do {
            if let protectedDataGate {
                try await protectedDataGate.waitUntilAvailable()
            }
            if let cutoverGate {
                let (bootstrapState, uiState) = await cutoverGate.awaitMigration(waitForUnlock: false)
                guard requestGen == workspaceGeneration else { return }
                cutoverState = uiState
                // Block client startup whenever cutover migration is incomplete or failed.
                guard bootstrapState.allowsClientStartup else {
                    switch uiState {
                    case .waitingForDeviceUnlock:
                        setFailedPhase("Unlock your iPhone to complete Keychain cutover migration.")
                    case .postponed(let report):
                        setFailedPhase(report.summaryText)
                    case .failed(let message):
                        setFailedPhase(message)
                    default:
                        setFailedPhase("Keychain cutover migration must complete before connecting.")
                    }
                    return
                }
            }
            // If cutover just completed and we have no snapshot yet, hydrate synchronously from
            // `hot-shell-v1.json` before `loadWorkspaceSnapshot()` begins socket connects/bot grace.
            hydrateFromHotShellIfAvailable()
            let next = try await client.loadWorkspaceSnapshot()
            guard requestGen == workspaceGeneration else { return }
            applySnapshot(next, previousMachineID: previousMachineID)
            didHydrateFromHotShell = false
        } catch is CancellationError {
            if requestGen == workspaceGeneration, loadPhase == .loading {
                loadPhase = .idle
            }
            return
        } catch {
            guard requestGen == workspaceGeneration else { return }
            if _latestSnapshot != nil {
                // RN keeps the loaded lists and shows nothing for a failed refresh (use-environment-pull-refresh.ts:
                // 125-134 drops the outcome); a lost connection shows through machine state in the status pill.
                reportFailure("refresh", error)
            } else {
                setFailedPhase(error.localizedDescription)
            }
        }
    }

    public func retryCutoverMigration() async {
        guard let cutoverGate else { return }
        cutoverState = .migrating
        let (bootstrapState, uiState) = await cutoverGate.awaitMigration(waitForUnlock: true)
        cutoverState = uiState
        if bootstrapState.allowsClientStartup {
            await refresh()
        } else if case .failed(let message) = uiState {
            setFailedPhase(message)
        }
    }

    private func setFailedPhase(_ message: String) {
        if loadPhase != .failed(message) {
            loadPhase = .failed(message)
        }
    }

    public func selectMachine(id: String) async {
        workspaceGeneration &+= 1
        let requestGen = workspaceGeneration
        let previousMachineID = snapshot?.activeMachine?.id
        do {
            let next = try await client.selectMachine(id: id)
            guard requestGen == workspaceGeneration else { return }
            applySnapshot(next, previousMachineID: previousMachineID)
            isMachinePickerPresented = false
        } catch {
            guard requestGen == workspaceGeneration else { return }
            if _latestSnapshot != nil {
                // RN's pick is local state and cannot fail (fleetModel.ts:739-769): the pick stands, the core's
                // failure is logged.
                reportFailure("selectMachine", error)
            } else {
                setFailedPhase(error.localizedDescription)
            }
        }
    }

    /// Resolves the canonical machine ID for a bot or thread:
    /// 1) Exact `(botHost, threadID)` match (disambiguates duplicate thread IDs across hosts).
    /// 2) Unique known thread owner in `snapshot.threads` (e.g. a bot linking to a unique thread on another host).
    /// 3) Canonical machine ID matching `bot.machineID`.
    /// 4) Active machine fallback.
    public func resolvedMachineID(for bot: BotRosterItem, threadID: String? = nil) -> String? {
        let matchedBotMachineID = snapshot?.machines.first(where: { $0.id == bot.machineID })?.id
            ?? snapshot?.machines.first(where: { $0.name == bot.machineID })?.id

        if let threadID {
            let matchingThreads = snapshot?.threads.filter { $0.id == threadID } ?? []
            if let hostScoped = matchingThreads.first(where: { thread in
                if let matchedBotMachineID, thread.machineID == matchedBotMachineID {
                    return true
                }
                return thread.machineID == bot.machineID
            }), !hostScoped.machineID.isEmpty {
                return canonicalMachineID(for: hostScoped.machineID)
            }
            if matchingThreads.count == 1, !matchingThreads[0].machineID.isEmpty {
                return canonicalMachineID(for: matchingThreads[0].machineID)
            }
        }
        if let matchedBotMachineID {
            return matchedBotMachineID
        }
        return snapshot?.activeMachine?.id
    }

    /// Opens a newly launched thread only if the user did not switch tabs, active machine,
    /// or open another thread (including the same thread ID on a different host) while
    /// post-launch refresh calls were awaiting.
    @discardableResult
    public func openLaunchedThreadIfContextUnchanged(
        _ created: ThreadSummary,
        expectedTab: WorkspaceTab,
        expectedActiveMachineID: String?,
        expectedSelectedThreadID: String?,
        expectedSelectedThreadMachineID: String? = nil
    ) -> Bool {
        guard selectedTab == expectedTab,
              snapshot?.activeMachine?.id == expectedActiveMachineID,
              selectedThreadID == expectedSelectedThreadID,
              selectedThreadMachineID == expectedSelectedThreadMachineID else {
            return false
        }
        openThread(id: created.id, machineID: created.machineID)
        return true
    }

    /// Outcome of resolving a `goat-thread://v1/<id>` link across paired & fleet peer machines,
    /// matching RN `MobileThreadLinkTarget` (`apps/mobile/src/lib/mobileThreadLinks.ts`): fails closed
    /// on `.ambiguous` when multiple distinct machines hold the same raw thread ID.
    public enum LinkedThreadResolution: Sendable, Equatable {
        case resolved(GoatThreadRef)
        case ambiguous
    }

    /// Resolves a `goat-thread://v1/<id>` target across ALL paired and fleet-relayed threads in the live workspace,
    /// matching RN `resolveMobileThreadLink` (`apps/mobile/src/lib/mobileThreadLinks.ts:52-118`):
    /// 1) Explicit host-scoped `env::id` or `goat2-remote:<node>:<id>` matches.
    /// 2) Same remote machine child when the current thread is itself a `goat2-remote:<node>:...` thread.
    /// 3) Direct match on the current environment.
    /// 4) Unique match across any other paired machine or fleet-relayed peer thread in `threads`; multiple distinct
    ///    matches return `.ambiguous` (fail closed, matching RN `THREAD_LINK_AMBIGUOUS`).
    /// 5) Fallback to `(currentEnvironmentID, goat2-remote:<contextNode>:<id>)` when inside a relayed remote thread,
    ///    else `(currentEnvironmentID, threadID)`.
    public static func resolveLinkedThread(
        threadID rawOrScopedID: String,
        currentEnvironmentID: String,
        currentThreadID: String? = nil,
        threads: [ThreadSummary],
        machines: [MachineSummary]
    ) -> LinkedThreadResolution {
        let trimmed = rawOrScopedID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return .resolved(GoatThreadRef(environmentId: currentEnvironmentID, threadId: rawOrScopedID))
        }
        let decoded = trimmed.removingPercentEncoding ?? trimmed
        let candidates = decoded == trimmed ? [trimmed] : [trimmed, decoded]

        func parseRemote(_ value: String) -> (nodeID: String, rawThreadID: String)? {
            let raw = HostScopedThreadID.rawThreadID(from: value)
            guard raw.hasPrefix("goat2-remote:") else { return nil }
            let rest = raw.dropFirst("goat2-remote:".count)
            guard let colon = rest.firstIndex(of: ":") else { return nil }
            let nodeID = String(rest[..<colon])
            let inner = String(rest[rest.index(after: colon)...])
            guard !nodeID.isEmpty, !inner.isEmpty else { return nil }
            return (nodeID, inner)
        }

        func resolveMachineID(_ candidate: String) -> String {
            if machines.contains(where: { $0.id == candidate }) { return candidate }
            if let byName = machines.first(where: { $0.name == candidate }) { return byName.id }
            return candidate
        }

        // 1. Explicit HostScopedThreadID (`env::raw`)
        for candidate in candidates {
            if let parsed = HostScopedThreadID.parse(candidate) {
                let envID = resolveMachineID(parsed.environmentID)
                if let exact = threads.first(where: { $0.id == candidate || (resolveMachineID($0.machineID) == envID && HostScopedThreadID.rawThreadID(from: $0.id) == parsed.threadID) }) {
                    return .resolved(GoatThreadRef(environmentId: resolveMachineID(exact.machineID), threadId: exact.id))
                }
                if machines.contains(where: { $0.id == envID }) {
                    return .resolved(GoatThreadRef(environmentId: envID, threadId: candidate))
                }
            }
        }

        // 2. Explicit `goat2-remote:<node>:<raw>`
        for candidate in candidates where parseRemote(candidate) != nil {
            if let own = threads.first(where: { resolveMachineID($0.machineID) == currentEnvironmentID && HostScopedThreadID.rawThreadID(from: $0.id) == candidate }) {
                return .resolved(GoatThreadRef(environmentId: resolveMachineID(own.machineID), threadId: own.id))
            }
            let exact = threads.filter { HostScopedThreadID.rawThreadID(from: $0.id) == candidate }
            if exact.count == 1 {
                return .resolved(GoatThreadRef(environmentId: resolveMachineID(exact[0].machineID), threadId: exact[0].id))
            }
            return .resolved(GoatThreadRef(environmentId: currentEnvironmentID, threadId: candidate))
        }

        // 3. Same remote peer when linking from inside a `goat2-remote:<contextNode>:...` thread
        let contextRemoteNode = currentThreadID.flatMap(parseRemote)?.nodeID
        if let contextRemoteNode {
            for candidate in candidates {
                let remoteID = "goat2-remote:\(contextRemoteNode):\(candidate)"
                if let samePeer = threads.first(where: {
                    resolveMachineID($0.machineID) == currentEnvironmentID
                        && HostScopedThreadID.rawThreadID(from: $0.id) == remoteID
                }) {
                    return .resolved(GoatThreadRef(environmentId: resolveMachineID(samePeer.machineID), threadId: samePeer.id))
                }
            }
        }

        // 4. Current environment match
        for candidate in candidates {
            if let own = threads.first(where: {
                resolveMachineID($0.machineID) == currentEnvironmentID
                    && ($0.id == candidate || HostScopedThreadID.rawThreadID(from: $0.id) == candidate)
            }) {
                return .resolved(GoatThreadRef(environmentId: resolveMachineID(own.machineID), threadId: own.id))
            }
        }

        // 5. Cross-machine match across all paired & fleet peer threads (fail closed on ambiguity per RN mobileThreadLinks.ts:90-99)
        for candidate in candidates {
            var matches: [GoatThreadRef] = []
            var seenKeys: Set<String> = []
            for thread in threads {
                let machineID = resolveMachineID(thread.machineID)
                let key = "\(machineID)\u{0000}\(thread.id)"
                guard seenKeys.insert(key).inserted else { continue }
                let raw = HostScopedThreadID.rawThreadID(from: thread.id)
                if thread.id == candidate || raw == candidate || parseRemote(raw)?.rawThreadID == candidate {
                    matches.append(GoatThreadRef(environmentId: machineID, threadId: thread.id))
                }
            }
            if matches.count == 1 {
                return .resolved(matches[0])
            }
            if matches.count > 1 {
                return .ambiguous
            }
        }

        // 6. Fallback: preserve relaying remote node when inside a relayed remote thread (RN mobileThreadLinks.ts:115-117)
        if let contextRemoteNode {
            return .resolved(GoatThreadRef(
                environmentId: currentEnvironmentID,
                threadId: "goat2-remote:\(contextRemoteNode):\(trimmed)"
            ))
        }
        return .resolved(GoatThreadRef(environmentId: currentEnvironmentID, threadId: trimmed))
    }

    /// Resolves a linked thread ID against the live workspace snapshot across all paired + fleet peer machines.
    public func resolveLinkedThread(
        threadID: String,
        currentEnvironmentID: String,
        currentThreadID: String? = nil
    ) -> LinkedThreadResolution {
        Self.resolveLinkedThread(
            threadID: threadID,
            currentEnvironmentID: currentEnvironmentID,
            currentThreadID: currentThreadID,
            threads: snapshot?.threads ?? [],
            machines: snapshot?.machines ?? []
        )
    }

    /// Opens a linked thread after resolving its owning machine across all paired + fleet peer machines.
    /// Fails closed (returns `false`) when the target thread ID is ambiguous across multiple machines.
    @discardableResult
    public func openLinkedThread(
        threadID: String,
        currentEnvironmentID: String,
        currentThreadID: String? = nil
    ) -> Bool {
        switch resolveLinkedThread(
            threadID: threadID,
            currentEnvironmentID: currentEnvironmentID,
            currentThreadID: currentThreadID
        ) {
        case .resolved(let ref):
            return navigator.openLinkedThread(ref)
        case .ambiguous:
            return false
        }
    }

    public func openThread(id: String, machineID: String? = nil) {
        let machine: String?
        if let explicit = machineID, !explicit.isEmpty {
            if let snapshot, !snapshot.machines.contains(where: { $0.id == explicit }) {
                if let threadMachineID = snapshot.threads.first(where: { $0.id == id })?.machineID,
                   snapshot.machines.contains(where: { $0.id == threadMachineID }) {
                    machine = threadMachineID
                } else if let byName = snapshot.machines.first(where: { $0.name == explicit }) {
                    machine = byName.id
                } else {
                    machine = explicit
                }
            } else {
                machine = explicit
            }
        } else {
            let inferred = snapshot?.threads.first(where: { $0.id == id })?.machineID
                ?? snapshot?.activeMachine?.id
            machine = inferred.map(canonicalMachineID(for:))
        }
        // RN's Bots, Threads and Inbox rows open a thread with `selectWorkspaceDetail`: it becomes the workspace
        // page (phone push, iPad detail column) and Threads is selected underneath (`AdaptiveWorkspaceLayout.tsx:478-499`).
        let route = GoatRoute.thread(.existing(GoatThreadRef(environmentId: machine ?? "", threadId: id)))
        navigator.selectDetail(route)
    }

    /// Removes the selected thread (and anything pushed above it) from the workspace stack.
    public func closeSelectedThread() {
        if let index = navigator.path.firstIndex(where: { $0.name == .thread }) {
            navigator.path.removeSubrange(index...)
        }
    }

    /// Opens Add Environment (RN `SettingsEnvironmentNew`, a card) with the route's intent. The page is drawn
    /// by the registration in `GoatAppDestinations`; without it (unit tests) only the pairing model is created.
    /// From a tab (the Machines sheet's Pair a machine, empty states) RN calls `openSettings`, which opens the page
    /// under the Settings tab (`BotsTabScreen.tsx:966`, `settings-navigation.ts:120-127`); inside Settings the card is
    /// pushed on the Settings stack.
    public func presentPairing(route: AddEnvironmentRoute = AddEnvironmentRoute()) {
        guard !isBlockedByCutover else { return }
        if activePairingViewModel == nil {
            activePairingViewModel = PairingViewModel(client: client, identity: identity, route: route)
        }
        guard navigator.canOpen(.settingsEnvironmentNew),
              navigator.path.last?.name != .settingsEnvironmentNew,
              let page = GoatRoute.settingsPageRoute(.settingsEnvironmentNew, GoatRouteParams(route.settingsParams))
        else { return }
        // From a tab RN calls openSettings (the Settings tab with this page); inside Settings it pushes.
        if navigator.isSettingsOpen {
            navigator.navigate(page)
        } else {
            navigator.openSettings(page)
        }
    }

    public func dismissPairing() {
        activePairingViewModel = nil
    }

    private func canonicalMachineID(for candidate: String) -> String {
        guard let machines = snapshot?.machines else { return candidate }
        if machines.contains(where: { $0.id == candidate }) {
            return candidate
        }
        if let matchedByName = machines.first(where: { $0.name == candidate }) {
            return matchedByName.id
        }
        return candidate
    }

    private func applySnapshot(_ next: WorkspaceSnapshot, previousMachineID: String?) {
        if loadPhase == .loaded, let existing = _latestSnapshot, existing == next {
            perfSnapshotSkippedIdenticalCount &+= 1
            return
        }
        perfSnapshotApplyCount &+= 1
        _latestSnapshot = next
        if loadPhase != .loaded { loadPhase = .loaded }
        if machines != next.machines { machines = next.machines }
        if activeMachine != next.activeMachine { activeMachine = next.activeMachine }
        if bots != next.bots { bots = next.bots }
        if threads != next.threads {
            threads = next.threads
            var nextTitles: [String: String] = [:]
            nextTitles.reserveCapacity(next.threads.count)
            for t in next.threads { nextTitles[t.id] = t.title }
            if threadTitlesByID != nextTitles {
                threadTitlesByID = nextTitles
            }
        }
        if inboxItems != next.inboxItems { inboxItems = next.inboxItems }
        let nextNeedsYou = next.needsYouCount
        if needsYouCount != nextNeedsYou { needsYouCount = nextNeedsYou }
        if librarySections != next.librarySections { librarySections = next.librarySections }
        snapshotRevision &+= 1

        let validMachineIDs = Set(next.machines.map(\.id))
        let nextMachineID = next.activeMachine?.id
        if previousMachineID != nextMachineID {
            selectedThreadID = nil
            selectedThreadMachineID = nil
        } else if let selectedMachine = selectedThreadMachineID, !validMachineIDs.contains(selectedMachine) {
            selectedThreadID = nil
            selectedThreadMachineID = nil
        }
        detailViewModels = detailViewModels.filter { key, _ in
            guard let machineID = key.machineID else { return true }
            return validMachineIDs.contains(machineID)
        }
        detailAccessOrder.removeAll { detailViewModels[$0] == nil }
    }
}

/// Auto-removing NotificationCenter observer wrapper compatible with Swift 6 nonisolated `deinit`.
private final class LiveNotificationToken: @unchecked Sendable {
    private let token: any NSObjectProtocol
    init(_ token: any NSObjectProtocol) { self.token = token }
    deinit { NotificationCenter.default.removeObserver(token) }
}
