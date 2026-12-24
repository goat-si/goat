import CoreGraphics
import Foundation
import Observation

/// An alert RN raises with `Dialog.alert` after a failed thread action.
public struct ThreadsAlert: Identifiable, Equatable, Sendable {
    public let id = UUID()
    public let title: String
    public let message: String

    public static func == (lhs: ThreadsAlert, rhs: ThreadsAlert) -> Bool {
        lhs.title == rhs.title && lhs.message == rhs.message
    }
}

/// RN `thread-undo-notice.ts`: "Settled thread", "Snoozed thread" or "Unpinned thread" with Undo for 5 seconds, and
/// Web's Undo after a delete.
public struct ThreadsUndoNotice: Identifiable, Equatable, Sendable {
    public enum Kind: Sendable { case settled, snoozed, unpinned, deleted }

    public let id = UUID()
    public let kind: Kind
    public let threadID: String
    let restorePin: Bool
    let restoreSnooze: Date?
    /// The computer that keeps the deleted thread's receipt.
    var receiptEnvironmentID: String?

    public var message: String {
        switch kind {
        case .settled: GoatL10n.sourceText("Settled thread")
        case .snoozed: GoatL10n.sourceText("Snoozed thread")
        case .unpinned: GoatL10n.sourceText("Unpinned thread")
        case .deleted: GoatL10n.sourceText("Deleted thread")
        }
    }

    public static func == (lhs: ThreadsUndoNotice, rhs: ThreadsUndoNotice) -> Bool { lhs.id == rhs.id }
}

/// Clipboard and haptics the tab uses, injectable for tests.
public struct ThreadsPlatformEffects: Sendable {
    public var copy: @MainActor @Sendable (String) -> Void
    public var lightImpact: @MainActor @Sendable () -> Void

    public init(copy: @escaping @MainActor @Sendable (String) -> Void,
                lightImpact: @escaping @MainActor @Sendable () -> Void) {
        self.copy = copy
        self.lightImpact = lightImpact
    }
}

/// View model of the Threads tab: filters, search, the lifecycle snapshot, Priority holds and row actions.
@Observable
@MainActor
public final class ThreadsViewModel {
    public let preferences: ThreadListPreferencesStore
    public let tabFilter: ThreadsTabFilterStore
    /// The device's preferences document (`goat.preferences`); Threads reads Show GOAT Bot threads from it.
    @ObservationIgnored public let appPreferences: SettingsPreferences
    @ObservationIgnored let effects: ThreadsPlatformEffects
    @ObservationIgnored let now: @MainActor () -> Date

    public var searchQuery: String = ""
    public private(set) var isSearchPresented = false
    /// The list's scroll offset when search opened; cancel restores it (RN `searchEntryOffset`).
    public private(set) var searchEntryOffset: CGFloat?

    public private(set) var lifecycle: ThreadListLifecycleSnapshot = .empty
    public private(set) var priorityHolds: [String: Bool] = [:]
    /// RN `budget` (`usePagedThreadList.ts:79-83`): the window and the machine and project scope it grew in.
    struct PageWindow: Equatable {
        var scope: String
        var limit: Int
    }

    var pageWindow = PageWindow(scope: "", limit: ThreadListPartition.previewCount)

    /// RN `scope`: the machine (the shared Machines sheet pick when attached) and the project.
    var pageWindowScope: String { "\(selectedMachineID ?? "*")|\(selectedProjectName ?? "*")" }

    /// RN `limit`: ordinary rows the list shows (10, then 20 more per Show more). A window grown in another scope
    /// reads as 10, however the scope changed (filter row, Machines sheet, reset).
    public internal(set) var pageLimit: Int {
        get { pageWindow.scope == pageWindowScope ? pageWindow.limit : ThreadListPartition.previewCount }
        set { pageWindow = PageWindow(scope: pageWindowScope, limit: newValue) }
    }

