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

/// One collapsible parent-child / launch-group disclosure entry under a launcher row
/// (RN `ThreadListV2LaunchGroupEntry`, `threadListV2LaunchFold.ts:224-234`).
public struct ThreadListLaunchGroupModel: Sendable, Equatable, Identifiable {
    public let parentID: String
    public let depth: Int
    public let summary: LaunchGroupSummary
    public let expanded: Bool
    public let loadedCount: Int
    public let onRoute: Bool

    public var id: String { parentID }

    public init(
        parentID: String,
        depth: Int,
        summary: LaunchGroupSummary,
        expanded: Bool,
        loadedCount: Int,
        onRoute: Bool = false
    ) {
        self.parentID = parentID
        self.depth = depth
        self.summary = summary
        self.expanded = expanded
        self.loadedCount = loadedCount
        self.onRoute = onRoute
    }
}

/// One entry of the Threads list (RN `ThreadListV2ListItem`, `threadListV2ListItems.ts:20-112`).
public enum ThreadListItem: Sendable, Equatable, Identifiable {
    case priorityHeader(count: Int)
    case threadsDivider
    case row(ThreadListRowModel)
    case launchGroup(ThreadListLaunchGroupModel)
    case launchMore(parentID: String, depth: Int, hidden: Int)
    case shelfHeader(ThreadListShelf, count: Int, expanded: Bool)

