import Foundation

public enum ThreadListRowVariant: Sendable, Equatable {
    /// Priority, pinned, active and working rows.
    case card
    /// Snoozed and settled rows.
    case slim
}

public struct ThreadListRowModel: Sendable, Equatable, Identifiable {
    public let thread: ThreadSummary
    public let lifecycle: ThreadListLifecycle
    public let variant: ThreadListRowVariant
    public let snoozed: Bool
    public let pinned: Bool
    public let canMoveUp: Bool
    public let canMoveDown: Bool
    /// Nesting depth under a parent/launcher row (`0` for top-level roots, `1+` for expanded folded children).
    public let depth: Int
    /// Most urgent state lifted from folded descendants under this row (RN `LaunchLift`).
    public let lift: LaunchLift?
    /// True when a `.launchGroup` disclosure row immediately follows this row.
    public let hasLaunchGroup: Bool

    public var id: String { thread.id }

    public init(
        thread: ThreadSummary,
        lifecycle: ThreadListLifecycle,
        variant: ThreadListRowVariant,
        snoozed: Bool,
        pinned: Bool,
        canMoveUp: Bool,
        canMoveDown: Bool,
        depth: Int = 0,
        lift: LaunchLift? = nil,
        hasLaunchGroup: Bool = false
    ) {
        self.thread = thread
        self.lifecycle = lifecycle
        self.variant = variant
        self.snoozed = snoozed
        self.pinned = pinned
        self.canMoveUp = canMoveUp
        self.canMoveDown = canMoveDown
        self.depth = depth
        self.lift = lift
        self.hasLaunchGroup = hasLaunchGroup
    }
}

/// Subtle status row shown under an expanded launch group when children are still fetching/syncing
/// from the host or a fetch failed and can be retried (never leaving an empty void under `v N threads`).
public enum ThreadListLaunchStatusState: Sendable, Equatable, Hashable {
    case loading
    case syncing
    case failed
}

/// One collapsible parent-child / launch-group disclosure entry under a launcher row
/// (RN `ThreadListV2LaunchGroupEntry`, `threadListV2LaunchFold.ts:224-234`).
public struct ThreadListLaunchGroupModel: Sendable, Equatable, Identifiable {
    public let parentID: String
    public let machineID: String
    public let depth: Int
    public let summary: LaunchGroupSummary
    public let expanded: Bool
    public let loadedCount: Int
    public let unsentCount: Int
    public let onRoute: Bool
    public let isLoading: Bool
    public let isFailed: Bool

    public var id: String { parentID }

    public init(
        parentID: String,
        machineID: String = "",
        depth: Int,
        summary: LaunchGroupSummary,
        expanded: Bool,
        loadedCount: Int,
        unsentCount: Int = 0,
        onRoute: Bool = false,
        isLoading: Bool = false,
        isFailed: Bool = false
    ) {
        self.parentID = parentID
        self.machineID = machineID
        self.depth = depth
        self.summary = summary
        self.expanded = expanded
        self.loadedCount = loadedCount
        self.unsentCount = max(0, unsentCount)
        self.onRoute = onRoute
        self.isLoading = isLoading
        self.isFailed = isFailed
    }
}

/// One entry of the Threads list (RN `ThreadListV2ListItem`, `threadListV2ListItems.ts:20-112`).
public enum ThreadListItem: Sendable, Equatable, Identifiable {
    case priorityHeader(count: Int)
    case threadsDivider
    case row(ThreadListRowModel)
    case launchGroup(ThreadListLaunchGroupModel)
    case launchMore(parentID: String, depth: Int, hidden: Int)
    case launchStatus(parentID: String, machineID: String, depth: Int, state: ThreadListLaunchStatusState)
    case shelfHeader(ThreadListShelf, count: Int, expanded: Bool)

    public var id: String {
        switch self {
        case .priorityHeader: return "priority-header"
        case .threadsDivider: return "threads-divider"
        case .row(let row): return "row:\(row.id)"
        case .launchGroup(let group): return "launch-group:\(group.parentID)"
        case .launchMore(let parentID, _, _): return "launch-more:\(parentID)"
        case .launchStatus(let parentID, _, _, _): return "launch-status:\(parentID)"
        case .shelfHeader(let shelf, _, _): return "shelf:\(shelf.rawValue)"
        }
    }
}

/// RN mobile preferences read by `useThreadListV2ShelfPreferences` (defaults from that hook).
public struct ThreadListShelfPreferences: Sendable, Equatable, Codable {
    public var workingShelfEnabled: Bool = true
    public var workingShelfExpanded: Bool = false
    public var snoozedShelfExpanded: Bool = false
    public var settledShelfExpanded: Bool = false

    public init(
        workingShelfEnabled: Bool = true,
        workingShelfExpanded: Bool = false,
        snoozedShelfExpanded: Bool = false,
        settledShelfExpanded: Bool = false
    ) {
        self.workingShelfEnabled = workingShelfEnabled
        self.workingShelfExpanded = workingShelfExpanded
        self.snoozedShelfExpanded = snoozedShelfExpanded
        self.settledShelfExpanded = settledShelfExpanded
    }
}