    /// RN resets the budget in the render that sees a new scope (`if (scope !== budget.scope) reset()`); the tab calls
    /// this when the scope changes so going back to an earlier scope starts at 10 rows too, and saved/route-expanded
    /// launch groups re-cap at the 25-row initial window (OPT-19 PR #6404).
    func syncPageWindow() {
        guard pageWindow.scope != pageWindowScope else { return }
        pageWindow = PageWindow(scope: pageWindowScope, limit: ThreadListPartition.previewCount)
        if !launchGroupLimits.isEmpty {
            launchGroupLimits.removeAll()
        }
    }
    /// The host page the list is built from (R7-07).
    public let pager = ThreadListPager()
    /// Bumped to ask the host again for the same page (Load failed · Retry, pull to refresh).
    public internal(set) var reloadToken: UInt64 = 0
    /// Bumped when the workspace's threads change, so the page follows the host (RN `storeRevision`).
    public internal(set) var hostRevision: UInt64 = 0
    @ObservationIgnored var workspaceThreads: [ThreadSummary]?
    public internal(set) var terminalSessions: [TerminalSessionItem] = []
    public let terminalCloses = ThreadsTerminalCloseModel()
    /// Each listed thread's linked pull requests, loaded per thread (`FfiThreadSummary` has none); a thread whose load
    /// failed has no entry and shows no badge.
    public internal(set) var linkedPullRequests: [String: [ThreadLinkedPullRequestRecord]] = [:]
    @ObservationIgnored var linkedPullRequestGeneration: UInt64 = 0
    @ObservationIgnored internal var linkedPullRequestLoadedAt: [String: Date] = [:]
    @ObservationIgnored internal var inFlightActionThreadIDs: Set<String> = []
    @ObservationIgnored internal var lastLiveLifecycleSignalAt: Date?
    @ObservationIgnored internal var liveLifecycleThrottleTask: Task<Void, Never>?
    static let liveLifecycleThrottleSeconds: TimeInterval = 1.5
    /// Bumped when a sheet or pushed screen over the list closes, so the rows read their data again.
    public internal(set) var rowDataToken: UInt64 = 0
    /// Bumped when a live `.goatLiveWorkspaceDidChange` signal arrives so lifecycle refreshes even when summary fields match.
    public internal(set) var liveLifecycleToken: UInt64 = 0
    /// Bumped when a live `.goatLiveTerminalsDidChange` signal arrives so the Terminals chip & roster refresh live.
    public internal(set) var terminalsRevision: UInt64 = 0
    /// Per-parent session page limits for expanded launch groups (`LaunchFoldConstants.page` = 25 per step).
    public private(set) var launchGroupLimits: [String: Int] = [:]
    /// Per-selected-thread route overrides for ancestor groups the user explicitly collapsed while selected.
    public private(set) var routeCollapsedLaunchGroupsBySelection: [String: Set<String>] = [:]
    /// Host `launch_pages/2` (`crossMachineLaunchChildren`) / `launch_pages/1` per-launcher targets.
    public internal(set) var launchPages: [String: ThreadLaunchPageTarget] = [:]
    /// Lazily fetched child threads per expanded parent ID (depth 1, 2, 3+ local or remote peer).
    public internal(set) var fetchedLaunchChildrenByParentID: [String: [ThreadSummary]] = [:]
    public internal(set) var fetchedLaunchChildrenRevision: UInt64 = 0
    /// Parent IDs currently fetching unloaded children from host/peer.
    public internal(set) var loadingLaunchGroupParentIDs: Set<String> = []
    /// Parent IDs whose latest child fetch failed and offers retry.
    public internal(set) var failedLaunchGroupParentIDs: Set<String> = []
    @ObservationIgnored internal var launchPageFetchTasks: [String: Task<Void, Never>] = [:]
    @ObservationIgnored internal var launchPageFetchGenerationByParentID: [String: UInt64] = [:]
    @ObservationIgnored internal var initialEmptyHydrationRevisionByParentID: [String: UInt64] = [:]
    /// Explicit per-launcher `shell_launcher_counts` rollups (when provided by host/FFI cache).
    public internal(set) var explicitLauncherRollups: [String: ThreadLauncherCountRollup] = [:]
    /// Derived per-launcher rollups computed during lazy child materialization from `workspaceThreads`.
    @ObservationIgnored internal var computedLauncherRollups: [String: ThreadLauncherCountRollup] = [:]
    /// Per-pager-instance single-shot initial auto-read tracker for saved/route-expanded groups (OPT-19).
    @ObservationIgnored internal var launchGroupAutoReadTracker = ThreadLaunchGroupAutoReadTracker()
    /// Cross-machine canonical `repositoryIdentity` catalog loaded from the host project catalog (PR #6936).
    var loadedProjectRepositoryCatalog: ThreadProjectRepositoryCatalog = .empty
    @ObservationIgnored var groupedProjectRepositoryCatalog: ThreadProjectRepositoryCatalog = .empty
    @ObservationIgnored internal var projectCatalogGeneration: UInt64 = 0
    @ObservationIgnored var navigationDepth = (presentations: 0, path: 0)
    public private(set) var terminalsLoaded = false

    public var alert: ThreadsAlert?
    public var renameTarget: ThreadSummary?
    public var renameText = ""
    public var deleteTarget: ThreadSummary?
    public var customSnoozeTarget: ThreadSummary?
    public internal(set) var undoNotice: ThreadsUndoNotice?

    /// Whether RN's collapsible `> Bots · N running` section above Priority is expanded (defaults collapsed).
    public var isBotsFoldExpanded = false
    var botsFoldHold = ThreadBotsFoldHold()
    /// Bumped when the earliest snooze ends, so the list repartitions then (RN `HomeScreen.tsx:525-540`).
    public internal(set) var clockTick: UInt64 = 0