    public var id: String {
        switch self {
        case .priorityHeader: return "priority-header"
        case .threadsDivider: return "threads-divider"
        case .row(let row): return "row:\(row.id)"
        case .launchGroup(let group): return "launch-group:\(group.parentID)"
        case .launchMore(let parentID, _, _): return "launch-more:\(parentID)"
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
    /// RN `limit`: ordinary rows page 1 lists, plus 20 per Show more (`usePagedThreadList.ts:84-90`).
    public var pageLimit: Int = ThreadListPartition.previewCount
    /// Persisted expanded launch groups keyed by parent thread ID (`threadListLaunchGroupsExpanded`).
    public var expandedLaunchGroups: [String: Bool] = [:]
    /// Session pagination limits per expanded launch group (absent defaults to `LaunchFoldConstants.page`).
    public var launchGroupLimits: [String: Int] = [:]
    /// Ancestor groups above the currently selected folded child that the user explicitly collapsed.
    public var routeCollapsedLaunchGroups: Set<String> = []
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

    public var rows: [ThreadListRowModel] {
        items.compactMap { if case .row(let row) = $0 { return row } else { return nil } }
    }
}

/// Port of RN `buildThreadListV2Items`, `buildThreadListV2ListItems`, and `foldThreadListV2`
/// (`threadListV2.ts:432-855`, `threadListV2LaunchFold.ts`, `launchFold.ts`) with O(N) single-pass
/// parent-child launch-group folding and host `children` count rollup.
public enum ThreadListPartition {
    /// RN `THREAD_LIST_V2_SETTLED_INITIAL_COUNT`: ordinary rows on page 1.
    public static let previewCount = 10
    /// RN `PROJECT_THREAD_PAGE_COUNT`: ordinary rows each Show more adds.
    public static let pageCount = 20

    /// RN `resolveThreadPriorityRank` + `holdThreadPriorityRank` (`threadListPriority.ts:164-205`):
    /// 0 approval, input or child attention; 1 working or waiting; 2 unseen completion or woke, or a held
    /// row whose settled state is unchanged.
    public static func priorityRank(
        _ thread: ThreadSummary,
        lifecycle: ThreadListLifecycle = ThreadListLifecycle(),
        settled: Bool,
        heldSettled: Bool?
    ) -> Int? {
        // RN ranks only Approval and Input as asking the person; a guest Request is not ranked
        // (`threadListPriority.ts:170-176`).
        switch thread.status {
        case .approval, .input: return 0
        default: break
        }
        if lifecycle.needsInput || lifecycle.hasChildAttention { return 0 }
        // A waiting runtime lifts only a thread the host calls ready; RN resolves Request before Waiting
        // (`threadListPriority.ts:36-59`).
        if thread.status == .working || thread.status == .waiting || (lifecycle.isWaiting && thread.status == .ready) {
            return 1
        }
        if thread.unreadCount > 0 || lifecycle.isWoke { return 2 }
        if let heldSettled, heldSettled == settled { return 2 }
        return nil
    }

    private enum Section { case snoozed, priority(Int), settled, pinned, active, working }

    private struct FoldResult {
        let roots: [ThreadSummary]
        let childrenByParentID: [String: [ThreadSummary]]
        let parentByChildID: [String: String]
        let liftByID: [String: LaunchLift]
        let stateByID: [String: LaunchChildState]
        let unseenChildIDs: Set<String>
    }

    public static func build(_ input: ThreadListPartitionInput) -> ThreadListLayout {
        let query = input.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        let lifecycle = input.lifecycle
        // RN drops the hidden GOAT Bot threads only while not searching (`threadListV2.ts:490-495`)
        // and always excludes archived threads and side chats.
        let hidesBots = input.hidesGoatBotThreads && query.isEmpty
        let live = input.threads.filter {
            !$0.isArchived
                && $0.sideChatOfThreadID == nil
                && !(hidesBots && ThreadGoatBotVisibility.isGoatBotThread(id: $0.id))
        }
        let scoped = live.filter { thread in
            if let machineID = input.machineID, thread.machineID != machineID { return false }
            if let project = input.projectName {
                let matchesProject = project == ThreadProjectOption.noProjectKey
                    ? thread.isScratchProject
                    : thread.projectKey == project
                if !matchesProject {
                    // RN keeps active work and queued sends from other projects listed while not searching
                    // (`threadListV2.ts:488-495`, `isActiveThreadWork` in `threadInbox.ts:70-75`).
                    let life = lifecycle.lifecycle(for: thread.id)
                    let activeWork = [.approval, .input, .working, .waiting].contains(thread.status)
                        || (life.isWaiting && thread.status == .ready)
                        || life.needsInput || life.hasChildAttention || life.hasQueuedSend
                    return query.isEmpty && activeWork
                }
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

        func section(_ thread: ThreadSummary, lift: LaunchLift? = nil) -> Section {
            let current = state(thread)
            if current.snoozed { return .snoozed }
            let life = lifecycle.lifecycle(for: thread.id)
            let ownRank = priorityRank(thread, lifecycle: life, settled: current.settled,
                                       heldSettled: input.priorityHolds[thread.id])
            if let rank = liftedPriorityRank(ownRank, lift: lift) {
                return .priority(rank)
            }
            if current.settled { return .settled }
            if thread.isPinned { return .pinned }
            if input.preferences.workingShelfEnabled && life.isWorking {
                return .working
            }
            return .active
        }

        let hasAnyThreads = !live.isEmpty

        if !query.isEmpty {
            return searchLayout(scoped: scoped, query: query, input: input, section: { section($0, lift: nil) }, hasAny: hasAnyThreads)
        }

        // Cross-machine / cross-project launch join (RN `threadListV2.ts:570-615`):
        // if a parent is in scope, pull in its foldable descendants from `live` via O(N) BFS so
        // child counts and expanded children stay complete across machines/folders.
        let (listed, launchedJoins) = joinFoldableDescendants(
            scoped: scoped,
            allLive: live,
            hasScopeFilter: input.machineID != nil || input.projectName != nil
        )
        let fold = foldChildren(listed: listed, state: state, lifecycle: lifecycle)
        let roots = launchedJoins.isEmpty
            ? fold.roots
            : fold.roots.filter { !launchedJoins.contains($0.id) }

        var priority: [(Int, ThreadSummary)] = []
        var pinned: [ThreadSummary] = []
        var active: [ThreadSummary] = []
        var working: [ThreadSummary] = []
        var snoozed: [ThreadSummary] = []
        var settled: [ThreadSummary] = []
        for thread in roots {
            switch section(thread, lift: fold.liftByID[thread.id]) {
            case .snoozed: snoozed.append(thread)
            case .priority(let rank): priority.append((rank, thread))
            case .settled: settled.append(thread)
            case .pinned: pinned.append(thread)
            case .active: active.append(thread)
            case .working: working.append(thread)
            }
        }
        // RN `sortByRankThenPrompt` (`packages/goat2-client/src/shared/threadSort.ts:49-61`,
        // `apps/mobile/src/features/threads/threadListV2.ts:843-847`):
        // lowest rank first (0 requests -> 1 working/waiting -> 2 unread/woke/held), then newest
        // user prompt (`lastPromptAt ?? updatedAt`) descending — NEVER pinned-first or `updatedAt` churn —
        // then deterministic key ascending (preserving input offset when neither thread has a timestamp).
        let orderedPriority = priority.enumerated()
            .sorted { lhs, rhs in
                if lhs.element.0 != rhs.element.0 {
                    return lhs.element.0 < rhs.element.0
                }
                let lhsAt = lhs.element.1.lastPromptAt ?? lhs.element.1.updatedAt
                let rhsAt = rhs.element.1.lastPromptAt ?? rhs.element.1.updatedAt
                if lhsAt != nil || rhsAt != nil {
                    let lSec = lhsAt?.timeIntervalSince1970 ?? 0
                    let rSec = rhsAt?.timeIntervalSince1970 ?? 0
                    if lSec != rSec { return lSec > rSec }
                    let lKey = "\(lhs.element.1.machineID):\(HostScopedThreadID.rawThreadID(from: lhs.element.1.id))"
                    let rKey = "\(rhs.element.1.machineID):\(HostScopedThreadID.rawThreadID(from: rhs.element.1.id))"
                    if lKey != rKey { return lKey.localizedCompare(rKey) == .orderedAscending }
                }
                return lhs.offset < rhs.offset
            }
            .map(\.element.1)
        let orderedSnoozed = snoozed.enumerated().sorted { lhs, rhs in
            let left = lifecycle.lifecycle(for: lhs.element.id).snoozedUntil ?? .distantFuture
            let right = lifecycle.lifecycle(for: rhs.element.id).snoozedUntil ?? .distantFuture
            return (left, lhs.offset) < (right, rhs.offset)
        }.map(\.element)

        // A selected folded child keeps its outermost root visible in shelves & paging windows.
        let routeAncestors = ancestorIDs(of: input.selectedThreadID, parentByChildID: fold.parentByChildID)
        let routeAncestorSet = Set(routeAncestors)
        let routeKeySet: Set<String> = if let sel = input.selectedThreadID {
            routeAncestorSet.union([sel])
        } else {
            routeAncestorSet
        }
        let selectedRootID = routeAncestors.last ?? input.selectedThreadID
        let isSelectedRoot = { (thread: ThreadSummary) in thread.id == selectedRootID }

        let prefs = input.preferences
        let window = Self.window(
            unread: priority.filter { $0.0 == 2 }.map(\.1), active: active, settled: settled,
            expanded: prefs.settledShelfExpanded, limit: input.pageLimit, order: roots,
            isSelected: isSelectedRoot, isOrdinary: { thread in
                let life = lifecycle.lifecycle(for: thread.id)
                let lift = fold.liftByID[thread.id]
                let activeWork = [.approval, .input, .working, .waiting].contains(thread.status)
                    || life.needsInput || life.hasChildAttention
                    || lift == .approval || lift == .input || lift == .working
                return !thread.isPinned && !activeWork && !life.hasQueuedSend
            })
        let visibleWorking = prefs.workingShelfExpanded ? working : working.filter(isSelectedRoot)
        let visibleSnoozed = prefs.snoozedShelfExpanded ? orderedSnoozed : orderedSnoozed.filter(isSelectedRoot)
        let pagedSettled = settled.filter { !window.hidden.contains($0.id) }
        let visibleSettled = prefs.settledShelfExpanded ? pagedSettled : pagedSettled.filter(isSelectedRoot)
        let windowActive = active.filter { !window.hidden.contains($0.id) }
        let windowPriority = orderedPriority.filter { !window.hidden.contains($0.id) }

        func isGroupExpanded(_ parentID: String) -> Bool {
            if routeAncestorSet.contains(parentID) {
                return !input.routeCollapsedLaunchGroups.contains(parentID)
            }
            return input.expandedLaunchGroups[parentID] == true
        }

        let revealParentIDs = routeAncestors.filter {
            !input.routeCollapsedLaunchGroups.contains($0) && input.expandedLaunchGroups[$0] != true
        }

        func appendRowWithChildren(
            _ thread: ThreadSummary,
            variant: ThreadListRowVariant,
            snoozed: Bool,
            pinned: Bool,
            depth: Int,
            moveIndex: Int? = nil,
            moveCount: Int = 0,
            into items: inout [ThreadListItem]
        ) {
            let children = fold.childrenByParentID[thread.id] ?? []
            let loadedStates = children.map { fold.stateByID[$0.id] ?? .finished }
            let summary = summarizeLaunchGroup(loadedStates, hostCounts: thread.childCounts)
            // C-Gate P1-1: Host `children.total` includes archived subagents (card.rs:290-314).
            // Never fabricate an empty phantom fold row solely from archived-only counts.
            let hasActiveHostChildren = thread.childCounts.running > 0 || thread.childCounts.needsYou > 0
            let hasGroup = !children.isEmpty || hasActiveHostChildren
            items.append(.row(ThreadListRowModel(
                thread: thread,
                lifecycle: lifecycle.lifecycle(for: thread.id),
                variant: variant,
                snoozed: snoozed,
                pinned: pinned,
                canMoveUp: depth == 0 ? (moveIndex.map { $0 > 0 } ?? false) : false,
                canMoveDown: depth == 0 ? (moveIndex.map { $0 < moveCount - 1 } ?? false) : false,
                depth: depth,
                lift: fold.liftByID[thread.id],
                hasLaunchGroup: hasGroup
            )))
            guard hasGroup else { return }

            let expanded = isGroupExpanded(thread.id)
            items.append(.launchGroup(ThreadListLaunchGroupModel(
                parentID: thread.id,
                depth: depth,
                summary: summary,
                expanded: expanded,
                loadedCount: children.count,
                onRoute: routeAncestorSet.contains(thread.id)
            )))
            guard expanded, !children.isEmpty else { return }

            let limit = input.launchGroupLimits[thread.id] ?? LaunchFoldConstants.page
            let routeIndex = routeKeySet.isEmpty ? nil : children.firstIndex(where: { routeKeySet.contains($0.id) })
            // Pass `unsent: 0` until host `launch_pages` pagination is wired so `+N more` is only
            // shown when more loaded children can actually be revealed by `showMoreLaunchChildren`.
            let groupLayout = layoutLaunchGroup(
                children,
                expanded: true,
                limit: limit,
                routeIndex: routeIndex,
                unsent: 0
            )
            for child in groupLayout.shown {
                let childState = state(child)
                let childSlim = childState.snoozed || (childState.settled && variant == .slim)
                appendRowWithChildren(
                    child,
                    variant: childSlim ? .slim : .card,
                    snoozed: childState.snoozed,
                    pinned: false,
                    depth: depth + 1,
                    into: &items
                )
            }
            if groupLayout.hiddenCount > 0 {
                items.append(.launchMore(parentID: thread.id, depth: depth, hidden: groupLayout.hiddenCount))
            }
        }

        var items: [ThreadListItem] = []
        if !windowPriority.isEmpty {
            items.append(.priorityHeader(count: windowPriority.count))
            for thread in windowPriority {
                appendRowWithChildren(thread, variant: .card, snoozed: false, pinned: thread.isPinned, depth: 0, into: &items)
            }
        }
        var activeItems: [ThreadListItem] = []
        for (index, thread) in pinned.enumerated() {
            appendRowWithChildren(
                thread, variant: .card, snoozed: false, pinned: true, depth: 0,
                moveIndex: index, moveCount: pinned.count, into: &activeItems
            )
        }
        for (index, thread) in windowActive.enumerated() {
            appendRowWithChildren(
                thread, variant: .card, snoozed: false, pinned: false, depth: 0,
                moveIndex: index, moveCount: windowActive.count, into: &activeItems
            )
        }
        if !windowPriority.isEmpty && !activeItems.isEmpty {
            items.append(.threadsDivider)
        }
        items += activeItems
        if !working.isEmpty {
            items.append(.shelfHeader(.working, count: working.count, expanded: prefs.workingShelfExpanded))
            for thread in visibleWorking {
                appendRowWithChildren(thread, variant: .card, snoozed: false, pinned: false, depth: 0, into: &items)
            }
        }
        if !orderedSnoozed.isEmpty {
            items.append(.shelfHeader(.snoozed, count: orderedSnoozed.count, expanded: prefs.snoozedShelfExpanded))
            for thread in visibleSnoozed {
                appendRowWithChildren(thread, variant: .slim, snoozed: true, pinned: false, depth: 0, into: &items)
            }
        }
        let hiddenSettled = max(0, settled.count - pagedSettled.count)
        if !settled.isEmpty {
            items.append(.shelfHeader(.settled, count: settled.count, expanded: prefs.settledShelfExpanded))
            for thread in visibleSettled {
                appendRowWithChildren(thread, variant: .slim, snoozed: false, pinned: false, depth: 0, into: &items)
            }
        }
        var foldedUnseenByParentID: [String: [String]] = [:]
        if !fold.unseenChildIDs.isEmpty {
            for thread in windowPriority {
                let unseen = collectFoldedUnseenIDs(under: thread.id, fold: fold)
                if !unseen.isEmpty {
                    foldedUnseenByParentID[thread.id] = unseen
                }
            }
        }
        return ThreadListLayout(
            items: items,
            priorityThreadIDs: windowPriority.map(\.id),
            workingCount: working.count,
            snoozedCount: orderedSnoozed.count,
            settledCount: settled.count,
            hiddenSettledCount: hiddenSettled,
            hiddenIdleCount: window.hiddenIdle,
            idleCount: window.idleCount,
            hasAnyThreads: hasAnyThreads,
            launchRouteAncestorIDs: routeAncestors,
            launchRevealParentIDs: revealParentIDs,
            foldedUnseenByParentID: foldedUnseenByParentID
        )
    }

    // MARK: - O(N) Single-Pass Parent-Child Folding

    private struct ThreadLookupIndex {
        let byID: [String: ThreadSummary]
        let byMachineAndRaw: [String: String]
        /// Maps raw thread ID -> unique scoped thread ID, or `nil` when ambiguous across machines.
        let uniqueIDByRaw: [String: String?]

        init(_ threads: [ThreadSummary]) {
            var idMap: [String: ThreadSummary] = [:]
            idMap.reserveCapacity(threads.count)
            var machineRawMap: [String: String] = [:]
            machineRawMap.reserveCapacity(threads.count)
            var rawMap: [String: String?] = [:]
            rawMap.reserveCapacity(threads.count)
            for thread in threads {
                idMap[thread.id] = thread
                let raw = HostScopedThreadID.rawThreadID(from: thread.id)
                let mk = "\(thread.machineID)\u{0000}\(raw)"
                if machineRawMap[mk] == nil {
                    machineRawMap[mk] = thread.id
                }
                if let existing = rawMap[raw] {
                    if existing != thread.id {
                        rawMap[raw] = .some(nil)
                    }
                } else {
                    rawMap[raw] = .some(thread.id)
                }
            }
            self.byID = idMap
            self.byMachineAndRaw = machineRawMap
            self.uniqueIDByRaw = rawMap
        }

        func resolveCandidateParentID(for thread: ThreadSummary) -> String? {
            guard !thread.isPinned else { return nil }
            switch thread.organizedParent {
            case .detached:
                return nil
            case .parent(let targetRaw):
                return resolveSameMachine(machineID: thread.machineID, rawID: targetRaw, excluding: thread.id)
            case .unspecified:
                break
            }

            if let origin = thread.launchOrigin {
                let isSubagent = thread.parentThreadID != nil
                if foldsUnderLauncherRow(
                    launchedByKind: origin.kind,
                    via: origin.via,
                    launcherEnvironmentID: origin.environmentID,
                    isSubagentLineage: isSubagent,
                    pinned: thread.isPinned
                ) {
                    if let targetEnv = origin.environmentID, !targetEnv.isEmpty {
                        if let exact = resolveSameMachine(machineID: targetEnv, rawID: origin.threadID, excluding: thread.id) {
                            return exact
                        }
                        if let unique = uniqueIDByRaw[origin.threadID] ?? nil, unique != thread.id {
                            return unique
                        }
                        return nil
                    }
                    return resolveSameMachine(machineID: thread.machineID, rawID: origin.threadID, excluding: thread.id)
                }
            }

            // Local `parent.threadId` child threads (`task.create` / `thread.start`) collapse cleanly
            // under their parent row whenever that parent is present. Forks (`lineageRelationship == "fork"`,
            // `parentThreadID == nil`) never fold.
            if let directParent = thread.parentThreadID, !directParent.isEmpty {
                return resolveSameMachine(machineID: thread.machineID, rawID: directParent, excluding: thread.id)
            }
            return nil
        }

        private func resolveSameMachine(machineID: String, rawID: String, excluding selfID: String) -> String? {
            if let direct = byID[rawID], direct.id != selfID, direct.machineID == machineID {
                return direct.id
            }
            if let match = byMachineAndRaw["\(machineID)\u{0000}\(rawID)"], match != selfID {
                return match
            }
            return nil
        }
    }

    private static func joinFoldableDescendants(
        scoped: [ThreadSummary],
        allLive: [ThreadSummary],
        hasScopeFilter: Bool
    ) -> (listed: [ThreadSummary], joinedIDs: Set<String>) {
        guard hasScopeFilter, !scoped.isEmpty, allLive.count > scoped.count else {
            return (scoped, [])
        }
        let allIndex = ThreadLookupIndex(allLive)
        var childrenByParent: [String: [ThreadSummary]] = [:]
        for thread in allLive {
            if let parentID = allIndex.resolveCandidateParentID(for: thread) {
                childrenByParent[parentID, default: []].append(thread)
            }
        }
        guard !childrenByParent.isEmpty else { return (scoped, []) }

        var listed = scoped
        var listedSet = Set(scoped.map(\.id))
        var joinedIDs = Set<String>()
        var queue = scoped.map(\.id)
        var cursor = 0
        while cursor < queue.count {
            let parentID = queue[cursor]
            cursor += 1
            guard let kids = childrenByParent[parentID] else { continue }
            for child in kids where listedSet.insert(child.id).inserted {
                joinedIDs.insert(child.id)
                listed.append(child)
                queue.append(child.id)
            }
        }
        return (listed, joinedIDs)
    }

    private static func foldChildren(
        listed: [ThreadSummary],
        state: (ThreadSummary) -> (snoozed: Bool, settled: Bool, caps: ThreadListCapabilities),
        lifecycle: ThreadListLifecycleSnapshot
    ) -> FoldResult {
        guard !listed.isEmpty else {
            return FoldResult(roots: [], childrenByParentID: [:], parentByChildID: [:], liftByID: [:], stateByID: [:], unseenChildIDs: [])
        }
        let index = ThreadLookupIndex(listed)
        var positionByID: [String: Int] = [:]
        positionByID.reserveCapacity(listed.count)
        for (offset, thread) in listed.enumerated() {
            positionByID[thread.id] = offset
        }

        // Pass 1: O(N) candidate parent mapping
        var candidateParent: [String: String] = [:]
        for thread in listed {
            if let parentID = index.resolveCandidateParentID(for: thread) {
                candidateParent[thread.id] = parentID
            }
        }

        // Fast path: no parent-child edges at all -> skip cycle detection & DFS
        guard !candidateParent.isEmpty else {
            return FoldResult(roots: listed, childrenByParentID: [:], parentByChildID: [:], liftByID: [:], stateByID: [:], unseenChildIDs: [])
        }

        // Pass 2: O(N) cycle detection — any thread on a cycle stays a top-level root.
        var walked = Set<String>()
        walked.reserveCapacity(candidateParent.count)
        var onLoop = Set<String>()
        for start in candidateParent.keys where !walked.contains(start) {
            var path: [String] = []
            var onPath = Set<String>()
            var current: String? = start
            while let key = current, !onPath.contains(key), !walked.contains(key) {
                path.append(key)
                onPath.insert(key)
                current = candidateParent[key]
            }
            if let cycleEntry = current, onPath.contains(cycleEntry),
               let idx = path.firstIndex(of: cycleEntry) {
                for key in path[idx...] {
                    onLoop.insert(key)
                }
            }
            for key in path {
                walked.insert(key)
            }
        }
        for key in onLoop {
            candidateParent.removeValue(forKey: key)
        }

        // Pass 3: O(N) adjacency lists
        var candidateChildren: [String: [String]] = [:]
        for (childID, parentID) in candidateParent {
            candidateChildren[parentID, default: []].append(childID)
        }

        // Pass 4: O(N) bottom-up lift & staysFoldedUnderLauncher decision
        var parentByChildID: [String: String] = [:]
        var liftByID: [String: LaunchLift] = [:]
        var stateByID: [String: LaunchChildState] = [:]
        var unseenChildIDs = Set<String>()
        stateByID.reserveCapacity(listed.count)

        func ownLift(of thread: ThreadSummary, canFold: Bool, snoozed: Bool) -> LaunchLift? {
            let life = lifecycle.lifecycle(for: thread.id)
            if thread.status == .approval { return .approval }
            if thread.status == .input || life.needsInput { return .input }
            if life.hasChildAttention { return .approval }
            if thread.status == .working || thread.status == .waiting
                || (life.isWaiting && thread.status == .ready) || life.isWorking {
                return .working
            }
            if canFold && !snoozed && (thread.unreadCount > 0 || life.isWoke) {
                return .unseen
            }
            return nil
        }

        func decide(_ id: String) -> LaunchLift? {
            guard let thread = index.byID[id] else { return nil }
            let parentState = state(thread)
            var below: LaunchLift?
            if let kids = candidateChildren[id] {
                for childID in kids {
                    guard let child = index.byID[childID] else { continue }
                    let childLift = decide(childID)
                    let childState = state(child)
                    let isRemoteTask = child.organizedParent == .unspecified
                        && isRemoteDelegatedChild(
                            launchedByKind: child.launchOrigin?.kind,
                            via: child.launchOrigin?.via,
                            launcherEnvironmentID: child.launchOrigin?.environmentID,
                            isSubagentLineage: child.parentThreadID != nil
                        )
                    // C-Gate P1-3: local `parent.threadId` workers are never settled individually;
                    // settling their parent must keep finished workers folded under it instead of
                    // exploding them into the top-level Active list (matching RN's remoteTask rule).
                    let isLocalSubagent = child.organizedParent == .unspecified
                        && child.parentThreadID != nil
                        && child.launchOrigin == nil
                    let effectiveLift: LaunchLift? = isRemoteTask
                        ? ((childLift == .approval || childLift == .input) ? childLift : nil)
                        : childLift
                    let stays = staysFoldedUnderLauncher(
                        childLift: effectiveLift,
                        childSettled: isRemoteTask || isLocalSubagent || childState.settled,
                        launcherSnoozed: parentState.snoozed,
                        launcherSettled: parentState.settled
                    )
                    guard stays else { continue }
                    parentByChildID[childID] = id
                    below = moreUrgentLaunchLift(below, effectiveLift)
                }
            }
            if let below {
                liftByID[id] = below
            }
            let own = ownLift(of: thread, canFold: candidateParent[id] != nil, snoozed: parentState.snoozed)
            if own == .unseen {
                unseenChildIDs.insert(id)
            }
            let combined = moreUrgentLaunchLift(own, below)
            stateByID[id] = launchStateOfLift(combined)
            return combined
        }

        for thread in listed where candidateParent[thread.id] == nil {
            _ = decide(thread.id)
        }

        // Pass 5: O(N) grouping + per-group sort (attention -> working -> finished, newest first)
        var grouped: [String: [ThreadSummary]] = [:]
        for (childID, parentID) in parentByChildID {
            if let child = index.byID[childID] {
                grouped[parentID, default: []].append(child)
            }
        }
        func childStateRank(_ id: String) -> Int {
            switch stateByID[id] ?? .finished {
            case .attention: return 0
            case .working: return 1
            case .finished: return 2
            }
        }
        var childrenByParentID: [String: [ThreadSummary]] = [:]
        childrenByParentID.reserveCapacity(grouped.count)
        for (parentID, siblings) in grouped {
            if siblings.count < 2 {
                childrenByParentID[parentID] = siblings
            } else {
                childrenByParentID[parentID] = siblings.sorted { lhs, rhs in
                    let lRank = childStateRank(lhs.id)
                    let rRank = childStateRank(rhs.id)
                    if lRank != rRank { return lRank < rRank }
                    let lDate = lhs.updatedAt ?? .distantPast
                    let rDate = rhs.updatedAt ?? .distantPast
                    if lDate != rDate { return lDate > rDate }
                    return (positionByID[lhs.id] ?? .max) < (positionByID[rhs.id] ?? .max)
                }
            }
        }

        let roots = listed.filter { parentByChildID[$0.id] == nil }
        let foldedUnseen = unseenChildIDs.filter { parentByChildID[$0] != nil }
        return FoldResult(
            roots: roots,
            childrenByParentID: childrenByParentID,
            parentByChildID: parentByChildID,
            liftByID: liftByID,
            stateByID: stateByID,
            unseenChildIDs: foldedUnseen
        )
    }

    private static func collectFoldedUnseenIDs(under parentID: String, fold: FoldResult) -> [String] {
        var found: [String] = []
        var queue = [parentID]
        var cursor = 0
        while cursor < queue.count {
            let current = queue[cursor]
            cursor += 1
            for child in fold.childrenByParentID[current] ?? [] {
                if fold.unseenChildIDs.contains(child.id) {
                    found.append(child.id)
                }
                queue.append(child.id)
            }
        }
        return found
    }

    /// Resolves foldable descendants in `candidates` whose ancestor is already present in `roots` via O(N) BFS
    /// (used by `ThreadsViewModel.listedThreads` so orphaned/detached children never bypass host pagination).
    static func collectFoldableDescendants(of roots: [ThreadSummary], from candidates: [ThreadSummary]) -> [ThreadSummary] {
        guard !roots.isEmpty, !candidates.isEmpty else { return [] }
        let liveCandidates = candidates.filter { !$0.isArchived && $0.sideChatOfThreadID == nil }
        var combined: [ThreadSummary] = roots
        var seenCombined = Set(roots.map(\.id))
        for thread in liveCandidates where seenCombined.insert(thread.id).inserted {
            combined.append(thread)
        }
        let index = ThreadLookupIndex(combined)
        var childrenByParent: [String: [ThreadSummary]] = [:]
        for thread in liveCandidates {
            if let parentID = index.resolveCandidateParentID(for: thread) {
                childrenByParent[parentID, default: []].append(thread)
            }
        }
        guard !childrenByParent.isEmpty else { return [] }
        var known = Set(roots.map(\.id))
        var result: [ThreadSummary] = []
        var queue = roots.map(\.id)
        var cursor = 0
        while cursor < queue.count {
            let parentID = queue[cursor]
            cursor += 1
            for child in childrenByParent[parentID] ?? [] where known.insert(child.id).inserted {
                result.append(child)
                queue.append(child.id)
            }
        }
        return result
    }

    private static func ancestorIDs(of threadID: String?, parentByChildID: [String: String]) -> [String] {
        guard let threadID else { return [] }
        var ancestors: [String] = []
        var visited = Set<String>([threadID])
        var current = parentByChildID[threadID]
        while let parent = current, visited.insert(parent).inserted {
            ancestors.append(parent)
            current = parentByChildID[parent]
        }
        return ancestors
    }

    /// RN `projectThreadWindow`: ordinary idle roots (unread Priority rows and active rows) and, with the Settled
    /// shelf open, ordinary settled roots share `limit` rows in host order; the selected row always shows.
    static func window(
        unread: [ThreadSummary], active: [ThreadSummary], settled: [ThreadSummary], expanded: Bool, limit: Int,
        order: [ThreadSummary], isSelected: (ThreadSummary) -> Bool, isOrdinary: (ThreadSummary) -> Bool
    ) -> (hidden: Set<String>, hiddenIdle: Int, idleCount: Int) {
        let position = Dictionary(order.enumerated().map { ($0.element.id, $0.offset) }, uniquingKeysWith: { first, _ in first })
        let idle = (unread + active).filter(isOrdinary)
        let candidates = (expanded ? idle + settled.filter(isOrdinary) : idle)
            .sorted { (position[$0.id] ?? .max) < (position[$1.id] ?? .max) }
        let hidden = Set(candidates.dropFirst(max(0, limit)).filter { !isSelected($0) }.map(\.id))
        return (hidden, idle.filter { hidden.contains($0.id) }.count, idle.count)
    }

    /// Searching lists every match flat, each row keeping its shelf's look (`threadListV2.ts:567-610`).
    private static func searchLayout(
        scoped: [ThreadSummary],
        query: String,
        input: ThreadListPartitionInput,
        section: (ThreadSummary) -> Section,
        hasAny: Bool
    ) -> ThreadListLayout {
        // `scoped` is the host's search page. RN ranks that page with the command palette's scoring, typos included,
        // keeps the page when the scoring matches nothing, and lists threads matched only by their messages after
        // the ranked rows in the host's order (`threadListV2.ts:556-568,621-670`).
        let ranked = ThreadsSearchRanking.rank(scoped, query: query, now: input.now)
        var seen = Set(ranked.map(\.id))
        let results = ranked.isEmpty ? scoped : ranked + scoped.filter { seen.insert($0.id).inserted }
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
            hiddenIdleCount: 0,
            idleCount: 0,
            hasAnyThreads: hasAny,
            launchRouteAncestorIDs: [],
            launchRevealParentIDs: [],
            foldedUnseenByParentID: [:]
        )
    }
}
