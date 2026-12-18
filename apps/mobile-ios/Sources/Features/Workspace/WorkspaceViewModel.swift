import Foundation
import Observation

/// Thin presentation load state following UX-STATE-01 (explicit loading, loaded, and recoverable error states).
public enum WorkspaceLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(WorkspaceSnapshot)
    case failed(String)
}

/// Rows of RN `AccountMenuPopover` (`AccountMenuPopover.tsx`) that are backed by a working native feature.
/// RN's Account, Media Studio and Usage rows stay out until their native clients are wired into the app.
public enum AccountMenuItem: String, CaseIterable, Identifiable, Sendable {
    case pairedHosts
    case pullRequests
    case settings
    case pairMachine

    public enum Group: Sendable, Equatable {
        case primary
        case secondary
    }

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .pairedHosts: return "Paired hosts"
        case .pullRequests: return "Pull requests"
        case .settings: return "Settings"
        case .pairMachine: return "Pair a machine"
        }
    }

    public var sfSymbol: String {
        switch self {
        case .pairedHosts: return "desktopcomputer"
        case .pullRequests: return "arrow.triangle.pull"
        case .settings: return "gearshape"
        case .pairMachine: return "qrcode.viewfinder"
        }
    }

    public var group: Group {
        switch self {
        case .pairedHosts, .pullRequests: return .primary
        case .settings, .pairMachine: return .secondary
        }
    }
}

/// Sheets opened from the account menu (Pull requests, and the Pull request to Diff jump).
public enum AccountMenuDestination: Identifiable, Sendable, Equatable {
    case pullRequests
    case diff(threadID: String, initialFilePath: String?)

    public var id: String {
        switch self {
        case .pullRequests: return "pull-requests"
        case .diff(let threadID, let path): return "diff:\(threadID):\(path ?? "")"
        }
    }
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
    public var pendingThreadsFilterScope: ThreadsFilterScope?
    public var pendingBotsComposeNonce: UInt64 = 0
    public var pendingThreadsComposeNonce: UInt64 = 0
    public private(set) var hasPendingBotsComposeRequest: Bool = false
    public private(set) var hasPendingThreadsComposeRequest: Bool = false
    public private(set) var activePairingViewModel: PairingViewModel?
    public var isMachinePickerPresented: Bool = false
    /// Top-left account avatar menu (RN `AccountMenuPopover`), opened from every tab header.
    public var isAccountMenuPresented: Bool = false
    public var accountMenuDestination: AccountMenuDestination?
    /// Notice shown when a Pull request has no uniquely linked thread to open its diff.
    public private(set) var pullRequestDiffNotice: (message: String, externalURL: URL?)?
    /// Library's selected segment, kept here so it survives tab switches (RN keeps the tab mounted).
    public var librarySegment: LibrarySegment = .files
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

    /// True whenever a startup Keychain cutover gate is configured and has not yet succeeded.
    public var isBlockedByCutover: Bool {
        guard cutoverGate != nil else { return false }
        switch cutoverState {
        case .completed:
            return false
        case .idle, .waitingForDeviceUnlock, .migrating, .postponed, .failed:
            return true
        }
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
        snapshot?.accountInitials ?? "G"
    }

    // MARK: - Account menu (RN AccountMenuPopover)

    public var accountMenuItems: [AccountMenuItem] {
        // Settings selects the Settings tab, so it shows only once a screen draws RN's `Settings` route.
        AccountMenuItem.allCases.filter { $0 != .settings || navigator.canOpen(.settings) }
    }

    /// RN shows `gt("GOAT")` as the live account name until GOAT 2 accounts land.
    public var accountMenuTitle: String {
        "GOAT"
    }

    public var accountMenuSubtitle: String {
        let machines = snapshot?.machines ?? []
        guard !machines.isEmpty else { return "No hosts paired" }
        let online = machines.filter { $0.status == .online }.count
        let noun = machines.count == 1 ? "paired host" : "paired hosts"
        return "\(online) of \(machines.count) \(noun) online"
    }

    public func accountMenuBadge(for item: AccountMenuItem) -> String? {
        switch item {
        case .pairedHosts:
            let count = snapshot?.machines.count ?? 0
            return count > 0 ? "\(count)" : nil
        case .pullRequests:
            let count = snapshot?.librarySections.first(where: { $0.id == "pull-requests" })?.itemCount ?? 0
            return count > 0 ? "\(count)" : nil
        case .settings, .pairMachine:
            return nil
        }
    }

