import Foundation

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
        if lifecycle.needsInput || lifecycle.hasChildAttention || thread.childCounts.needsYou > 0 { return 0 }
        // RN `threadListPriority.ts:170-173`: a remote `task.create` (`delegate_task`) child belongs
        // to its parent's work and never takes a Priority slot on its own unless asking the user.
        if thread.organizedParent == .unspecified,
           isRemoteDelegatedChild(
               launchedByKind: thread.launchOrigin?.kind,
               via: thread.launchOrigin?.via,
               launcherEnvironmentID: thread.launchOrigin?.environmentID,
               isSubagentLineage: thread.parentThreadID != nil
           ) {
            return nil
        }
        // A waiting runtime lifts only a thread the host calls ready; RN resolves Request before Waiting
        // (`threadListPriority.ts:36-59`).
        if thread.status == .working || thread.status == .waiting || (lifecycle.isWaiting && thread.status == .ready) {
            return 1
        }
        if thread.unreadCount > 0 || lifecycle.isWoke || lifecycle.isMarkedUnread { return 2 }
        if let heldSettled, heldSettled == settled { return 2 }
        return nil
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
            // Web placeRoot (sidebarPartitionCache.ts): an idle thread that nobody kept active stands under Settled. Only the
            // section says so. Holds and launch folds go on with the stored state.
            let isIdle = ![.working, .waiting].contains(thread.status) && !life.isWorking && !life.isWaiting && !life.hasQueuedSend
            return current.caps.contains(.settlement) && isIdle && !life.isKeptActive ? .settled : .active
        }

        let hasAnyThreads = live.contains { !$0.isHiddenLineageChild } || !runningBotThreads.isEmpty

        if !query.isEmpty {
            return searchLayout(scoped: scoped, query: query, input: input, section: { section($0, lift: nil) }, hasAny: hasAnyThreads)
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

        var priority: [(Int, ThreadSummary)] = []
        var pinned: [ThreadSummary] = []
        var active: [ThreadSummary] = []
        var working: [ThreadSummary] = []
        var snoozed: [ThreadSummary] = []
        var settled: [ThreadSummary] = []
        for thread in roots {
            switch section(thread, lift: effectiveLift(for: thread.id)) {
            case .snoozed: snoozed.append(thread)
            // Web `ThreadSidebarProjectsView.tsx`: every pinned root that is not snoozed shows once in Pinned at the top,
            // a Priority or settled one included, and keeps its status on the row.
            case _ where thread.isPinned: pinned.append(thread)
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

        settled = Self.ordered(settled, by: input.preferences.sort)

        // A selected folded child keeps its outermost root visible in shelves & paging windows.
        let routeAncestors = ancestorIDs(of: input.selectedThreadID, parentByChildID: fold.parentByChildID)
        let selectedRootID = routeAncestors.last ?? input.selectedThreadID
        let isSelectedRoot = { (thread: ThreadSummary) in thread.id == selectedRootID }

        let prefs = input.preferences
        let window = Self.window(
            unread: priority.filter { $0.0 == 2 }.map(\.1), active: active, settled: settled,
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
            items.append(.row(ThreadListRowModel(
                thread: thread,
                lifecycle: lifecycle.lifecycle(for: thread.id),
                variant: variant,
                snoozed: snoozed,
                pinned: pinned,
                canMoveUp: moveIndex.map { $0 > 0 } ?? false,
                canMoveDown: moveIndex.map { $0 < moveCount - 1 } ?? false,
                lift: effectiveLift(for: thread.id),
                hasLaunchGroup: counts.total > 0
            )))
            if counts.total > 0 { items.append(.launchGroup(ThreadListLaunchGroupModel(thread: thread, counts: counts))) }
        }

        let quietIDs = Set(settled.map(\.id))
        let projects = input.projectView.flatMap { view in
            projectBlocks(input, view: view, threads: (orderedPriority + active + working + settled).map { thread in
                projectThread(
                    thread, life: lifecycle.lifecycle(for: thread.id), lift: effectiveLift(for: thread.id), isQuiet: quietIDs.contains(thread.id),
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
            for thread in windowPriority {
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
        for thread in windowPriority {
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
