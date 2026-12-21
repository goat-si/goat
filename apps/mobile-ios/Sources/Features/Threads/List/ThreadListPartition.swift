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
        if thread.unreadCount > 0 || lifecycle.isWoke { return 2 }
        if let heldSettled, heldSettled == settled { return 2 }
        return nil
    }

    enum Section { case snoozed, priority(Int), settled, pinned, active, working }

    struct FoldResult {
        let roots: [ThreadSummary]
        let childrenByParentID: [String: [ThreadSummary]]
        let parentByChildID: [String: String]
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
                && !(query.isEmpty && $0.isHiddenLineageChild && !isActiveLocalSubagent($0, lifecycle: lifecycle))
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
            return .active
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
        let fold = foldChildren(
            listed: listed,
            state: state,
            lifecycle: lifecycle,
            hiddenSubagentOwners: hiddenSubagentOwners
        )
        let roots = fold.roots.filter { root in
            if !launchedJoins.isEmpty && launchedJoins.contains(root.id) {
                return false
            }
            // Active local subagents participate in folding under their parent, but an orphaned
            // subagent whose parent is not listed must never leak into top-level browse roots.
            return !root.isHiddenLineageChild
        }

        func effectiveLift(for parentID: String) -> LaunchLift? {
            let loadedLift = fold.liftByID[parentID]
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
                let lift = effectiveLift(for: thread.id)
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
            var sameMachineLoadedCount = 0
            var subagentCount = 0
            var subthreadCount = 0
            for child in children {
                if child.machineID == thread.machineID { sameMachineLoadedCount += 1 }
                switch ThreadChildKind.classify(child) {
                case .subagent: subagentCount += 1
                case .subthread: subthreadCount += 1
                case .sideChat, nil: break
                }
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
                hostCounts: thread.childCounts,
                subagentCount: subagentCount,
                subthreadCount: subthreadCount
            )
            let hasGroup = resolved.hasGroup
            items.append(.row(ThreadListRowModel(
                thread: thread,
                lifecycle: lifecycle.lifecycle(for: thread.id),
                variant: variant,
                snoozed: snoozed,
                pinned: pinned,
                canMoveUp: depth == 0 ? (moveIndex.map { $0 > 0 } ?? false) : false,
                canMoveDown: depth == 0 ? (moveIndex.map { $0 < moveCount - 1 } ?? false) : false,
                depth: depth,
                lift: effectiveLift(for: thread.id),
                hasLaunchGroup: hasGroup
            )))
            guard hasGroup else { return }

            let expanded = isGroupExpanded(thread.id)
            let isLoading = input.loadingLaunchGroupParentIDs.contains(thread.id) || (launchPage?.loading == true)
            let isFailed = !isLoading && (input.failedLaunchGroupParentIDs.contains(thread.id) || (launchPage?.failed == true))
            items.append(.launchGroup(ThreadListLaunchGroupModel(
                parentID: thread.id,
                machineID: thread.machineID,
                depth: depth,
                summary: resolved.summary,
                expanded: expanded,
                loadedCount: children.count,
                unsentCount: resolved.resolvedUnsent,
                onRoute: routeAncestorSet.contains(thread.id),
                isLoading: isLoading,
                isFailed: isFailed
            )))
            guard expanded else { return }

            let limit = input.launchGroupLimits[thread.id] ?? LaunchFoldConstants.page
            let routeIndex = routeKeySet.isEmpty ? nil : children.firstIndex(where: { routeKeySet.contains($0.id) })
            let hasRollupOrPage = rollup != nil || launchPage != nil
            let groupLayout = layoutLaunchGroup(
                children,
                expanded: true,
                limit: limit,
                routeIndex: routeIndex,
                unsent: resolved.resolvedUnsent,
                totalCount: hasRollupOrPage ? resolved.resolvedTotal : nil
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
            if groupLayout.shown.isEmpty {
                if isLoading {
                    items.append(.launchStatus(parentID: thread.id, machineID: thread.machineID, depth: depth, state: .loading))
                } else if isFailed {
                    items.append(.launchStatus(parentID: thread.id, machineID: thread.machineID, depth: depth, state: .failed))
                } else if groupLayout.hiddenCount > 0 {
                    items.append(.launchMore(parentID: thread.id, depth: depth, hidden: groupLayout.hiddenCount))
                } else if resolved.summary.count > 0 {
                    items.append(.launchStatus(parentID: thread.id, machineID: thread.machineID, depth: depth, state: .syncing))
                }
            } else if groupLayout.hiddenCount > 0 {
                if isLoading {
                    items.append(.launchStatus(parentID: thread.id, machineID: thread.machineID, depth: depth, state: .loading))
                } else {
                    items.append(.launchMore(parentID: thread.id, depth: depth, hidden: groupLayout.hiddenCount))
                }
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
        let unfoldedCountsByParentID = fold.unfoldedByParentID.mapValues(\.total)
        let unfoldedEscapedCountsByParentID = fold.unfoldedEscapedByParentID.mapValues(\.total)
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
            foldedUnseenByParentID: foldedUnseenByParentID,
            runningBotThreads: runningBotThreads,
            unfoldedCountsByParentID: unfoldedCountsByParentID,
            unfoldedEscapedCountsByParentID: unfoldedEscapedCountsByParentID
        )
    }
}
