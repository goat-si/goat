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

    public var id: String { thread.id }
}

/// One entry of the Threads list (RN `ThreadListV2ListItem`, `threadListV2ListItems.ts:20-112`).
public enum ThreadListItem: Sendable, Equatable, Identifiable {
    case priorityHeader(count: Int)
    case threadsDivider
    case row(ThreadListRowModel)
    case shelfHeader(ThreadListShelf, count: Int, expanded: Bool)
    case showMore(hidden: Int, canShowLess: Bool)

    public var id: String {
        switch self {
        case .priorityHeader: return "priority-header"
        case .threadsDivider: return "threads-divider"
        case .row(let row): return "row:\(row.id)"
        case .shelfHeader(let shelf, _, _): return "shelf:\(shelf.rawValue)"
        case .showMore: return "show-more"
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
    /// Server message matches for the query (RN `threadSearch`), listed after local title matches.
    public var searchMatches: [ThreadSummary] = []
    public var machineID: String?
    public var projectName: String?
    public var preferences = ThreadListShelfPreferences()
    public var selectedThreadID: String?
    /// Rows Priority showed before, by thread id, with their settled state then (RN `ThreadPriorityHolds`).
    public var priorityHolds: [String: Bool] = [:]
    public var settledLimit: Int = ThreadListPartition.settledPageCount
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
    /// RN `hasAnyThreads` before the machine, project and search scopes (`HomeScreen.tsx:775-778`).
    public let hasAnyThreads: Bool

    public var rows: [ThreadListRowModel] {
        items.compactMap { if case .row(let row) = $0 { return row } else { return nil } }
    }
}

/// Port of RN `buildThreadListV2Items` and `buildThreadListV2ListItems` (`threadListV2.ts:432-783`,
/// `threadListV2ListItems.ts:247-395`) for the data native threads carry. Launch folds, pending tasks,
/// the bots fold and other machines' live heads have no native data and are not built.
public enum ThreadListPartition {
    /// RN `PROJECT_THREAD_PAGE_COUNT`: rows each Show more adds to the Settled shelf.
    public static let settledPageCount = 20

    /// RN `resolveThreadPriorityRank` + `holdThreadPriorityRank` (`threadListPriority.ts:164-205`):
    /// 0 approval, input or child attention; 1 working or waiting; 2 unseen completion or woke, or a held
    /// row whose settled state is unchanged.
    public static func priorityRank(
        _ thread: ThreadSummary,
        lifecycle: ThreadListLifecycle = ThreadListLifecycle(),
        settled: Bool,
        heldSettled: Bool?
    ) -> Int? {
        if thread.runState == .needsApproval || lifecycle.needsInput || lifecycle.hasChildAttention { return 0 }
        switch thread.runState {
        case .running: return 1
        case .needsApproval, .idle, .failed: break
        }
        if lifecycle.isWaiting { return 1 }
        if thread.unreadCount > 0 || lifecycle.isWoke { return 2 }
        if let heldSettled, heldSettled == settled { return 2 }
        return nil
    }

    private enum Section { case snoozed, priority(Int), settled, pinned, active, working }

    public static func build(_ input: ThreadListPartitionInput) -> ThreadListLayout {
        let query = input.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        let lifecycle = input.lifecycle
        let live = input.threads.filter { !$0.isArchived }
        let scoped = live.filter { thread in
            if let machineID = input.machineID, thread.machineID != machineID { return false }
            if let project = input.projectName, thread.projectName != project {
                // RN keeps active work and queued sends from other projects listed while not searching
                // (`threadListV2.ts:488-495`, `isActiveThreadWork` in `threadInbox.ts:70-75`).
                let life = lifecycle.lifecycle(for: thread.id)
                let activeWork = thread.runState == .running || thread.runState == .needsApproval
                    || life.needsInput || life.hasChildAttention || life.hasQueuedSend
                return query.isEmpty && activeWork
            }
            return true
        }

        func state(_ thread: ThreadSummary) -> (snoozed: Bool, settled: Bool, caps: ThreadListCapabilities) {
            let caps = lifecycle.capabilities(forMachine: thread.machineID)
            let life = lifecycle.lifecycle(for: thread.id)
            // RN `effectiveSnoozed` (`threadSettled.ts:155-163`) and `threadListV2Settled` (`threadListV2LaunchFold.ts:99-107`).
            let snoozed = caps.contains(.snooze) && !life.raisedHandWhileSnoozed
                && (life.snoozedUntil.map { $0 > input.now } ?? false)
            let settled = caps.contains(.settlement) && life.settled && !life.hasQueuedSend
            return (snoozed, settled, caps)
        }

        func section(_ thread: ThreadSummary) -> Section {
            let current = state(thread)
            if current.snoozed { return .snoozed }
            let life = lifecycle.lifecycle(for: thread.id)
            if let rank = priorityRank(thread, lifecycle: life, settled: current.settled,
                                       heldSettled: input.priorityHolds[thread.id]) {
                return .priority(rank)
            }
            if current.settled { return .settled }
            if thread.isPinned { return .pinned }
            if input.preferences.workingShelfEnabled && lifecycle.lifecycle(for: thread.id).isWorking {
                return .working
            }
            return .active
        }

        let hasAnyThreads = !live.isEmpty

        if !query.isEmpty {
            return searchLayout(scoped: scoped, query: query, input: input, section: section, hasAny: hasAnyThreads)
        }

        var priority: [(Int, ThreadSummary)] = []
        var pinned: [ThreadSummary] = []
        var active: [ThreadSummary] = []
        var working: [ThreadSummary] = []
        var snoozed: [ThreadSummary] = []
        var settled: [ThreadSummary] = []
        for thread in scoped {
            switch section(thread) {
            case .snoozed: snoozed.append(thread)
            case .priority(let rank): priority.append((rank, thread))
            case .settled: settled.append(thread)
            case .pinned: pinned.append(thread)
            case .active: active.append(thread)
            case .working: working.append(thread)
            }
        }
        let orderedPriority = priority.enumerated()
            .sorted { ($0.element.0, $0.offset) < ($1.element.0, $1.offset) }
            .map(\.element.1)
        let orderedSnoozed = snoozed.enumerated().sorted { lhs, rhs in
            let left = lifecycle.lifecycle(for: lhs.element.id).snoozedUntil ?? .distantFuture
            let right = lifecycle.lifecycle(for: rhs.element.id).snoozedUntil ?? .distantFuture
            return (left, lhs.offset) < (right, rhs.offset)
        }.map(\.element)

        let isSelected = { (thread: ThreadSummary) in thread.id == input.selectedThreadID }
        let prefs = input.preferences
        let visibleWorking = prefs.workingShelfExpanded ? working : working.filter(isSelected)
        let visibleSnoozed = prefs.snoozedShelfExpanded ? orderedSnoozed : orderedSnoozed.filter(isSelected)
        var pagedSettled = Array(settled.prefix(max(0, input.settledLimit)))
        if let selected = settled.first(where: isSelected), !pagedSettled.contains(selected) {
            pagedSettled.append(selected)
        }
        let visibleSettled = prefs.settledShelfExpanded ? pagedSettled : pagedSettled.filter(isSelected)

        func row(_ thread: ThreadSummary, variant: ThreadListRowVariant, snoozed: Bool, pinned: Bool,
                 moveIndex: Int? = nil, moveCount: Int = 0) -> ThreadListItem {
            .row(ThreadListRowModel(
                thread: thread,
                lifecycle: lifecycle.lifecycle(for: thread.id),
                variant: variant,
                snoozed: snoozed,
                pinned: pinned,
                canMoveUp: moveIndex.map { $0 > 0 } ?? false,
                canMoveDown: moveIndex.map { $0 < moveCount - 1 } ?? false
            ))
        }

        var items: [ThreadListItem] = []
        if !orderedPriority.isEmpty {
            items.append(.priorityHeader(count: orderedPriority.count))
            items += orderedPriority.map { row($0, variant: .card, snoozed: false, pinned: $0.isPinned) }
        }
        let activeRows = pinned.enumerated().map {
            row($0.element, variant: .card, snoozed: false, pinned: true, moveIndex: $0.offset, moveCount: pinned.count)
        } + active.enumerated().map {
            row($0.element, variant: .card, snoozed: false, pinned: false, moveIndex: $0.offset, moveCount: active.count)
        }
        if !orderedPriority.isEmpty && !activeRows.isEmpty {
            items.append(.threadsDivider)
        }
        items += activeRows
        if !working.isEmpty {
            items.append(.shelfHeader(.working, count: working.count, expanded: prefs.workingShelfExpanded))
            items += visibleWorking.map { row($0, variant: .card, snoozed: false, pinned: false) }
        }
        if !orderedSnoozed.isEmpty {
            items.append(.shelfHeader(.snoozed, count: orderedSnoozed.count, expanded: prefs.snoozedShelfExpanded))
            items += visibleSnoozed.map { row($0, variant: .slim, snoozed: true, pinned: false) }
        }
        let hiddenSettled = max(0, settled.count - pagedSettled.count)
        if !settled.isEmpty {
            items.append(.shelfHeader(.settled, count: settled.count, expanded: prefs.settledShelfExpanded))
            items += visibleSettled.map { row($0, variant: .slim, snoozed: false, pinned: false) }
            let canShowLess = input.settledLimit > settledPageCount
            if prefs.settledShelfExpanded && (hiddenSettled > 0 || canShowLess) {
                items.append(.showMore(hidden: hiddenSettled, canShowLess: canShowLess))
            }
        }
        return ThreadListLayout(
            items: items,
            priorityThreadIDs: orderedPriority.map(\.id),
            workingCount: working.count,
            snoozedCount: orderedSnoozed.count,
            settledCount: settled.count,
            hiddenSettledCount: hiddenSettled,
            hasAnyThreads: hasAnyThreads
        )
    }

    /// Searching lists every match flat, each row keeping its shelf's look (`threadListV2.ts:567-610`).
    private static func searchLayout(
        scoped: [ThreadSummary],
        query: String,
        input: ThreadListPartitionInput,
        section: (ThreadSummary) -> Section,
        hasAny: Bool
    ) -> ThreadListLayout {
        // RN ranks listed threads with the command palette's scoring, typos included (`threadListV2.ts:501-530`).
        let local = ThreadsSearchRanking.rank(scoped, query: query, now: input.now)
        // Server message matches join after the ranked rows, loaded or not, within the same scope.
        let inScope = { (thread: ThreadSummary) -> Bool in
            !thread.isArchived
                && (input.machineID == nil || thread.machineID == input.machineID)
                && (input.projectName == nil || thread.projectName == input.projectName)
        }
        var seen = Set(local.map(\.id))
        var results = local
        for match in input.searchMatches where inScope(match) && seen.insert(match.id).inserted {
            results.append(scoped.first { $0.id == match.id } ?? match)
        }
        let items: [ThreadListItem] = results.map { thread in
            let kind = section(thread)
            let slim: Bool
            let snoozed: Bool
            var pinned = thread.isPinned
            switch kind {
            case .snoozed: slim = true; snoozed = true; pinned = false
            case .settled: slim = true; snoozed = false; pinned = false
            default: slim = false; snoozed = false
            }
            return .row(ThreadListRowModel(
                thread: thread,
                lifecycle: input.lifecycle.lifecycle(for: thread.id),
                variant: slim ? .slim : .card,
                snoozed: snoozed,
                pinned: pinned,
                canMoveUp: false,
                canMoveDown: false
            ))
        }
        return ThreadListLayout(
            items: items,
            priorityThreadIDs: [],
            workingCount: 0,
            snoozedCount: 0,
            settledCount: 0,
            hiddenSettledCount: 0,
            hasAnyThreads: hasAny
        )
    }
}