    @ObservationIgnored private var lifecycleGeneration: UInt64 = 0
    @ObservationIgnored var terminalGeneration: UInt64 = 0
    /// Per-thread action generation: a newer action on a thread retires its undo (RN `ThreadUndo.invalidate`).
    @ObservationIgnored var actionGenerations: [String: UInt64] = [:]
    /// Global claim: only the most recently started thread action may show the undo notice (RN `claim.isCurrent`).
    @ObservationIgnored var lastActionSequence: UInt64 = 0
    /// Whether the Threads tab is currently visible; hidden retained tabs coalesce background refresh signals.
    @ObservationIgnored internal var isTabActive: Bool = true
    @ObservationIgnored internal var pendingWorkspaceRefreshOnActivate: Bool = false
    @ObservationIgnored internal var pendingLifecycleRefreshOnActivate: Bool = false
    @ObservationIgnored internal var pendingTerminalsRefreshOnActivate: Bool = false
    @ObservationIgnored internal var lastPRLoadedRowDataToken: UInt64?
    @ObservationIgnored internal var perfLayoutComputeCount: Int = 0
    @ObservationIgnored internal var perfProjectOptionsComputeCount: Int = 0
    @ObservationIgnored internal var perfLifecycleMutationCount: Int = 0
    @ObservationIgnored internal var perfListedThreadsComputeCount: Int = 0
    @ObservationIgnored internal var perfLiveLookupIndexBuildCount: Int = 0
    @ObservationIgnored internal var perfBotSessionIDsComputeCount: Int = 0
    @ObservationIgnored internal var perfBackgroundProjectionCount: Int = 0
    @ObservationIgnored internal var perfBackgroundProjectionOffMainCount: Int = 0
    @ObservationIgnored internal var cachedProjectOptions: (threads: [ThreadSummary], catalog: ThreadProjectRepositoryCatalog, options: [ThreadProjectOption])?
    @ObservationIgnored internal var cachedLayouts: [CachedLayoutEntry] = []
    @ObservationIgnored internal var cachedListedThreads: ListedThreadsCacheEntry?
    @ObservationIgnored internal var cachedLiveLookupIndex: LiveThreadsLookupIndex?
    @ObservationIgnored internal var cachedBotSessionIDs: BotSessionIDsCacheEntry?
    @ObservationIgnored internal var lastActiveRenderSnapshot: ActiveRenderSnapshot?
    internal var projectedRenderEntry: (key: ThreadsBackgroundProjectionKey, snapshot: ActiveRenderSnapshot)?
    var projectedRenderSnapshot: ActiveRenderSnapshot? { projectedRenderEntry?.snapshot }
    @ObservationIgnored internal var lastScheduledProjectionKey: ThreadsBackgroundProjectionKey?
    @ObservationIgnored internal var retainedObservedWorkspaceThreads: [ThreadSummary]?
    @ObservationIgnored internal var observedWorkspaceThreadsRevision: UInt64 = 0
    @ObservationIgnored internal var backgroundProjector = ThreadsListBackgroundProjector()
    @ObservationIgnored internal let projectionPacer = ThreadsProjectionPacer()
    @ObservationIgnored internal var backgroundProjectionTask: Task<Void, Never>?
    @ObservationIgnored internal var backgroundProjectionGeneration: UInt64 = 0
    @ObservationIgnored internal var isResumingFromInactive: Bool = false
    @ObservationIgnored internal var backReturnSettleDelayNanoseconds: UInt64 = ThreadsViewModel.defaultBackReturnSettleDelayNanoseconds
    @ObservationIgnored internal var resumeSettleTask: Task<Void, Never>?
    @ObservationIgnored internal var pendingProjectionRequestAfterSettle: ThreadsListBackgroundProjector.Request?
    @ObservationIgnored internal var pageReloadCheckTask: Task<Void, Never>?
    @ObservationIgnored internal var pageReloadCheckGeneration: UInt64 = 0
    internal var lifecycleRevision: UInt64 = 0
    @ObservationIgnored internal var lastLoadedPageRequestKey: String?

    struct LayoutCacheKey: Equatable {
        let threads: [ThreadSummary]
        /// Only layout-relevant lifecycle fields (`lifecycles` + `capabilities`); ephemeral
        /// `snoozePresets` minute rollovers must never bust `cachedLayouts`.
        let lifecycles: [String: ThreadListLifecycle]
        let capabilities: [String: ThreadListCapabilities]
        let searchQuery: String
        let machineID: String?
        let projectName: String?
        let shelves: ThreadListShelfPreferences
        let selectedThreadID: String?
        let priorityHolds: [String: Bool]
        let hidesGoatBotThreads: Bool
        let knownBotSessionThreadIDs: Set<String>
        let pageLimit: Int
        let expandedLaunchGroups: [String: Bool]
        let launchGroupLimits: [String: Int]
        let routeCollapsed: Set<String>
        let launchPages: [String: ThreadLaunchPageTarget]
        let launcherRollups: [String: ThreadLauncherCountRollup]
        let loadingLaunchGroupParentIDs: Set<String>
        let failedLaunchGroupParentIDs: Set<String>
        let projectRepositoryCatalog: ThreadProjectRepositoryCatalog
        let clockTick: UInt64
        let searchMinuteBucket: Int64?
    }

