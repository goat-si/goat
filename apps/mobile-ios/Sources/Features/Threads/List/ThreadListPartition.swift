import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Port of RN `buildThreadListV2Items`, `buildThreadListV2ListItems`, and `foldThreadListV2`
/// (`threadListV2.ts:432-855`, `threadListV2LaunchFold.ts`, `launchFold.ts`) with O(N) single-pass
/// parent-child launch-group folding and host `children` count rollup.
public enum ThreadListPartition {
    /// RN `THREAD_LIST_V2_SETTLED_INITIAL_COUNT`: ordinary rows on page 1.
    public static let previewCount = 10
    /// RN `PROJECT_THREAD_PAGE_COUNT`: ordinary rows each Show more adds.
    public static let pageCount = 20

    /// What the shared core needs to place a row (priority.rs). `held` is the settled state it had when Priority last showed it.
    static func priorityRow(_ thread: ThreadSummary, lifecycle: ThreadListLifecycle, settled: Bool, lift: LaunchLift?, held: Bool? = nil) -> FfiPriorityRow {
        let promptedAt = thread.lastPromptAt ?? thread.updatedAt
        return FfiPriorityRow(
            // Rows without any time keep the order they came in.
            key: promptedAt == nil ? "" : "\(thread.machineID):\(HostScopedThreadID.rawThreadID(from: thread.id))",
            needsPerson: thread.status == .approval || thread.status == .input || lifecycle.needsInput || lifecycle.hasChildAttention
                || thread.childCounts.needsYou > 0,
            isRemoteTask: thread.organizedParent == .unspecified && isRemoteDelegatedChild(
                launchedByKind: thread.launchOrigin?.kind, via: thread.launchOrigin?.via, launcherEnvironmentID: thread.launchOrigin?.environmentID,
                isSubagentLineage: thread.parentThreadID != nil
            ),
            isRunning: thread.status == .working || thread.status == .waiting || (lifecycle.isWaiting && thread.status == .ready),
            isUnread: thread.unreadCount > 0 || lifecycle.isWoke || lifecycle.isMarkedUnread,
            launchLift: lift.map { lift in
                switch lift { case .approval: .approval; case .input: .input; case .working: .working; case .unseen: .unseen }
            },
            isSettled: settled, heldSettled: held, promptedAtMs: Int64(saturating: (promptedAt?.timeIntervalSince1970 ?? 0) * 1000)
        )
    }

    /// The rows that Priority shows, in order: 0 needs the person, 1 works, 2 has news or is held.
    static func placeInPriority(_ rows: [FfiPriorityRow]) -> [(row: Int, rank: Int)] {
        // Only these can have a place, so a long list stays cheap.
        let asked = rows.indices.filter { index in
            let row = rows[index]
            return row.needsPerson || row.isRunning || row.isUnread || row.launchLift != nil || row.heldSettled != nil
        }
        return asked.isEmpty ? [] : placePriorityRows(rows: asked.map { rows[$0] }).map { (asked[Int($0.row)], Int($0.rank)) }
    }

    enum Section { case snoozed, priority(Int), settled, pinned, active, working }

    struct FoldResult {
        var roots: [ThreadSummary]
        let childrenByParentID: [String: [ThreadSummary]]
        var parentByChildID: [String: String]
        let liftByID: [String: LaunchLift]
        let stateByID: [String: LaunchChildState]
        let unseenChildIDs: Set<String>
        let unfoldedByParentID: [String: ThreadLauncherUnfoldedSummary]
        let unfoldedEscapedByParentID: [String: ThreadLauncherUnfoldedSummary]
    }

