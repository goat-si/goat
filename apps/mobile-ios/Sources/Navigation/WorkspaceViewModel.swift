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
    struct ThreadDetailKey: Hashable {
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
    /// Workspace-scoped Rust `ConversationFindHandle` bridge (`MIG-14`).
    @ObservationIgnored public let conversationFind = WorkspaceConversationFindBridge()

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
    public internal(set) var activePairingViewModel: PairingViewModel?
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
    public internal(set) var loadPhase: WorkspaceLoadPhase = .idle
    public internal(set) var machines: [MachineSummary] = []
    public internal(set) var activeMachine: MachineSummary?
    public internal(set) var bots: [BotRosterItem] = []
    public internal(set) var threads: [ThreadSummary] = []
    public internal(set) var inboxItems: [InboxDecisionItem] = []
    public internal(set) var needsYouCount: Int = 0
    public internal(set) var librarySections: [LibrarySectionSummary] = []
    /// Non-streaming thread title lookup updated ONLY when a thread's title changes (prevents Inbox re-renders on streaming ticks).
    public internal(set) var threadTitlesByID: [String: String] = [:]
    internal var snapshotRevision: UInt64 = 0
    @ObservationIgnored internal var _latestSnapshot: WorkspaceSnapshot?
    /// True when `init` pre-hydrated cached hot-shell data from disk before the first `refresh()` dialed sockets.
    @ObservationIgnored internal var didHydrateFromHotShell: Bool = false
    /// Cold-start critical-path deferral gate (`B18-PERF-07`).
    @ObservationIgnored public let coldStartGate = ColdStartCriticalPathGate()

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

    @ObservationIgnored internal var detailViewModels: [ThreadDetailKey: ThreadDetailViewModel] = [:]
    @ObservationIgnored internal var detailAccessOrder: [ThreadDetailKey] = []
    @ObservationIgnored private var workspaceGeneration: UInt64 = 0
    @ObservationIgnored internal var snapshotCommitGeneration: UInt64 = 0
    @ObservationIgnored internal var lastAppliedLiveRevisionToken: LiveWorkspaceRevisionToken?
    @ObservationIgnored private let liveRefreshCoalescer = LiveRefreshCoalescer()
    @ObservationIgnored private var liveWorkspaceObserver: LiveNotificationToken?
    @ObservationIgnored private var memoryWarningObserver: LiveNotificationToken?
    @ObservationIgnored private var backgroundObserver: LiveNotificationToken?
    @ObservationIgnored internal let coldStartHotShellStore: NativeHotShellSnapshotStore?
    @ObservationIgnored internal var hotShellHydrationTask: Task<Void, Never>?
    @ObservationIgnored internal var perfSnapshotApplyCount: Int = 0
    @ObservationIgnored internal var perfSnapshotSkippedIdenticalCount: Int = 0
    @ObservationIgnored internal var perfMainActorThreadEqualityChecks: Int = 0
    @ObservationIgnored internal var perfTitleIndexFullRebuilds: Int = 0
    @ObservationIgnored internal var perfTitleIndexIncrementalUpdates: Int = 0

    public init(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil,
        cutoverGate: BootstrapCutoverGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil,
        biometricAuthorizer: (any BiometricApprovalAuthorizer)? = nil,
        navigator: GoatNavigator? = nil,
        fleetUI: FleetUIStore? = nil,
        hotShellStore: NativeHotShellSnapshotStore? = nil,
        deferHotShellHydration: Bool = (Bundle.main.bundleURL.pathExtension == "app")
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
            ?? self.cutoverGate?.hotShellStore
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

        // Cold-start hot-shell hydration: in production app launches, hop off MainActor with a
        // generation guard so 21+ hosts and disk JSON reads never stall MainActor on Frame 0.
        if deferHotShellHydration {
            scheduleHotShellHydrationOffMainActor(expectedGeneration: workspaceGeneration)
        } else {
            hydrateFromHotShellIfAvailable()
        }
    }

    private func hydrateFromHotShellIfAvailable() {
        guard !isBlockedByCutover, _latestSnapshot == nil else { return }
        if let cachedHotShell = Self.readHotShellSnapshot(
            client: client,
            coldStartHotShellStore: coldStartHotShellStore
        ) {
            let prepared = Self.prepareSnapshotUpdate(
                previous: nil,
                previousTitles: [:],
                previousLiveToken: nil,
                wasHotShell: false,
                isCurrentlyLoaded: false,
                next: cachedHotShell,
                nextLiveToken: nil
            )
            applyPreparedSnapshotUpdate(prepared, previousMachineID: nil)
            didHydrateFromHotShell = true
            tuneLiveClientBotHydrationGrace(hasCachedState: true, firstFrameReady: coldStartGate.isFirstFrameReady)
        }
    }

    private func scheduleHotShellHydrationOffMainActor(expectedGeneration: UInt64) {
        guard !isBlockedByCutover, _latestSnapshot == nil else { return }
        let client = self.client
        let store = self.coldStartHotShellStore
        let startCommitGen = snapshotCommitGeneration
        hotShellHydrationTask?.cancel()
        hotShellHydrationTask = Task { @MainActor [weak self] in
            let prepared = try? await Self.loadOffMainActor { () -> PreparedWorkspaceSnapshotUpdate? in
                guard let cachedHotShell = Self.readHotShellSnapshot(
                    client: client,
                    coldStartHotShellStore: store
                ) else { return nil }
                return Self.prepareSnapshotUpdate(
                    previous: nil,
                    previousTitles: [:],
                    previousLiveToken: nil,
                    wasHotShell: false,
                    isCurrentlyLoaded: false,
                    next: cachedHotShell,
                    nextLiveToken: nil
                )
            }
            guard let self,
                  !Task.isCancelled,
                  self.snapshotCommitGeneration == startCommitGen,
                  !self.isBlockedByCutover,
                  self._latestSnapshot == nil,
                  let prepared else {
                return
            }
            _ = expectedGeneration
            self.applyPreparedSnapshotUpdate(prepared, previousMachineID: nil)
            self.didHydrateFromHotShell = true
            self.tuneLiveClientBotHydrationGrace(hasCachedState: true, firstFrameReady: self.coldStartGate.isFirstFrameReady)
        }
    }

    private nonisolated static func readHotShellSnapshot(
        client: any GoatCoreClientProtocol,
        coldStartHotShellStore: NativeHotShellSnapshotStore?
    ) -> WorkspaceSnapshot? {
        if let liveClient = unwrapReadyLiveClient(client),
           let cachedHotShell = liveClient.cachedHotShellWorkspaceSnapshot() {
            return cachedHotShell
        }
        if isDeferredLiveClient(client),
           let store = coldStartHotShellStore,
           let cachedHotShell = store.readSync()?.toColdWorkspaceSnapshot() {
            return cachedHotShell
        }
        return nil
    }

    private nonisolated static func loadOffMainActor<T: Sendable>(
        _ operation: @escaping @Sendable () async throws -> T
    ) async throws -> T {
        let worker = Task.detached(priority: .userInitiated) {
            try await operation()
        }
        return try await withTaskCancellationHandler {
            try await worker.value
        } onCancel: {
            worker.cancel()
        }
    }

    internal nonisolated static func unwrapReadyLiveClient(_ client: any GoatCoreClientProtocol) -> LiveGoatCoreClient? {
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

    private nonisolated static func isDeferredLiveClient(_ client: any GoatCoreClientProtocol) -> Bool {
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
            },
            resolveDeliveryThread: { [weak self] targetThreadID, machineHint in
                guard let self else { return nil }
                return ThreadDeliveryTargetResolver.resolve(
                    threadID: targetThreadID,
                    machine: machineHint,
                    threads: self.snapshot?.threads ?? [],
                    machines: self.snapshot?.machines ?? [],
                    currentEnvironmentID: resolvedMachineID
                )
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
            // If cutover just completed and we have no snapshot yet, hydrate off MainActor from
            // the canonical hot-shell file before `loadWorkspaceSnapshot()` begins socket connects/bot grace.
            if _latestSnapshot == nil, !isBlockedByCutover {
                let clientRef = self.client
                let storeRef = self.coldStartHotShellStore
                if let preparedHotShell = try? await Self.loadOffMainActor({ () -> PreparedWorkspaceSnapshotUpdate? in
                    guard let cachedHotShell = Self.readHotShellSnapshot(
                        client: clientRef,
                        coldStartHotShellStore: storeRef
                    ) else { return nil }
                    return Self.prepareSnapshotUpdate(
                        previous: nil,
                        previousTitles: [:],
                        previousLiveToken: nil,
                        wasHotShell: false,
                        isCurrentlyLoaded: false,
                        next: cachedHotShell,
                        nextLiveToken: nil
                    )
                }), requestGen == workspaceGeneration, _latestSnapshot == nil {
                    applyPreparedSnapshotUpdate(preparedHotShell, previousMachineID: nil)
                    didHydrateFromHotShell = true
                    tuneLiveClientBotHydrationGrace(hasCachedState: true, firstFrameReady: coldStartGate.isFirstFrameReady)
                }
            }
            let clientRef = self.client
            let previousSnapshot = _latestSnapshot
            let previousTitles = threadTitlesByID
            let previousLiveToken = lastAppliedLiveRevisionToken
            let wasHotShell = didHydrateFromHotShell
            let isCurrentlyLoaded = (loadPhase == .loaded)
            let startCommitGen = snapshotCommitGeneration
            let firstFrameReady = coldStartGate.isFirstFrameReady
            let prepared = try await Self.loadOffMainActor { () async throws -> PreparedWorkspaceSnapshotUpdate in
                if let live = Self.unwrapReadyLiveClient(clientRef), (wasHotShell || firstFrameReady) {
                    live.applyColdStartBotHydrationTuning(
                        hasCachedState: wasHotShell || previousSnapshot != nil,
                        firstFrameReady: firstFrameReady
                    )
                }
                let next = try await clientRef.loadWorkspaceSnapshot()
                let nextToken = Self.currentLiveRevisionToken(for: clientRef)
                return Self.prepareSnapshotUpdate(
                    previous: previousSnapshot,
                    previousTitles: previousTitles,
                    previousLiveToken: previousLiveToken,
                    wasHotShell: wasHotShell,
                    isCurrentlyLoaded: isCurrentlyLoaded,
                    next: next,
                    nextLiveToken: nextToken
                )
            }
            guard requestGen == workspaceGeneration else { return }
            let previousMachineID = _latestSnapshot?.activeMachine?.id
            if snapshotCommitGeneration == startCommitGen {
                applyPreparedSnapshotUpdate(prepared, previousMachineID: previousMachineID)
            } else {
                // Hot-shell hydrated concurrently while `loadWorkspaceSnapshot()` was in flight:
                // recompute the diff off MainActor against the latest committed snapshot.
                let latestSnap = _latestSnapshot
                let latestTitles = threadTitlesByID
                let latestToken = lastAppliedLiveRevisionToken
                let latestHotShell = didHydrateFromHotShell
                let latestLoaded = (loadPhase == .loaded)
                let rebased = try await Self.loadOffMainActor {
                    Self.prepareSnapshotUpdate(
                        previous: latestSnap,
                        previousTitles: latestTitles,
                        previousLiveToken: latestToken,
                        wasHotShell: latestHotShell,
                        isCurrentlyLoaded: latestLoaded,
                        next: prepared.snapshot,
                        nextLiveToken: prepared.liveToken
                    )
                }
                guard requestGen == workspaceGeneration else { return }
                applyPreparedSnapshotUpdate(rebased, previousMachineID: _latestSnapshot?.activeMachine?.id)
            }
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
        let previousSnapshot = _latestSnapshot
        let previousTitles = threadTitlesByID
        let previousLiveToken = lastAppliedLiveRevisionToken
        let wasHotShell = didHydrateFromHotShell
        let isCurrentlyLoaded = (loadPhase == .loaded)
        do {
            let clientRef = self.client
            let prepared = try await Self.loadOffMainActor { () async throws -> PreparedWorkspaceSnapshotUpdate in
                let next = try await clientRef.selectMachine(id: id)
                let nextToken = Self.currentLiveRevisionToken(for: clientRef)
                return Self.prepareSnapshotUpdate(
                    previous: previousSnapshot,
                    previousTitles: previousTitles,
                    previousLiveToken: previousLiveToken,
                    wasHotShell: wasHotShell,
                    isCurrentlyLoaded: isCurrentlyLoaded,
                    next: next,
                    nextLiveToken: nextToken
                )
            }
            guard requestGen == workspaceGeneration else { return }
            applyPreparedSnapshotUpdate(prepared, previousMachineID: previousMachineID)
            didHydrateFromHotShell = false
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
}

/// Auto-removing NotificationCenter observer wrapper compatible with Swift 6 nonisolated `deinit`.
private final class LiveNotificationToken: @unchecked Sendable {
    private let token: any NSObjectProtocol
    init(_ token: any NSObjectProtocol) { self.token = token }
    deinit { NotificationCenter.default.removeObserver(token) }
}