public struct ThreadListPartitionInput: Sendable {
    public var threads: [ThreadSummary]
    public var lifecycle: ThreadListLifecycleSnapshot = .empty
    public var searchQuery: String = ""
    public var machineID: String?
    public var projectName: String?
    public var preferences = ThreadListShelfPreferences()
    public var selectedThreadID: String?
    /// Rows Priority showed before, by thread id, with their settled state then (RN `ThreadPriorityHolds`).
    public var priorityHolds: [String: Bool] = [:]
    /// RN `hiddenGoatBotThreadKeys`: leave GOAT Bot's threads out while not searching (Show GOAT Bot threads off).
    public var hidesGoatBotThreads = false
    /// Known bot session thread IDs from the live bot roster (`BotRosterItem.activeThreadID`).
    public var knownBotSessionThreadIDs: Set<String> = []
    /// RN `limit`: ordinary rows page 1 lists, plus 20 per Show more (`usePagedThreadList.ts:84-90`).
    public var pageLimit: Int = ThreadListPartition.previewCount
    /// Persisted expanded launch groups keyed by parent thread ID (`threadListLaunchGroupsExpanded`).
    public var expandedLaunchGroups: [String: Bool] = [:]
    /// Session pagination limits per expanded launch group (absent defaults to `LaunchFoldConstants.page`).
    public var launchGroupLimits: [String: Int] = [:]
    /// Ancestor groups above the currently selected folded child that the user explicitly collapsed.
    public var routeCollapsedLaunchGroups: Set<String> = []
    /// Host `launch_pages/2` (`crossMachineLaunchChildren`) / `launch_pages/1` per-launcher metadata.
    public var launchPages: [String: ThreadLaunchPageTarget] = [:]
    /// Materialized per-launcher non-archived child counts (`shell_launcher_counts` / live cache rollup).
    public var launcherRollups: [String: ThreadLauncherCountRollup] = [:]
    /// Launch-group parent IDs currently fetching unloaded children from the host/peer.
    public var loadingLaunchGroupParentIDs: Set<String> = []
    /// Launch-group parent IDs whose latest child fetch failed and offers retry.
    public var failedLaunchGroupParentIDs: Set<String> = []
    /// Cross-machine canonical `repositoryIdentity` catalog for unified project grouping (PR #6936).
    public var projectRepositoryCatalog: ThreadProjectRepositoryCatalog = .empty
    public var now: Date = Date()

    public init(threads: [ThreadSummary]) {
        self.threads = threads
    }
}

public struct ThreadListLayout: Sendable, Equatable {
    public let items: [ThreadListItem]
    /// Priority's rows in order; empty while searching.
    public let priorityThreadIDs: [String]
    public let workingCount: Int
    public let snoozedCount: Int
    public let settledCount: Int
    public let hiddenSettledCount: Int
    /// RN `projectThreadWindow`: idle rows hidden past the window, and all idle candidates.
    public let hiddenIdleCount: Int
    public let idleCount: Int
    /// RN `hasAnyThreads` before the machine, project and search scopes (`HomeScreen.tsx:775-778`).
    public let hasAnyThreads: Bool
    /// Ancestor launch-group IDs on the selected folded child's path (nearest first).
    public let launchRouteAncestorIDs: [String]
    /// Ancestor launch-group IDs opened automatically for the selected child that should be persisted.
    public let launchRevealParentIDs: [String]
    /// Folded unseen descendant thread IDs grouped under each parent row ID (for Priority mark-read/clear parity).
    public let foldedUnseenByParentID: [String: [String]]
    /// Active bot coding threads shown in RN's collapsible `> Bots · N running` row above Priority.
    public let runningBotThreads: [ThreadSummary]
    /// Count of all unfolded children per launcher (pinned + detached + escaped; used for SQLite/host rollups).
    public let unfoldedCountsByParentID: [String: Int]
    /// Count of escaped foldable children per launcher (excluding pinned/detached; used for computed rollups).
    public let unfoldedEscapedCountsByParentID: [String: Int]

    public init(
        items: [ThreadListItem],
        priorityThreadIDs: [String],
        workingCount: Int,
        snoozedCount: Int,
        settledCount: Int,
        hiddenSettledCount: Int,
        hiddenIdleCount: Int,
        idleCount: Int,
        hasAnyThreads: Bool,
        launchRouteAncestorIDs: [String],
        launchRevealParentIDs: [String],
        foldedUnseenByParentID: [String: [String]],
        runningBotThreads: [ThreadSummary] = [],
        unfoldedCountsByParentID: [String: Int] = [:],
        unfoldedEscapedCountsByParentID: [String: Int] = [:]
    ) {
        self.items = items
        self.priorityThreadIDs = priorityThreadIDs
        self.workingCount = workingCount
        self.snoozedCount = snoozedCount
        self.settledCount = settledCount
        self.hiddenSettledCount = hiddenSettledCount
        self.hiddenIdleCount = hiddenIdleCount
        self.idleCount = idleCount
        self.hasAnyThreads = hasAnyThreads
        self.launchRouteAncestorIDs = launchRouteAncestorIDs
        self.launchRevealParentIDs = launchRevealParentIDs
        self.foldedUnseenByParentID = foldedUnseenByParentID
        self.runningBotThreads = runningBotThreads
        self.unfoldedCountsByParentID = unfoldedCountsByParentID
        self.unfoldedEscapedCountsByParentID = unfoldedEscapedCountsByParentID
    }

    public var rows: [ThreadListRowModel] {
        items.compactMap { if case .row(let row) = $0 { return row } else { return nil } }
    }
}
