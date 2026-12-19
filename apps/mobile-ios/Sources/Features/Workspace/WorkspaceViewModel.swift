import Foundation
import Observation

/// Thin presentation load state following UX-STATE-01 (explicit loading, loaded, and recoverable error states).
public enum WorkspaceLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(WorkspaceSnapshot)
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
    public var pendingBotsComposeNonce: UInt64 = 0
    public var pendingThreadsComposeNonce: UInt64 = 0
    public private(set) var hasPendingBotsComposeRequest: Bool = false
    public private(set) var hasPendingThreadsComposeRequest: Bool = false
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
    public let fleetUI = FleetUIStore()
    /// Top-left account avatar menu (RN `AccountMenuPopover`), opened from every tab header.
    public var isAccountMenuPresented: Bool = false
    /// The popover shows its inline machine list for Media Studio (`AccountMenuPopover.tsx:194-204`).
    public var isPickingMediaMachine: Bool = false
    /// The machine the user chose in the Machines sheet this session, `nil` for none (RN
    /// `fleetUi.selectedEnvironmentId`, which starts as `null`, `fleetModel.ts:535-541`). The core's active
    /// host is not a user choice.
    public private(set) var fleetSelectedMachineID: String?
    /// The Threads tab's All / Terminals choice (RN `useThreadsTabFilter`, `WorkspaceRootScreen.tsx:275,558`):
    /// while it is Terminals the Threads dock pill reads New terminal (`WorkspaceMuseDock.tsx:149-168`).
    @ObservationIgnored public var threadsTabFilter: ThreadsTabFilterStore = .shared
    /// Opens RN's `NewTerminalSheet` (`WorkspaceRootScreen.tsx:273-274,561`), shared by the dock pill and the
    /// Terminals roster; set by the lane that owns the terminal launcher. Nil hides both.
    public var newTerminalAction: (@MainActor () -> Void)?
    /// RN `newTaskDestination` (`AdaptiveWorkspaceLayout.tsx:504-566`) picks a Thread draft or Choose project;
    /// set by the lane that owns the draft. Without it New thread opens Choose project.
    @ObservationIgnored public var newTaskDestination: (@MainActor () -> GoatRoute)?
    /// Library's selected segment, kept here so it survives tab switches (RN keeps the tab mounted).
    public var librarySegment: LibrarySegment = .memory
    /// Device settings (Appearance, Notification privacy, Storage, Diagnostics) opened from the account menu.
    public let deviceSettings: LibraryViewModel
    public var appearancePreference: AppearancePreference = .system
    public private(set) var loadState: WorkspaceLoadState = .idle
    public private(set) var cutoverState: KeychainCutoverMigrationState = .idle
    public private(set) var connectionBannerMessage: String?

    public var isPairingSheetPresented: Bool {
        get { activePairingViewModel != nil }
        set {
            if newValue {
                presentPairing()
            } else {
                dismissPairing()
            }
        }
    }

    private var detailViewModels: [ThreadDetailKey: ThreadDetailViewModel] = [:]
    private var workspaceGeneration: UInt64 = 0

    public init(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil,
        cutoverGate: BootstrapCutoverGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil,
        biometricAuthorizer: (any BiometricApprovalAuthorizer)? = nil,
        navigator: GoatNavigator? = nil
    ) {
        let resolvedGate = cutoverGate ?? migrator.map { BootstrapCutoverGate(migrator: $0) }
        self.cutoverGate = resolvedGate
        if let resolvedGate {
            self.client = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: resolvedGate)
        } else {
            self.client = client
        }
        self.identity = identity
        self.protectedDataGate = protectedDataGate
        self.navigator = navigator ?? GoatNavigator(registry: GoatDestinationRegistry())
        self.deviceSettings = LibraryViewModel()
        #if canImport(LocalAuthentication)
        self.biometricAuthorizer = biometricAuthorizer ?? LocalAuthenticationBiometricAuthorizer()
        #else
        self.biometricAuthorizer = biometricAuthorizer ?? FailClosedBiometricAuthorizer()
        #endif
        registerWorkspaceRoutes()
    }

    /// True only when a configured startup Keychain cutover gate cannot finish (U1-16).
    /// While it runs, the shell shows and the gated client holds every call until it completes.
    public var isBlockedByCutover: Bool {
        guard cutoverGate != nil else { return false }
        return cutoverState.blocksShell
    }

    public var snapshot: WorkspaceSnapshot? {
        if case .loaded(let snapshot) = loadState {
            return snapshot
        }
        return nil
    }

    public var needsYouCount: Int {
        snapshot?.needsYouCount ?? 0
    }

    public var accountInitials: String {
        // RN's avatar shows "G" until GOAT 2 accounts land (`WorkspaceTabHeader.tsx:74`, `WorkspaceRootScreen.tsx:360`).
        "G"
    }

    /// Loads saved device settings with the shell so a saved appearance applies at launch.
    public func loadDeviceSettings() async {
        await deviceSettings.load(using: client, identity: identity)
        if let saved = deviceSettings.settings?.appearance {
            applyAppearance(saved)
        }
    }

    /// Returns a stable `ThreadDetailViewModel` scoped by the thread's owning machine + thread ID
    /// so opening threads across multiple hosts (e.g., All Hosts filter) loads the right host,
    /// while switching or removing machines never reuses stale thread context.
    public func detailViewModel(for threadID: String, machineID explicitMachineID: String? = nil) -> ThreadDetailViewModel {
        let resolvedMachineID = explicitMachineID
            ?? (selectedThreadID == threadID ? selectedThreadMachineID : nil)
            ?? snapshot?.threads.first(where: { $0.id == threadID })?.machineID
            ?? snapshot?.activeMachine?.id
        let key = ThreadDetailKey(machineID: resolvedMachineID, threadID: threadID)
        if let existing = detailViewModels[key] {
            return existing
        }
        let created = ThreadDetailViewModel(
            threadID: threadID,
            machineID: resolvedMachineID,
            client: client,
            biometricAuthorizer: biometricAuthorizer
        )
        detailViewModels[key] = created
        return created
    }

    public func refresh() async {
        workspaceGeneration &+= 1
        let requestGen = workspaceGeneration
        let previousMachineID = snapshot?.activeMachine?.id

        if case .idle = loadState {
            loadState = .loading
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
                        loadState = .failed("Unlock your iPhone to complete Keychain cutover migration.")
                    case .postponed(let report):
                        loadState = .failed(report.summaryText)
                    case .failed(let message):
                        loadState = .failed(message)
                    default:
                        loadState = .failed("Keychain cutover migration must complete before connecting.")
                    }
                    return
                }
            }
            let next = try await client.loadWorkspaceSnapshot()
            guard requestGen == workspaceGeneration else { return }
            applySnapshot(next, previousMachineID: previousMachineID)
        } catch is CancellationError {
            if requestGen == workspaceGeneration, case .loading = loadState {
                loadState = .idle
            }
            return
        } catch {
            guard requestGen == workspaceGeneration else { return }
            if snapshot != nil {
                connectionBannerMessage = error.localizedDescription
            } else {
                loadState = .failed(error.localizedDescription)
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
            loadState = .failed(message)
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
            fleetSelectedMachineID = id
            isMachinePickerPresented = false
        } catch let error as GoatCoreError {
            guard requestGen == workspaceGeneration else { return }
            if snapshot != nil {
                connectionBannerMessage = error.localizedDescription
            } else if case .authExpired = error {
                connectionBannerMessage = error.localizedDescription
            } else {
                loadState = .failed(error.localizedDescription)
            }
        } catch {
            guard requestGen == workspaceGeneration else { return }
            if snapshot != nil {
                connectionBannerMessage = error.localizedDescription
            } else {
                loadState = .failed(error.localizedDescription)
            }
        }
    }

    public func reconnectMachine(id: String) async {
        do {
            _ = try await client.reconnectMachine(id: id)
            await refresh()
        } catch {
            connectionBannerMessage = error.localizedDescription
        }
    }

    public func removeMachine(id: String) async {
        workspaceGeneration &+= 1
        let requestGen = workspaceGeneration
        let previousMachineID = snapshot?.activeMachine?.id
        do {
            let next = try await client.removeMachine(id: id)
            guard requestGen == workspaceGeneration else { return }
            detailViewModels = detailViewModels.filter { $0.key.machineID != id }
            applySnapshot(next, previousMachineID: previousMachineID)
        } catch {
            guard requestGen == workspaceGeneration else { return }
            connectionBannerMessage = error.localizedDescription
        }
    }

    public func resolveDecision(id: String, action: InboxDecisionAction) async {
        guard snapshot?.inboxItems.contains(where: { $0.id == id }) == true else {
            connectionBannerMessage = "Cannot resolve unknown decision \(id)."
            return
        }
        // Inbox approvals have no biometric prompt: the shipping RN app asks for Face ID only in the QR approval
        // sheet, never for runtime approvals (audit U2-26, coordinator ruling 2026-12-19).
        do {
            try await client.resolveDecision(decisionID: id, action: action)
            await refresh()
        } catch {
            if snapshot != nil {
                connectionBannerMessage = error.localizedDescription
            } else {
                loadState = .failed(error.localizedDescription)
            }
        }
    }

    /// Resolves the canonical machine ID for a bot or thread:
    /// 1) Exact `(botHost, threadID)` match (disambiguates duplicate thread IDs across hosts).
    /// 2) Unique known thread owner in `snapshot.threads` (e.g. a bot linking to a unique thread on another host).
    /// 3) Canonical machine ID matching `bot.machineName`.
    /// 4) Active machine fallback.
    public func resolvedMachineID(for bot: BotRosterItem, threadID: String? = nil) -> String? {
        let matchedBotMachineID = snapshot?.machines.first(where: { $0.id == bot.machineName })?.id
            ?? snapshot?.machines.first(where: { $0.name == bot.machineName })?.id

        if let threadID {
            let matchingThreads = snapshot?.threads.filter { $0.id == threadID } ?? []
            if let hostScoped = matchingThreads.first(where: { thread in
                if let matchedBotMachineID, thread.machineID == matchedBotMachineID {
                    return true
                }
                return thread.machineName == bot.machineName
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

    /// Consumes a pending Bots compose request exactly once so remounting the tab never replays it.
    public func consumePendingBotsComposeRequest() -> Bool {
        guard hasPendingBotsComposeRequest else { return false }
        hasPendingBotsComposeRequest = false
        return true
    }

    /// Consumes a pending Threads compose request exactly once so remounting the tab never replays it.
    public func consumePendingThreadsComposeRequest() -> Bool {
        guard hasPendingThreadsComposeRequest else { return false }
        hasPendingThreadsComposeRequest = false
        return true
    }

    /// Opens Add Environment (RN `SettingsEnvironmentNew`, a card) with the route's intent. The page is drawn
    /// by the registration in `GoatAppDestinations`; without it (unit tests) only the pairing model is created.
    public func presentPairing(route: AddEnvironmentRoute = AddEnvironmentRoute()) {
        guard !isBlockedByCutover else { return }
        if activePairingViewModel == nil {
            activePairingViewModel = PairingViewModel(client: client, identity: identity, route: route)
        }
        guard navigator.canOpen(.settingsEnvironmentNew),
              navigator.path.last?.name != .settingsEnvironmentNew,
              let page = GoatRoute.settingsPageRoute(.settingsEnvironmentNew, GoatRouteParams(route.settingsParams))
        else { return }
        navigator.navigate(page)
    }

    public func dismissPairing() {
        activePairingViewModel = nil
    }

    public func dismissConnectionBanner() {
        connectionBannerMessage = nil
    }

    public func applyAppearance(_ preference: AppearancePreference) {
        appearancePreference = preference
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
        loadState = .loaded(next)
        connectionBannerMessage = nil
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
    }
}