    public static func build(_ input: ThreadListPartitionInput) -> ThreadListLayout {
        let query = input.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        let lifecycle = input.lifecycle
        // RN drops hidden GOAT Bot threads & `> Bots · N running` coding threads while not searching
        // (`threadListV2.ts:490-495`, `goatBotThreadVisibility.ts:17-57`), always excludes archived
        // threads and side chats, and hides non-coding subagents in browse mode while keeping foldable
        // launched children so `foldChildren` collapses them under their launcher (and leaves
        // orphaned/cross-machine launched children visible when their launcher isn't in scope).
        let runningBotThreads = query.isEmpty
            ? ThreadGoatBotVisibility.runningBotCodingThreads(
                in: input.threads,
                lifecycle: lifecycle,
                machineID: input.machineID
            )
            : []
        let hiddenBotIDs = query.isEmpty
            ? ThreadGoatBotVisibility.hiddenBotThreadIDs(
                in: input.threads,
                knownBotSessionThreadIDs: input.knownBotSessionThreadIDs,
                hidesObservationThreads: input.hidesGoatBotThreads,
                foldedBotThreadIDs: Set(runningBotThreads.map(\.id))
            )
            : []
        let live = input.threads.filter {
            !$0.isArchived
                && $0.sideChatOfThreadID == nil
                && !$0.isHiddenLineageChild
                && !hiddenBotIDs.contains($0.id)
        }
        let hiddenSubagentOwners = query.isEmpty
            ? hiddenSubagentOwnerMap(from: input.threads, visibleIDs: Set(live.map(\.id)))
            : [:]
        let scoped = live.filter { thread in
            if let machineID = input.machineID, thread.machineID != machineID { return false }
            if let project = input.projectName {
                let matchesProject = input.projectRepositoryCatalog.matches(
                    thread: thread,
                    selectedProjectKey: project
                )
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

        /// Asks the core once for all of them.
        func ranked(_ threads: [ThreadSummary], lift: (String) -> LaunchLift?) -> [(thread: ThreadSummary, rank: Int)] {
            placeInPriority(threads.map { thread in
                priorityRow(thread, lifecycle: lifecycle.lifecycle(for: thread.id), settled: state(thread).settled, lift: lift(thread.id),
                            held: input.priorityHolds[thread.id])
            }).map { (threads[$0.row], $0.rank) }
        }

        func section(_ thread: ThreadSummary, ranks: [String: Int]) -> Section {
            let current = state(thread)
            if current.snoozed { return .snoozed }
            let life = lifecycle.lifecycle(for: thread.id)
            if let rank = ranks[thread.id] { return .priority(rank) }
            if current.settled { return .settled }
            if thread.isPinned { return .pinned }
            if input.preferences.workingShelfEnabled && life.isWorking {
                return .working
            }
            // Web placeRoot (sidebarPartitionCache.ts): an idle thread that nobody kept active stands under Settled. Only the
            // section says so. Holds and launch folds go on with the stored state.
            let isIdle = ![.working, .waiting].contains(thread.status) && !life.isWorking && !life.isWaiting && !life.hasQueuedSend
            return current.caps.contains(.settlement) && isIdle && !life.isKeptActive ? .settled : .active
        }

        let hasAnyThreads = live.contains { !$0.isHiddenLineageChild } || !runningBotThreads.isEmpty

        if !query.isEmpty {
            let ranks = Dictionary(ranked(scoped) { _ in nil }.map { ($0.thread.id, $0.rank) }, uniquingKeysWith: min)
            return searchLayout(scoped: scoped, query: query, input: input, section: { section($0, ranks: ranks) }, hasAny: hasAnyThreads)
        }

        // Cross-machine / cross-project launch join (RN `threadListV2.ts:570-615`):
        // if a parent is in scope, pull in its foldable descendants from `live` via O(N) BFS so
        // child counts and expanded children stay complete across machines/folders.
        let (listed, launchedJoins) = joinFoldableDescendants(
            scoped: scoped,
            allLive: live,
            hasScopeFilter: input.machineID != nil || input.projectName != nil,
            hiddenSubagentOwners: hiddenSubagentOwners
        )
        let fold = withoutJobThreads(
            foldChildren(listed: listed, state: state, lifecycle: lifecycle, hiddenSubagentOwners: hiddenSubagentOwners),
            rows: input.jobRows, lifecycle: lifecycle
        )
        let roots = fold.roots.filter { root in
            if !launchedJoins.isEmpty && launchedJoins.contains(root.id) {
                return false
            }
            // Active local subagents participate in folding under their parent, but an orphaned
            // subagent whose parent is not listed must never leak into top-level browse roots.
            return !root.isHiddenLineageChild
        }

        // The host's counts cover threads that the phone does not hold.
        let groupLifts = roots.reduce(into: [String: LaunchLift]()) { $0[$1.id] = $1.childCounts.group?.lift }
        func effectiveLift(for parentID: String) -> LaunchLift? {
            let loadedLift = moreUrgentLaunchLift(fold.liftByID[parentID], groupLifts[parentID])
            guard let rollup = input.launcherRollups[parentID] else { return loadedLift }
            let unfoldedForRollup = rollup.includesPinnedOrDetached
                ? fold.unfoldedByParentID[parentID]
                : fold.unfoldedEscapedByParentID[parentID]
            let rollupLift = ThreadLaunchPageResolver.rollupLift(
                rollup: rollup,
                unfoldedForRollup: unfoldedForRollup
            )
            return moreUrgentLaunchLift(loadedLift, rollupLift)
        }

        // Pinned and snoozed threads stand outside Priority.
        let priority = ranked(roots.filter { !$0.isPinned && !state($0).snoozed }, lift: effectiveLift)
        let ranks = Dictionary(priority.map { ($0.thread.id, $0.rank) }, uniquingKeysWith: min)
        var pinned: [ThreadSummary] = []
        var active: [ThreadSummary] = []
        var working: [ThreadSummary] = []
        var snoozed: [ThreadSummary] = []
        var settled: [ThreadSummary] = []
        for thread in roots {
            switch section(thread, ranks: ranks) {
            case .snoozed: snoozed.append(thread)
            // Web `ThreadSidebarProjectsView.tsx`: every pinned root that is not snoozed shows once in Pinned at the top,
            // a Priority or settled one included, and keeps its status on the row.
            case _ where thread.isPinned: pinned.append(thread)
            case .priority: break
            case .settled: settled.append(thread)
            case .pinned: pinned.append(thread)
            case .active: active.append(thread)
            case .working: working.append(thread)
            }
        }
        let orderedPriority = priority.map(\.thread)
        let orderedSnoozed = snoozed.enumerated().sorted { lhs, rhs in
            let left = lifecycle.lifecycle(for: lhs.element.id).snoozedUntil ?? .distantFuture
            let right = lifecycle.lifecycle(for: rhs.element.id).snoozedUntil ?? .distantFuture
            return (left, lhs.offset) < (right, rhs.offset)
        }.map(\.element)

        settled = Self.ordered(settled, by: input.preferences.sort)

        // A selected folded child keeps its outermost root visible in shelves & paging windows.
        let routeAncestors = ancestorIDs(of: input.selectedThreadID, parentByChildID: fold.parentByChildID)
        let selectedRootID = routeAncestors.last ?? input.selectedThreadID
        let isSelectedRoot = { (thread: ThreadSummary) in thread.id == selectedRootID }

        let prefs = input.preferences
        let window = Self.window(
            unread: priority.filter { $0.rank == 2 }.map(\.thread), active: active, settled: settled,
            expanded: prefs.settledShelfExpanded, limit: input.pageLimit, order: roots,
            isSelected: isSelectedRoot, isOrdinary: { thread in
                let life = lifecycle.lifecycle(for: thread.id)
                let lift = effectiveLift(for: thread.id)
                let activeWork = [.approval, .input, .working, .waiting].contains(thread.status)
                    || life.needsInput || life.hasChildAttention
                    || lift == .approval || lift == .input || lift == .working
                return !thread.isPinned && !activeWork && !life.hasQueuedSend
            }, canSettle: { lifecycle.capabilities(forMachine: $0.machineID).contains(.settlement) })
        let visibleWorking = prefs.workingShelfExpanded ? working : working.filter(isSelectedRoot)
        let visibleSnoozed = prefs.snoozedShelfExpanded ? orderedSnoozed : orderedSnoozed.filter(isSelectedRoot)
        let pagedSettled = settled.filter { !window.hidden.contains($0.id) }
        let visibleSettled = prefs.settledShelfExpanded ? pagedSettled : pagedSettled.filter(isSelectedRoot)
        let windowActive = active.filter { !window.hidden.contains($0.id) }
        let windowPriority = orderedPriority.filter { !window.hidden.contains($0.id) }

        func appendRow(
            _ thread: ThreadSummary,
            variant: ThreadListRowVariant,
            snoozed: Bool,
            pinned: Bool,
            moveIndex: Int? = nil,
            moveCount: Int = 0,
            into items: inout [ThreadListItem]
        ) {
            let children = fold.childrenByParentID[thread.id] ?? []
            let loadedStates = children.map { fold.stateByID[$0.id] ?? .finished }
            var sameMachineLoadedCount = 0
            for child in children where child.machineID == thread.machineID {
                sameMachineLoadedCount += 1
            }
            let rollup = input.launcherRollups[thread.id]
            let launchPage = input.launchPages[thread.id]
            let unfoldedAll = fold.unfoldedByParentID[thread.id]
            let unfoldedEscaped = fold.unfoldedEscapedByParentID[thread.id]
            let resolved = ThreadLaunchPageResolver.summarize(
                loadedStates: loadedStates,
                sameMachineLoadedCount: sameMachineLoadedCount,
                rollup: rollup,
                unfoldedAll: unfoldedAll,
                unfoldedEscaped: unfoldedEscaped,
                launchPage: launchPage,
                hostCounts: thread.childCounts
            )
            // A host that reports groups counts every thread, also those the phone does not hold.
            let counts = thread.childCounts.group ?? (resolved.hasGroup ? LaunchedGroupCounts(
                total: resolved.summary.count, running: resolved.summary.running, needsYou: resolved.summary.attention,
                unread: children.count { LaunchedThread.isUnread($0, lifecycle: lifecycle.lifecycle(for: $0.id)) }
            ) : LaunchedGroupCounts())
            var row = ThreadListRowModel(
                thread: thread,
                lifecycle: lifecycle.lifecycle(for: thread.id),
                variant: variant,
                snoozed: snoozed,
                pinned: pinned,
                canMoveUp: moveIndex.map { $0 > 0 } ?? false,
                canMoveDown: moveIndex.map { $0 < moveCount - 1 } ?? false,
                lift: effectiveLift(for: thread.id),
                hasLaunchGroup: counts.total > 0
            )
            row.priorityRank = ranks[thread.id]
            items.append(.row(row))
            if counts.total > 0 { items.append(.launchGroup(ThreadListLaunchGroupModel(thread: thread, counts: counts))) }
        }

        let quietIDs = Set(settled.map(\.id))
        let projects = input.projectView.flatMap { view in
            projectBlocks(input, view: view, threads: (orderedPriority + active + working + settled).map { thread in
                projectThread(
                    thread, life: lifecycle.lifecycle(for: thread.id), lift: effectiveLift(for: thread.id), rank: ranks[thread.id], isQuiet: quietIDs.contains(thread.id),
                    canSettle: lifecycle.capabilities(forMachine: thread.machineID).contains(.settlement)
                )
            }, pinned: pinned, snoozed: orderedSnoozed, selectedRootID: selectedRootID)
        }

        var items: [ThreadListItem] = []
        if !pinned.isEmpty {
            items.append(.pinnedHeader(count: pinned.count))
            let ordered = orderedByPinKey(pinned, keys: lifecycle.pinOrderKeys)
            for (index, thread) in ordered.enumerated() {
                appendRow(
                    thread, variant: .card, snoozed: false, pinned: true,
                    moveIndex: index, moveCount: ordered.count, into: &items
                )
            }
        }
        for block in projects?.blocks ?? [] {
            items.append(.projectHeader(block.header))
            for row in block.rows {
                appendRow(row.thread, variant: row.isBusy || row.counts.unread > 0 ? .card : .slim, snoozed: false, pinned: false, into: &items)
            }
            if let more = block.more { items.append(.projectMore(more)) }
        }
        if projects == nil, !windowPriority.isEmpty {
            items.append(.priorityHeader(count: windowPriority.count))
            for thread in windowPriority {
                appendRow(thread, variant: .card, snoozed: false, pinned: false, into: &items)
            }
        }
        var activeItems: [ThreadListItem] = []
        for (index, thread) in (projects == nil ? windowActive : []).enumerated() {
            appendRow(
                thread, variant: .card, snoozed: false, pinned: false,
                moveIndex: index, moveCount: windowActive.count, into: &activeItems
            )
        }
        // The shelf below is called Threads, as on the web, where the rows above it have no title.
        if (!pinned.isEmpty || !windowPriority.isEmpty) && !activeItems.isEmpty && settled.isEmpty {
            items.append(.threadsDivider)
        }
        items += activeItems
        if projects == nil, !working.isEmpty {
            items.append(.shelfHeader(.working, count: working.count, expanded: prefs.workingShelfExpanded))
            for thread in visibleWorking {
                appendRow(thread, variant: .card, snoozed: false, pinned: false, into: &items)
            }
        }
        let hiddenSettled = max(0, settled.count - pagedSettled.count)
        if projects == nil, !settled.isEmpty {
            items.append(.shelfHeader(.settled, count: settled.count, expanded: prefs.settledShelfExpanded))
            for thread in visibleSettled {
                appendRow(thread, variant: .slim, snoozed: false, pinned: false, into: &items)
            }
        }
        // Last, as on the web.
        if !orderedSnoozed.isEmpty {
            items.append(.shelfHeader(.snoozed, count: orderedSnoozed.count, expanded: prefs.snoozedShelfExpanded))
            for thread in visibleSnoozed {
                appendRow(thread, variant: .slim, snoozed: true, pinned: false, into: &items)
            }
        }
        var foldedUnseenByParentID: [String: [String]] = [:]
        if !fold.unseenChildIDs.isEmpty {
            for thread in orderedPriority {
                let unseen = collectFoldedUnseenIDs(under: thread.id, fold: fold)
                if !unseen.isEmpty {
                    foldedUnseenByParentID[thread.id] = unseen
                }
            }
        }
        var layout = ThreadListLayout(
            items: items,
            priorityThreadIDs: projects == nil ? windowPriority.map(\.id) : [],
            workingCount: working.count,
            snoozedCount: orderedSnoozed.count,
            settledCount: settled.count,
            hiddenSettledCount: hiddenSettled,
            hiddenIdleCount: window.hiddenIdle,
            idleCount: window.idleCount,
            hasAnyThreads: hasAnyThreads,
            foldedUnseenByParentID: foldedUnseenByParentID,
            runningBotThreads: runningBotThreads
        )
        if projects == nil {
            layout.everyPriorityThreadID = orderedPriority.map(\.id)
            layout.settledByPriorityID = Dictionary(orderedPriority.map { ($0.id, state($0).settled) }, uniquingKeysWith: { first, _ in first })
        }
        for thread in orderedPriority {
            layout.liftByPriorityID[thread.id] = effectiveLift(for: thread.id)
            let groups = unreadGroups(under: thread, fold: fold)
            if !groups.isEmpty { layout.unreadGroupsByRowID[thread.id] = groups }
        }
        layout.projects = projects?.state
        return layout
    }

    /// Web `sortPinnedThreadsByOrderKey`: keyed pins by key, then unkeyed pins, each group in listed order. The listed
    /// order alone is not enough: the list merges the host page with selected, held and live rows after it.
    static func orderedByPinKey(_ pinned: [ThreadSummary], keys: [String: String]) -> [ThreadSummary] {
        guard !keys.isEmpty else { return pinned }
        return pinned.enumerated().sorted { lhs, rhs in
            switch (keys[lhs.element.id], keys[rhs.element.id]) {
            case let (left?, right?) where left != right: return left < right
            case (_?, nil): return true
            case (nil, _?): return false
            default: return lhs.offset < rhs.offset
            }
        }.map(\.element)
    }
}