    struct CachedLayoutEntry {
        let key: LayoutCacheKey
        let lowerSnoozeBound: Date?
        let upperSnoozeBound: Date?
        let layout: ThreadListLayout
    }

    public init(
        preferences: ThreadListPreferencesStore? = nil,
        tabFilter: ThreadsTabFilterStore? = nil,
        appPreferences: SettingsPreferences? = nil,
        effects: ThreadsPlatformEffects = .system,
        now: @escaping @MainActor () -> Date = { Date() }
    ) {
        self.preferences = preferences ?? ThreadListPreferencesStore()
        self.tabFilter = tabFilter ?? .shared
        self.appPreferences = appPreferences ?? .app
        self.effects = effects
        self.now = now
        connectTerminalCloses()
    }

    // MARK: Filters

    /// The shared machine selection (lane S1b). Attached by the tab; when set it is the Threads machine filter
    /// and the list preference only mirrors it for persistence (RN home-list-options.ts:61-71,76-94).
    public var fleetUI: FleetUIStore?

    public var selectedMachineID: String? {
        if let fleetUI { return fleetUI.selectedEnvironmentId }
        return preferences.environmentId
    }
    public var selectedProjectName: String? { preferences.projectKey }
    public var showsTerminals: Bool { tabFilter.showsTerminals }

    /// RN shows the reset button when a machine is chosen, or a project while projects are shown.
    public var showsResetFilters: Bool {
        selectedMachineID != nil || (!showsTerminals && selectedProjectName != nil)
    }

    public func selectProject(_ project: String?) {
        preferences.projectKey = project
    }

    public func selectMachine(_ machineID: String?) {
        fleetUI?.recordPick(machineID, from: .threads)
        preferences.environmentId = machineID
    }

    public func resetFilters() {
        selectMachine(nil)
        if !showsTerminals { selectProject(nil) }
        if !launchGroupLimits.isEmpty {
            launchGroupLimits.removeAll()
        }
    }

    public func toggleTerminals() {
        tabFilter.selection = showsTerminals ? .all : .terminals
    }

    /// RN shows the chip on the phone and hides it while searching unless selected (`HomeScreen.tsx:248-256`). Its rows
    /// open ThreadTerminal, so the entry point waits until a screen draws that route.
    public func showsTerminalsChip(terminalRouteAvailable: Bool) -> Bool {
        terminalRouteAvailable && (!isSearchPresented || showsTerminals)
    }

    public func showsTerminalsRoster(terminalRouteAvailable: Bool) -> Bool {
        terminalRouteAvailable && showsTerminals
    }

    public enum ComposeTarget: Sendable, Equatable { case newThread, newTerminal }

    /// What the dock's composer pill opens on this tab: New terminal while the roster shows and a terminal launcher
    /// exists (RN `terminalComposer`, `WorkspaceMuseDock.tsx:149-168`, `WorkspaceRootScreen.tsx:271-274`), else
    /// New thread. The launcher is `WorkspaceViewModel.newTerminalAction`, set by the terminal launcher lane.
    public func composeTarget(terminalRouteAvailable: Bool, newTerminalAvailable: Bool) -> ComposeTarget {
        newTerminalAvailable && showsTerminalsRoster(terminalRouteAvailable: terminalRouteAvailable)
            ? .newTerminal : .newThread
    }

    /// Distinct projects of the listed threads, most recent first (RN `homeProjectFilterOptions`), unified across
    /// machines by canonical `repositoryIdentity` (PR #6936), with bare-repo suffixes stripped and `"No project"` last.
    nonisolated static func computeProjectOptions(
        from threads: [ThreadSummary],
        catalog: ThreadProjectRepositoryCatalog = .empty
    ) -> [ThreadProjectOption] {
        catalog.projectOptions(from: threads)
    }

    public func projectOptions(from threads: [ThreadSummary]) -> [ThreadProjectOption] {
        if let cached = cachedProjectOptions,
           cached.catalog == projectRepositoryCatalog,
           cached.threads == threads {
            return cached.options
        }
        perfProjectOptionsComputeCount &+= 1
        let options = Self.computeProjectOptions(from: threads, catalog: projectRepositoryCatalog)
        cachedProjectOptions = (threads: threads, catalog: projectRepositoryCatalog, options: options)
        return options
    }

    /// RN `findHomeProjectScope` (`HomeScreen.tsx:421-426,506`) + PR #6936 unified `repositoryIdentity` migration:
    /// matches either direct `option.key` or a legacy persisted per-machine key inside `option.memberProjectKeys`.
    public func scopedProjectKey(in options: [ThreadProjectOption]) -> String? {
        ThreadProjectRepositoryCatalog.resolveScopedProjectKey(selectedProjectName, in: options)
    }

    /// The chosen project's label, or nil (All projects) for a stale key, as RN's chip reads only a listed project
    /// (`ThreadListFilters.tsx:320-322,404`); no piece of the key ever prints.
    public func selectedProjectLabel(in options: [ThreadProjectOption]) -> String? {
        guard let key = scopedProjectKey(in: options) else { return nil }
        return options.first(where: { $0.key == key })?.label
    }

