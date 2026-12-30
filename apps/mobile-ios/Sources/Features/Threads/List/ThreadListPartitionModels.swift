import Foundation

/// What orders the threads of the main list (web `SidebarOrganizePanel.tsx` `THREAD_SORT_OPTIONS`, under web's names).
public enum ThreadListSort: String, Codable, CaseIterable, Sendable, Identifiable {
    case lastActivity = "updated_at", created = "created_at"

    public var id: String { rawValue }

    /// An order that a later version saved reads as the default one, and leaves the other saved choices alone.
    public init(from decoder: any Decoder) throws {
        self = ThreadListSort(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .lastActivity
    }
}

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
    /// Always 0 in the list, whose threads under a coordinator open in a sheet.
    public let depth: Int
    /// Most urgent state lifted from folded descendants under this row (RN `LaunchLift`).
    public let lift: LaunchLift?
    /// True when the line of a group follows this row.
    public let hasLaunchGroup: Bool
    /// 0 needs the person, 1 works, 2 has news or is held. Nil outside Priority.
    var priorityRank: Int?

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

/// The line under a coordinator that says how many threads it started. A tap opens them in a sheet.
public struct ThreadListLaunchGroupModel: Sendable, Equatable, Identifiable {
    public let thread: ThreadSummary
    public let counts: LaunchedGroupCounts

    public var parentID: String { thread.id }
    public var machineID: String { thread.machineID }
    public var id: String { thread.id }

    public init(thread: ThreadSummary, counts: LaunchedGroupCounts) {
        self.thread = thread
        self.counts = counts
    }
}

/// One entry of the Threads list (RN `ThreadListV2ListItem`, `threadListV2ListItems.ts:20-112`).
public enum ThreadListItem: Sendable, Equatable, Identifiable {
    /// Heads the pinned threads at the top of the list, above Priority (web `ThreadSidebarProjectsView.tsx`).
    case pinnedHeader(count: Int)
    case priorityHeader(count: Int)
    case threadsDivider
    case row(ThreadListRowModel)
    case launchGroup(ThreadListLaunchGroupModel)
    case shelfHeader(ThreadListShelf, count: Int, expanded: Bool)
    case projectHeader(ThreadProjectHeaderModel)
    case projectMore(ThreadProjectMoreModel)

    public var id: String {
        switch self {
        case .pinnedHeader: return "pinned-header"
        case .priorityHeader: return "priority-header"
        case .threadsDivider: return "threads-divider"
        case .row(let row): return "row:\(row.id)"
        case .launchGroup(let group): return "launch-group:\(group.parentID)"
        case .shelfHeader(let shelf, _, _): return "shelf:\(shelf.rawValue)"
        case .projectHeader(let header): return "project:\(header.key)"
        case .projectMore(let more): return "project-more:\(more.key)"
        }
    }
}

/// RN mobile preferences read by `useThreadListV2ShelfPreferences` (defaults from that hook).
public struct ThreadListShelfPreferences: Sendable, Equatable, Codable {
    public var workingShelfEnabled: Bool = true
    public var workingShelfExpanded: Bool = false
    public var snoozedShelfExpanded: Bool = false
    public var settledShelfExpanded: Bool = false
    /// Orders Settled.
    public var sort = ThreadListSort.lastActivity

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
    /// Host `launch_pages/2` (`crossMachineLaunchChildren`) / `launch_pages/1` per-launcher metadata.
    public var launchPages: [String: ThreadLaunchPageTarget] = [:]
    /// Materialized per-launcher non-archived child counts (`shell_launcher_counts` / live cache rollup).
    public var launcherRollups: [String: ThreadLauncherCountRollup] = [:]
    /// Cross-machine canonical `repositoryIdentity` catalog for unified project grouping (PR #6936).
    public var projectRepositoryCatalog: ThreadProjectRepositoryCatalog = .empty
    /// Which threads stand behind an external job.
    var jobRows = JobThreadRows()
    /// Lists the threads by project. Nil for the view with Priority and the Threads shelf.
    var projectView: ThreadProjectView?
    /// Bot threads that the Bots fold still shows after their run. They have no row of their own until it lets them go.
    var heldBotThreadIDs: Set<String> = []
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
    /// Folded unseen descendant thread IDs grouped under each parent row ID (for Priority mark-read/clear parity).
    public let foldedUnseenByParentID: [String: [String]]
    /// Priority with the rows behind Show more. Mark all as read and Clear read threads cover these too.
    var everyPriorityThreadID: [String] = []
    /// Whether each of those rows is settled, which holds it next time. Nil when the list shows no Priority, as in a search.
    var settledByPriorityID: [String: Bool]?
    /// What Mark all as read and Clear read threads do.
    var markAllReadPlan = ThreadsPriorityClearPlan(releaseIDs: [], markReadIDs: [])
    var clearReadPlan = ThreadsPriorityClearPlan(releaseIDs: [], markReadIDs: [])
    /// The core failed on these threads. The rows are the last good ones, or none.
    var hasFailed = false
    /// Active bot coding threads shown in RN's collapsible `> Bots · N running` row above Priority, without those only held there.
    public let runningBotThreads: [ThreadSummary]
    /// Nil when the threads are not listed by project.
    var projects: ThreadProjectsState?
    public init(
        items: [ThreadListItem],
        priorityThreadIDs: [String] = [],
        workingCount: Int = 0,
        snoozedCount: Int = 0,
        settledCount: Int = 0,
        hiddenSettledCount: Int = 0,
        hiddenIdleCount: Int = 0,
        idleCount: Int = 0,
        hasAnyThreads: Bool,
        foldedUnseenByParentID: [String: [String]] = [:],
        runningBotThreads: [ThreadSummary] = []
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
        self.foldedUnseenByParentID = foldedUnseenByParentID
        self.runningBotThreads = runningBotThreads
    }

    public var rows: [ThreadListRowModel] {
        items.compactMap { if case .row(let row) = $0 { return row } else { return nil } }
    }
}