    public func presentAccountMenu() {
        // RN suppresses the popover while Settings is open (`WorkspaceRootScreen.tsx:563-567`).
        guard !navigator.isSettingsOpen else { return }
        isAccountMenuPresented = true
    }

    public func dismissAccountMenu() {
        isAccountMenuPresented = false
    }

    /// Closes the popover first, then runs the row's action (RN `runAction`).
    public func selectAccountMenuItem(_ item: AccountMenuItem) {
        isAccountMenuPresented = false
        switch item {
        case .pairedHosts:
            isMachinePickerPresented = true
        case .pullRequests:
            accountMenuDestination = .pullRequests
        case .settings:
            // iOS selects the Settings tab in place and keeps the dock (`AccountMenuPopover.tsx:206-212`).
            navigator.selectSettingsTab()
        case .pairMachine:
            presentPairing()
        }
    }

    /// Resolves a Pull request's "View diff" to its uniquely linked thread, or shows why it cannot.
    public func resolvePullRequestDiff(_ detail: PrDetailItem) -> AccountMenuDestination? {
        switch LibraryViewModel.resolveDiffTarget(for: detail, in: snapshot) {
        case .linkedThread(let threadID, let initialFilePath):
            pullRequestDiffNotice = nil
            return .diff(threadID: threadID, initialFilePath: initialFilePath)
        case .unavailable(let message, let externalURL):
            pullRequestDiffNotice = (message: message, externalURL: externalURL)
            return nil
        }
    }

    public func dismissPullRequestDiffNotice() {
        pullRequestDiffNotice = nil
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
        guard let item = snapshot?.inboxItems.first(where: { $0.id == id }) else {
            connectionBannerMessage = "Cannot resolve unknown decision \(id)."
            return
        }
        if action == .approve && item.requiresBiometricApproval {
            let authOutcome = await biometricAuthorizer.authorizeApproval(
                reason: "Authenticate to approve: \(item.title)"
            )
            switch authOutcome {
            case .authorized:
                break
            case .cancelled:
                connectionBannerMessage = "Approval cancelled."
                return
            case .denied(let reason), .unavailable(let reason):
                connectionBannerMessage = reason
                return
            }
            // Revalidate against live snapshot after biometric prompt before dispatching resolution.
            do {
                let liveSnapshot = try await client.loadWorkspaceSnapshot()
                guard liveSnapshot.inboxItems.first(where: { $0.id == id }) == item else {
                    connectionBannerMessage = "Decision \(id) changed or was already resolved before approval completed."
                    return
                }
            } catch {
                connectionBannerMessage = error.localizedDescription
                return
            }
        }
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
        // The thread becomes the workspace page above the current tab (phone push, iPad detail column).
        // Tab lanes porting RN `selectWorkspaceDetail` call sites use `navigator.selectDetail` instead.
        let route = GoatRoute.thread(.existing(GoatThreadRef(environmentId: machine ?? "", threadId: id)))
        if navigator.registry.canDraw(route) {
            navigator.path = [route]
        } else {
            navigator.onUnregisteredRoute(route)
        }
    }

    /// Removes the selected thread (and anything pushed above it) from the workspace stack.
    public func closeSelectedThread() {
        if let index = navigator.path.firstIndex(where: { $0.name == .thread }) {
            navigator.path.removeSubrange(index...)
        }
    }

    public func openArchivedThreads() {
        pendingThreadsFilterScope = .archived
        selectedTab = .threads
    }

    /// Dispatches the signature Muse Dock Row 1 composer pill action for the active tab (`Message GOAT` / `New thread`).
    public func triggerMuseComposerAction() {
        switch selectedTab {
        case .bots:
            hasPendingBotsComposeRequest = true
            pendingBotsComposeNonce &+= 1
        case .threads:
            hasPendingThreadsComposeRequest = true
            pendingThreadsComposeNonce &+= 1
        case .inbox, .library:
            break
        }
    }

    /// Triggers New Thread compose from iPad split-view chrome (sidebar / empty detail), switching to Threads if needed.
    public func triggerNewThreadFromSplitView() {
        selectedTab = .threads
        hasPendingThreadsComposeRequest = true
        pendingThreadsComposeNonce &+= 1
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

    public func presentPairing() {
        guard !isBlockedByCutover else { return }
        if activePairingViewModel == nil {
            activePairingViewModel = PairingViewModel(
                client: client,
                identity: identity,
                cutoverGate: cutoverGate,
                initialCutoverState: cutoverState
            )
        }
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