    // MARK: Search (RN ThreadsTabHeader.tsx:40-118)

    public func openSearch(entryOffset: CGFloat?) {
        guard !isSearchPresented else { return }
        tabFilter.selection = .all
        searchEntryOffset = entryOffset
        isSearchPresented = true
    }

    /// Closes search and returns the offset to scroll back to.
    @discardableResult
    public func cancelSearch() -> CGFloat? {
        let anchor = searchEntryOffset
        isSearchPresented = false
        searchQuery = ""
        searchEntryOffset = nil
        return anchor
    }

    /// RN cancels search when a phone opens a thread over the list (`HomeRouteScreen.tsx:120-132`).
    public func threadWillOpen(stackedLayout: Bool) -> CGFloat? {
        guard stackedLayout, isSearchPresented, !searchQuery.isEmpty else { return nil }
        return cancelSearch()
    }

    // MARK: Layout

    public func layout(
        threads: [ThreadSummary],
        selectedThreadID: String?,
        knownBotSessionThreadIDs: Set<String> = []
    ) -> ThreadListLayout {
        _ = clockTick
        let query = isSearchPresented ? searchQuery : ""
        let resolvedProject = showsTerminals ? nil : scopedProjectKey(in: projectOptions(from: threads))
        let hidesBots = !appPreferences.document.resolvedShowGoatBotThreads
        let routeCollapsed = selectedThreadID.flatMap { routeCollapsedLaunchGroupsBySelection[$0] } ?? []
        let currentNow = now()
        let searchBucket: Int64? = query.isEmpty ? nil : Int64(currentNow.timeIntervalSince1970 / 60)
        let resolvedRollups = effectiveLauncherRollups
        let cacheKey = LayoutCacheKey(
            threads: threads,
            lifecycles: lifecycle.lifecycles,
            capabilities: lifecycle.capabilities,
            searchQuery: query,
            machineID: selectedMachineID,
            projectName: resolvedProject,
            shelves: shelves,
            selectedThreadID: selectedThreadID,
            priorityHolds: priorityHolds,
            hidesGoatBotThreads: hidesBots,
            knownBotSessionThreadIDs: knownBotSessionThreadIDs,
            pageLimit: pageLimit,
            expandedLaunchGroups: preferences.expandedLaunchGroups,
            launchGroupLimits: launchGroupLimits,
            routeCollapsed: routeCollapsed,
            launchPages: launchPages,
            launcherRollups: resolvedRollups,
            loadingLaunchGroupParentIDs: loadingLaunchGroupParentIDs,
            failedLaunchGroupParentIDs: failedLaunchGroupParentIDs,
            projectRepositoryCatalog: projectRepositoryCatalog,
            clockTick: clockTick,
            searchMinuteBucket: searchBucket
        )
        if let hit = cachedLayouts.first(where: { entry in
            guard entry.key == cacheKey else { return false }
            if let lower = entry.lowerSnoozeBound, currentNow < lower { return false }
            if let upper = entry.upperSnoozeBound, !(currentNow < upper) { return false }
            return true
        }) {
            return hit.layout
        }
        perfLayoutComputeCount &+= 1
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = lifecycle
        input.searchQuery = query
        input.machineID = selectedMachineID
        input.projectName = resolvedProject
        input.preferences = shelves
        input.selectedThreadID = selectedThreadID
        input.priorityHolds = priorityHolds
        input.hidesGoatBotThreads = hidesBots
        input.knownBotSessionThreadIDs = knownBotSessionThreadIDs
        input.pageLimit = pageLimit
        input.expandedLaunchGroups = preferences.expandedLaunchGroups
        input.launchGroupLimits = launchGroupLimits
        input.routeCollapsedLaunchGroups = routeCollapsed
        input.launchPages = launchPages
        input.launcherRollups = resolvedRollups
        input.loadingLaunchGroupParentIDs = loadingLaunchGroupParentIDs
        input.failedLaunchGroupParentIDs = failedLaunchGroupParentIDs
        input.projectRepositoryCatalog = projectRepositoryCatalog
        input.now = currentNow
        let built = ThreadListPartition.build(input)

        // Bound cache validity by adjacent snooze thresholds so snooze expiry always invalidates cleanly.
        var lowerBound: Date?
        var upperBound: Date?
        for thread in threads {
            guard let snooze = lifecycle.lifecycle(for: thread.id).snoozedUntil else { continue }
            if !(currentNow < snooze) {
                if lowerBound == nil || snooze > lowerBound! { lowerBound = snooze }
            } else {
                if upperBound == nil || snooze < upperBound! { upperBound = snooze }
            }
        }
        let entry = CachedLayoutEntry(
            key: cacheKey,
            lowerSnoozeBound: lowerBound,
            upperSnoozeBound: upperBound,
            layout: built
        )
        cachedLayouts.removeAll { $0.key.selectedThreadID == selectedThreadID }
        cachedLayouts.append(entry)
        if cachedLayouts.count > 2 {
            cachedLayouts.removeFirst(cachedLayouts.count - 2)
        }
        return built
    }

    // MARK: Launch-Group Folding (RN use-thread-list-v2-launch-groups.ts)

    public func toggleLaunchGroup(
        parentID: String,
        isExpanded: Bool,
        onRoute: Bool,
        selectedThreadID: String? = nil
    ) {
        let next = !isExpanded
        if !next {
            launchGroupLimits.removeValue(forKey: parentID)
        }
        launchGroupAutoReadTracker.noteToggle(parentID: parentID, willExpand: next, target: launchPages[parentID])
        if onRoute, let selectedThreadID {
            var set = routeCollapsedLaunchGroupsBySelection[selectedThreadID] ?? []
            if next {
                set.remove(parentID)
            } else {
                set.insert(parentID)
            }
            if set.isEmpty {
                routeCollapsedLaunchGroupsBySelection.removeValue(forKey: selectedThreadID)
            } else {
                routeCollapsedLaunchGroupsBySelection[selectedThreadID] = set
            }
        }
        preferences.setLaunchGroupExpanded(parentID, expanded: next)
    }

    public func showMoreLaunchChildren(parentID: String) {
        let current = launchGroupLimits[parentID] ?? LaunchFoldConstants.page
        launchGroupLimits[parentID] = current + LaunchFoldConstants.page
    }

    public func revealLaunchGroups(_ parentIDs: [String]) {
        preferences.revealLaunchGroups(parentIDs)
    }

    /// Clears route-collapsed launch-group overrides for previously selected threads (RN `forgetUnselectedRoutes`).
    public func noteSelectedThread(_ selectedThreadID: String?) {
        guard !routeCollapsedLaunchGroupsBySelection.isEmpty else { return }
        if let selectedThreadID {
            routeCollapsedLaunchGroupsBySelection = routeCollapsedLaunchGroupsBySelection.filter { $0.key == selectedThreadID }
        } else {
            routeCollapsedLaunchGroupsBySelection.removeAll()
        }
    }

    public func noteLiveWorkspaceSignal() {
        guard isTabActive else {
            pendingLifecycleRefreshOnActivate = true
            return
        }
        let current = now()
        if let last = lastLiveLifecycleSignalAt {
            let elapsed = current.timeIntervalSince(last)
            if elapsed < Self.liveLifecycleThrottleSeconds {
                // Coalesce onto the trailing edge instead of dropping live working/status transitions.
                guard liveLifecycleThrottleTask == nil else { return }
                let delay = max(0.05, Self.liveLifecycleThrottleSeconds - elapsed)
                liveLifecycleThrottleTask = Task { @MainActor [weak self] in
                    try? await Task.sleep(for: .seconds(delay))
                    guard let self, !Task.isCancelled else { return }
                    self.liveLifecycleThrottleTask = nil
                    guard self.isTabActive else {
                        self.pendingLifecycleRefreshOnActivate = true
                        return
                    }
                    self.lastLiveLifecycleSignalAt = self.now()
                    self.liveLifecycleToken &+= 1
                }
                return
            }
        }
        liveLifecycleThrottleTask?.cancel()
        liveLifecycleThrottleTask = nil
        lastLiveLifecycleSignalAt = current
        liveLifecycleToken &+= 1
    }

    public func noteTerminalsChanged() {
        guard isTabActive else {
            pendingTerminalsRefreshOnActivate = true
            return
        }
        terminalsRevision &+= 1
    }

    /// RN holds every row Priority shows until Clear read threads releases it (`threadListPriority.ts:187-205`),
    /// observing only once the page is no longer pending (`useThreadListV2.ts:292-296`).
    public func notePriorityRows(_ ids: [String]) {
        guard !pager.isPending else { return }
        for id in ids where priorityHolds[id] == nil {
            priorityHolds[id] = lifecycle.lifecycle(for: id).settled
        }
    }

    /// RN `selectPriorityClear` (`threadListPriority.ts:256-291`): a held row with no rank of its own is released; a
    /// Priority row with an unseen completion or a wake (rank 2) is released and marked read where this connection
    /// may operate it and the read call exists. Requests and work in progress stay. Only the rows this layout's
    /// Priority header shows are considered (`thread-list-v2-priority-header.tsx:32-47`).
    public func priorityClearPlan(threads: [ThreadSummary]) -> ThreadsPriorityClearPlan {
        let currentLayout = layout(threads: threads, selectedThreadID: nil)
        let priorityIDs = currentLayout.priorityThreadIDs
        let rowsByID = Dictionary(
            currentLayout.rows.filter { $0.depth == 0 }.map { ($0.id, $0) },
            uniquingKeysWith: { first, _ in first }
        )
        let threadsByID = Dictionary(threads.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        func effectiveUnheldRank(for id: String, thread: ThreadSummary, life: ThreadListLifecycle) -> Int? {
            let ownRank = ThreadListPartition.priorityRank(thread, lifecycle: life, settled: life.settled, heldSettled: nil)
            return liftedPriorityRank(ownRank, lift: rowsByID[id]?.lift)
        }
        var release = Set(priorityIDs.filter { id in
            guard priorityHolds[id] != nil, let thread = threadsByID[id] else { return false }
            let life = lifecycle.lifecycle(for: id)
            return effectiveUnheldRank(for: id, thread: thread, life: life) == nil
        })
        var markRead: [String] = []
        var seenMarkRead = Set<String>()
        if lifecycle.calls.contains(.markRead) {
            for id in priorityIDs {
                guard let thread = threadsByID[id] else { continue }
                let life = lifecycle.lifecycle(for: id)
                let rank = effectiveUnheldRank(for: id, thread: thread, life: life)
                guard rank == 2 else { continue }
                let ownUnread = thread.unreadCount > 0 || life.isWoke || life.isMarkedUnread
                let foldedUnseen = (currentLayout.foldedUnseenByParentID[id] ?? []).filter {
                    lifecycle.lifecycle(for: $0).canOperate
                }
                guard (ownUnread && life.canOperate) || !foldedUnseen.isEmpty else { continue }
                if ownUnread && life.canOperate && seenMarkRead.insert(id).inserted {
                    markRead.append(id)
                }
                for childID in foldedUnseen where seenMarkRead.insert(childID).inserted {
                    markRead.append(childID)
                }
                release.insert(id)
            }
        }
        return ThreadsPriorityClearPlan(releaseIDs: release.sorted(), markReadIDs: markRead)
    }

    public func canClearRead(threads: [ThreadSummary]) -> Bool {
        !priorityClearPlan(threads: threads).isEmpty
    }

    /// Clear read threads: release the plan's rows, then mark its rows read.
    public func clearReadThreads(threads: [ThreadSummary], client: any GoatCoreClientProtocol,
                                 refresh: @escaping @MainActor () async -> Void) async {
        await runPriorityRead(priorityClearPlan(threads: threads), threads: threads, client: client, refresh: refresh)
    }

    /// RN `selectPriorityMarkReadTargets` (`threadListPriority.ts:228-248`): every Priority row, whatever its rank, with an
    /// unseen completion or a wake (or folded unseen descendants) that this connection may operate; each is released
    /// and visited with the single-row read call (RN has no bulk call).
    public func priorityMarkAllPlan(threads: [ThreadSummary]) -> ThreadsPriorityClearPlan {
        guard lifecycle.calls.contains(.markRead) else { return ThreadsPriorityClearPlan(releaseIDs: [], markReadIDs: []) }
        let currentLayout = layout(threads: threads, selectedThreadID: nil)
        let threadsByID = Dictionary(threads.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var release = Set<String>()
        var markRead: [String] = []
        var seenMarkRead = Set<String>()
        for id in currentLayout.priorityThreadIDs {
            guard let thread = threadsByID[id] else { continue }
            let life = lifecycle.lifecycle(for: id)
            let ownUnread = life.canOperate && (thread.unreadCount > 0 || life.isWoke || life.isMarkedUnread)
            let foldedUnseen = (currentLayout.foldedUnseenByParentID[id] ?? []).filter {
                lifecycle.lifecycle(for: $0).canOperate
            }
            if ownUnread {
                release.insert(id)
                if seenMarkRead.insert(id).inserted { markRead.append(id) }
            }
            if !foldedUnseen.isEmpty {
                release.insert(id)
                for childID in foldedUnseen where seenMarkRead.insert(childID).inserted {
                    markRead.append(childID)
                }
            }
        }
        return ThreadsPriorityClearPlan(releaseIDs: release.sorted(), markReadIDs: markRead)
    }

    public func canMarkAllRead(threads: [ThreadSummary]) -> Bool {
        !priorityMarkAllPlan(threads: threads).isEmpty
    }

    /// Mark all as read: release the plan's rows, then mark its rows read.
    public func markAllRead(threads: [ThreadSummary], client: any GoatCoreClientProtocol,
                            refresh: @escaping @MainActor () async -> Void) async {
        await runPriorityRead(priorityMarkAllPlan(threads: threads), threads: threads, client: client, refresh: refresh)
    }

    /// RN `markPriorityRead` with the visit time RN's header picks (`thread-list-v2-priority-header.tsx:49-73`,
    /// `threadListPriority.ts:294-310`): rows leave Priority at once, each is visited at the latest wake still ahead of
    /// now among every row the header shows (else now), and a row whose visit fails comes back.
    private func runPriorityRead(_ plan: ThreadsPriorityClearPlan, threads: [ThreadSummary],
                                 client: any GoatCoreClientProtocol,
                                 refresh: @escaping @MainActor () async -> Void) async {
        let shown = layout(threads: threads, selectedThreadID: nil).priorityThreadIDs
        let released = Dictionary(uniqueKeysWithValues: plan.releaseIDs.compactMap { id in priorityHolds[id].map { (id, $0) } })
        for id in plan.releaseIDs { priorityHolds[id] = nil }
        guard !plan.markReadIDs.isEmpty, let list = ThreadListClientResolver.resolve(client) else { return }
        let start = now()
        let visitedAt = shown.compactMap { lifecycle.lifecycle(for: $0).wokeAt }.filter { $0 > start }.max()
        var anyVisited = false
        var haltedForBackpressure = false
        for id in plan.markReadIDs {
            if haltedForBackpressure {
                priorityHolds[id] = released[id] ?? lifecycle.lifecycle(for: id).settled
                continue
            }
            do {
                try await list.markThreadRead(threadID: id, visitedAt: visitedAt)
                anyVisited = true
            } catch {
                priorityHolds[id] = released[id] ?? lifecycle.lifecycle(for: id).settled
                let message = GoatCoreError.userFacingMessage(for: error, fallback: ThreadOrganizeCopy.tryAgain)
                alert = ThreadsAlert(title: GoatL10n.sourceText("Mark thread as read"), message: message)
                if GoatCoreError.isTransportBackpressure(error) {
                    haltedForBackpressure = true
                }
            }
        }
        if anyVisited {
            effects.lightImpact()
            await refresh()
        }
    }

    public func toggleShelf(_ shelf: ThreadListShelf) {
        // RN resets the pages when the Settled shelf collapses (`HomeScreen.tsx:640-645`).
        if shelf == .settled && preferences.shelves.settledShelfExpanded {
            pageLimit = ThreadListPartition.previewCount
        }
        preferences.toggle(shelf)
    }

    // MARK: Loading

    /// A removed machine takes its paged threads and its filter with it.
    public func invalidateForMachineChange(validMachineIDs: Set<String>) {
        terminalGeneration &+= 1
        // RN keeps the shared selection while its machine is unavailable (home-list-options.ts:76).
        if fleetUI == nil, let machine = selectedMachineID, !validMachineIDs.contains(machine) {
            preferences.environmentId = nil
        }
        terminalSessions.removeAll { !validMachineIDs.contains($0.environmentID) }
        linkedPullRequestLoadedAt = linkedPullRequestLoadedAt.filter { key, _ in
            guard let envID = HostScopedThreadID.environmentID(from: key) else { return true }
            return validMachineIDs.contains(envID)
        }
        pruneLaunchPageState(validMachineIDs: validMachineIDs)
    }

    public func loadLifecycle(threads: [ThreadSummary], client: any GoatCoreClientProtocol) async {
        lifecycleGeneration &+= 1
        let generation = lifecycleGeneration
        guard let listClient = ThreadListClientResolver.resolve(client) else {
            if lifecycle != .empty {
                lifecycle = .empty
                lifecycleRevision &+= 1
            }
            return
        }
        do {
            let snapshot = try await listClient.loadThreadListLifecycle(threadIDs: threads.map(\.id))
            guard generation == lifecycleGeneration else { return }
            if lifecycle != snapshot {
                lifecycle = snapshot
                lifecycleRevision &+= 1
                perfLifecycleMutationCount &+= 1
            }
        } catch {
            // Keep the last known lifecycle; a failed refresh must not turn shelves and menus back to defaults.
            guard generation == lifecycleGeneration else { return }
        }
    }

    /// The roster lists every connected machine's terminals, scoped to the chosen machine.
    public func loadTerminals(client: any GoatCoreClientProtocol) async {
        terminalGeneration &+= 1
        let generation = terminalGeneration
        do {
            let snapshot = try await client.loadTerminalSnapshot(threadID: nil)
            guard generation == terminalGeneration else { return }
            terminalSessions = Self.withProgramStates(snapshot.sessions, client: client)
        } catch {
            guard generation == terminalGeneration else { return }
            terminalSessions = []
        }
        terminalsLoaded = true
    }

    /// The earliest snooze still pending among these threads (RN `nextSnoozeWakeAt`).
    public func nextSnoozeWake(threads: [ThreadSummary]) -> Date? {
        let current = now()
        return threads.compactMap { lifecycle.lifecycle(for: $0.id).snoozedUntil }.filter { $0 > current }.min()
    }

    public func snoozeWakeReached() { clockTick &+= 1 }

    /// RN lists terminals of connected machines only, narrowed to the chosen machine (`useThreadsTabTerminals`).
    public func scopedTerminalSessions(connectedMachineIDs: Set<String>) -> [TerminalSessionItem] {
        terminalSessions.filter { session in
            connectedMachineIDs.contains(session.environmentID)
                && (selectedMachineID == nil || session.environmentID == selectedMachineID) && !terminalCloses.isClosing(session)
        }
    }

    // MARK: Undo notice

    func showUndo(_ notice: ThreadsUndoNotice, generation: UInt64, sequence: UInt64) {
        guard actionGenerations[notice.threadID, default: 0] == generation, sequence == lastActionSequence else { return }
        undoNotice = notice
        let id = notice.id
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(5))
            if self?.undoNotice?.id == id { self?.undoNotice = nil }
        }
    }

    public func dismissUndo() { undoNotice = nil }
}
