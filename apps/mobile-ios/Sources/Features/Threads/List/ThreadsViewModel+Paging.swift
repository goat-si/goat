import Foundation

/// Host paging of the Threads list (R7-07, RN `usePagedThreadList.ts:80-262`).
extension ThreadsViewModel {
    /// Frozen presentation snapshot reused while the Threads tab is hidden/backgrounded so
    /// `WorkspaceRetainedSlots` preserves scroll position with zero background body recomputation.
    struct ActiveRenderSnapshot: Sendable {
        let threads: [ThreadSummary]
        let machines: [MachineSummary]
        let bots: [BotRosterItem]
        let botSessionIDs: Set<String>
        let projectOptions: [ThreadProjectOption]
        let layout: ThreadListLayout
    }

    struct BotSessionIDsCacheEntry {
        let bots: [BotRosterItem]
        let threads: [ThreadSummary]
        let ids: Set<String>
    }

    struct ListedThreadsCacheEntry {
        let pagerThreads: [ThreadSummary]
        let workspaceThreads: [ThreadSummary]?
        let pagerIsPending: Bool
        let browsing: Bool
        let selectedMachineID: String?
        let selectedThreadID: String?
        let priorityHolds: [String: Bool]
        let lifecycleRevision: UInt64
        let hidesGoatBotThreads: Bool
        let knownBotSessionThreadIDs: Set<String>
        let expandedLaunchGroups: [String: Bool]
        let launchGroupLimits: [String: Int]
        let routeCollapsed: Set<String>
        let fetchedLaunchChildrenRevision: UInt64
        let result: [ThreadSummary]
        let launcherRollups: [String: ThreadLauncherCountRollup]
    }

    /// O(1) CoW-buffer-identity fast path for retained Swift arrays (safe because the cache retains
    /// `lhs`, preventing in-place CoW mutation of its backing buffer), falling back to `==`.
    nonisolated static func sameArray<T: Equatable>(_ lhs: [T], _ rhs: [T]) -> Bool {
        guard lhs.count == rhs.count else { return false }
        if lhs.isEmpty { return true }
        let sameBuffer = lhs.withUnsafeBufferPointer { lBuf in
            rhs.withUnsafeBufferPointer { rBuf in
                lBuf.baseAddress != nil && lBuf.baseAddress == rBuf.baseAddress
            }
        }
        return sameBuffer || lhs == rhs
    }

    nonisolated static func sameOptionalThreads(_ lhs: [ThreadSummary]?, _ rhs: [ThreadSummary]?) -> Bool {
        switch (lhs, rhs) {
        case (nil, nil): return true
        case (let l?, let r?): return sameArray(l, r)
        default: return false
        }
    }

    /// Memoized bot session thread IDs derived from `workspace.bots` and `workspace.threads`.
    public func knownBotSessionThreadIDs(bots: [BotRosterItem], threads: [ThreadSummary]) -> Set<String> {
        if let cached = cachedBotSessionIDs,
           Self.sameArray(cached.bots, bots),
           Self.sameArray(cached.threads, threads) {
            return cached.ids
        }
        perfBotSessionIDsComputeCount &+= 1
        var ids = Set(bots.compactMap(\.activeThreadID))
        for thread in threads where thread.botSession == true {
            ids.insert(thread.id)
        }
        cachedBotSessionIDs = BotSessionIDsCacheEntry(bots: bots, threads: threads, ids: ids)
        return ids
    }

    private func liveLookupIndex(for liveThreads: [ThreadSummary]) -> LiveThreadsLookupIndex {
        if let cached = cachedLiveLookupIndex, Self.sameArray(cached.sourceThreads, liveThreads) {
            return cached
        }
        perfLiveLookupIndexBuildCount &+= 1
        let built = LiveThreadsLookupIndex(threads: liveThreads)
        cachedLiveLookupIndex = built
        return built
    }

    /// The host query scope: the chosen machine (RN `environmentId`) and, while searching, the trimmed query (RN
    /// `searchQuery` on `queryRustShellThreadPage`). The project filter stays local because `ThreadSearchQuery` has
    /// no project scope (missing host call, RN `projectSearchScope`).
    public var pagerScope: ThreadListPager.Scope {
        ThreadListPager.Scope(machineID: selectedMachineID, query: browsing ? "" : trimmedSearch,
                              projectKey: showsTerminals ? nil : selectedProjectName)
    }

    /// Changes whenever the list must ask the host again.
    public var pageRequestKey: String {
        // RN's request key carries the whole scope, project refs included (`useRustShellQueries.ts:350-363`).
        let scope = pagerScope
        return "\(scope.machineID ?? "*")|\(scope.projectKey ?? "*")|\(scope.query)|\(pageLimit)|\(pager.extra)|"
            + "\(reloadToken)|\(hostRevision)"
    }

    /// The workspace's threads changed: ask the host again, keeping the page on screen (RN `storeRevision` in the
    /// request key, `useRustShellQueries.ts:360-363`). Ignores pure streaming-heartbeat ticks (`updatedAt` /
    /// `previewText` on already-active running threads, matching RN `STREAMING_SHELL_IGNORED_KEYS`) and defers
    /// bumps while the Threads tab is hidden off-screen.
    public func noteWorkspace(_ snapshot: WorkspaceSnapshot?) {
        noteWorkspaceThreads(snapshot?.threads)
    }

    /// Domain-sliced equivalent of `noteWorkspace(_:)` observing only `workspace.threads` so
    /// unrelated bots/inbox/machines updates never trigger pager checks. Uses O(1) buffer identity
    /// and offloads O(9,630) diff checks off `@MainActor` on large fleets.
    public func noteWorkspaceThreads(_ threads: [ThreadSummary]?) {
        guard !Self.sameOptionalThreads(threads, workspaceThreads) else { return }
        let previous = workspaceThreads
        workspaceThreads = threads
        guard isTabActive && !isResumingFromInactive else {
            pendingWorkspaceRefreshOnActivate = true
            return
        }
        let maxCount = max(previous?.count ?? 0, threads?.count ?? 0)
        if maxCount > Self.asyncProjectionThreadThreshold {
            pageReloadCheckGeneration &+= 1
            let gen = pageReloadCheckGeneration
            pageReloadCheckTask?.cancel()
            let projector = backgroundProjector
            // A check replaced by a newer one hands on its baseline, so no change goes uncompared.
            let held = projectionPacer.pageReloadBaseline ?? .init(threads: previous)
            projectionPacer.pageReloadBaseline = held
            let rest = projectionPacer.remainingPageReloadRest()
            pageReloadCheckTask = Task { @MainActor [weak self] in
                if rest > .zero { try? await Task.sleep(for: rest) }
                guard !Task.isCancelled else { return }
                let needsReload = await projector.requiresHostPageReloadAsync(previous: held.threads, next: threads)
                guard let self,
                      !Task.isCancelled,
                      self.pageReloadCheckGeneration == gen else { return }
                self.pageReloadCheckTask = nil
                self.projectionPacer.pageReloadBaseline = nil
                guard needsReload else { return }
                self.projectionPacer.pageReloaded()
                guard self.isTabActive && !self.isResumingFromInactive else {
                    self.pendingWorkspaceRefreshOnActivate = true
                    return
                }
                self.hostRevision &+= 1
            }
            return
        }
        guard Self.requiresHostPageReload(previous: previous, next: threads) else { return }
        hostRevision &+= 1
    }

    nonisolated static func requiresHostPageReload(previous: [ThreadSummary]?, next: [ThreadSummary]?) -> Bool {
        guard let previous, let next, previous.count == next.count else { return true }
        for (lhs, rhs) in zip(previous, next) {
            if lhs == rhs { continue }
            guard lhs.id == rhs.id,
                  (lhs.status == .working || lhs.status == .waiting),
                  (rhs.status == .working || rhs.status == .waiting),
                  lhs.status == rhs.status,
                  lhs.runState == rhs.runState,
                  lhs.title == rhs.title,
                  lhs.projectName == rhs.projectName,
                  lhs.projectID == rhs.projectID,
                  lhs.projectTitle == rhs.projectTitle,
                  lhs.machineID == rhs.machineID,
                  lhs.unreadCount == rhs.unreadCount,
                  lhs.isPinned == rhs.isPinned,
                  lhs.isArchived == rhs.isArchived,
                  lhs.isOwnedAgent == rhs.isOwnedAgent,
                  lhs.providerID == rhs.providerID,
                  lhs.lineageParentThreadID == rhs.lineageParentThreadID,
                  lhs.lineageRelationship == rhs.lineageRelationship,
                  lhs.botSession == rhs.botSession else {
                return true
            }
        }
        return false
    }

    /// The page on hand belongs to another machine or query; RN shows an empty, pending page until the new one
    /// arrives (`useRustShellQueries.ts:443-450`).
    private var pageIsStale: Bool { pager.scope != pagerScope }

    private var pageLoading: Bool { pager.isPending || pageIsStale }

    /// A row action, a retry and pull to refresh ask for the page here, so what they changed skips the live interval.
    public func loadPage(fetch: ThreadListPager.Fetch) async {
        projectionPacer.noteInteraction()
        await reloadPage(fetch: fetch)
        projectionPacer.noteInteraction()
    }

    private func reloadPage(fetch: ThreadListPager.Fetch) async {
        let requestedKey = pageRequestKey
        let didCommit = await pager.load(scope: pagerScope, pageLimit: pageLimit, fetch: fetch)
        if didCommit,
           !Task.isCancelled,
           !pager.failed,
           pager.scope == pagerScope,
           requestedKey == pageRequestKey {
            lastLoadedPageRequestKey = requestedKey
        } else if pager.failed {
            lastLoadedPageRequestKey = nil
        }
    }

    /// Skips redundant host page reloads when returning from `< Back` and `pageRequestKey` has not
    /// changed since the last successful load, while waiting for any active pop settle window first.
    func loadPageIfNeeded(fetch: ThreadListPager.Fetch) async {
        await waitForBackTransitionSettleIfNeeded()
        guard !Task.isCancelled else { return }
        if !pager.failed,
           pager.scope == pagerScope,
           lastLoadedPageRequestKey == pageRequestKey {
            return
        }
        await reloadPage(fetch: fetch)
    }

    /// The threads the list partitions: the host page overlaid with fresher live `ThreadSummary` entries from
    /// `snapshot.threads` (so live `card_changed` status transitions like `idle` -> `working` render immediately
    /// without waiting for an async pager round-trip), plus browsing exemptions (held Priority rows, selected
    /// thread, queued sends, live active work, and foldable child threads of listed parents).
    public func listedThreads(snapshot: WorkspaceSnapshot?, selectedThreadID: String? = nil) -> [ThreadSummary] {
        let botIDs = snapshot.map { knownBotSessionThreadIDs(bots: $0.bots, threads: $0.threads) } ?? []
        return listedThreads(
            workspaceThreads: snapshot?.threads,
            selectedThreadID: selectedThreadID,
            knownBotSessionThreadIDs: botIDs
        )
    }

    /// Domain-sliced variant taking `workspace.threads` directly so `ThreadsTabView` never observes
    /// monolithic `workspace.snapshot`. Preserves FTS match snippets (`previewText`) while searching,
    /// defensively deduplicates relayed-vs-direct rows by canonical `(machineID, rawThreadID)`, and
    /// memoizes both the derived list and the live lookup index so repeated SwiftUI body reads are O(1).
    public func listedThreads(
        workspaceThreads: [ThreadSummary]?,
        selectedThreadID: String? = nil,
        knownBotSessionThreadIDs: Set<String> = []
    ) -> [ThreadSummary] {
        guard !pageIsStale, !pager.failed else { return [] }
        let isBrowsing = browsing
        let pagerThreads = pager.threads
        let pagerPending = pager.isPending
        let machineFilter = selectedMachineID
        let hidesBots = !appPreferences.document.resolvedShowGoatBotThreads
        let expandedGroups = preferences.expandedLaunchGroups
        let groupLimits = launchGroupLimits
        let routeCollapsed = selectedThreadID.flatMap { routeCollapsedLaunchGroupsBySelection[$0] } ?? []
        let fetchedRevision = fetchedLaunchChildrenRevision
        if let cached = cachedListedThreads,
           cached.pagerIsPending == pagerPending,
           cached.browsing == isBrowsing,
           cached.selectedMachineID == machineFilter,
           cached.selectedThreadID == selectedThreadID,
           cached.priorityHolds == priorityHolds,
           cached.lifecycleRevision == lifecycleRevision,
           cached.hidesGoatBotThreads == hidesBots,
           cached.knownBotSessionThreadIDs == knownBotSessionThreadIDs,
           cached.expandedLaunchGroups == expandedGroups,
           cached.launchGroupLimits == groupLimits,
           cached.routeCollapsed == routeCollapsed,
           cached.fetchedLaunchChildrenRevision == fetchedRevision,
           Self.sameArray(cached.pagerThreads, pagerThreads),
           Self.sameOptionalThreads(cached.workspaceThreads, workspaceThreads) {
            computedLauncherRollups = cached.launcherRollups
            return cached.result
        }
        perfListedThreadsComputeCount &+= 1

        func canonicalDedupKey(_ t: ThreadSummary) -> String {
            "\(t.machineID)\u{0000}\(HostScopedThreadID.rawThreadID(from: t.id))"
        }
        var seenCanonical = Set<String>()
        var listed: [ThreadSummary] = []
        listed.reserveCapacity(pagerThreads.count)
        for row in pagerThreads where seenCanonical.insert(canonicalDedupKey(row)).inserted {
            listed.append(row)
        }
        let fetchedChildren = Self.flattenFetchedLaunchChildren(fetchedLaunchChildrenByParentID)
        guard let liveThreads = workspaceThreads else {
            if isBrowsing && !fetchedChildren.isEmpty {
                let attached = ThreadListPartition.collectFoldableDescendants(
                    of: listed,
                    from: fetchedChildren,
                    lifecycle: lifecycle
                )
                for child in attached
                    where !child.isArchived
                        && child.sideChatOfThreadID == nil
                        && (!child.isHiddenLineageChild || ThreadListPartition.isActiveLocalSubagent(child, lifecycle: lifecycle))
                        && seenCanonical.insert(canonicalDedupKey(child)).inserted {
                    listed.append(child)
                }
            }
            computedLauncherRollups = [:]
            cachedListedThreads = ListedThreadsCacheEntry(
                pagerThreads: pagerThreads,
                workspaceThreads: nil,
                pagerIsPending: pagerPending,
                browsing: isBrowsing,
                selectedMachineID: machineFilter,
                selectedThreadID: selectedThreadID,
                priorityHolds: priorityHolds,
                lifecycleRevision: lifecycleRevision,
                hidesGoatBotThreads: hidesBots,
                knownBotSessionThreadIDs: knownBotSessionThreadIDs,
                expandedLaunchGroups: expandedGroups,
                launchGroupLimits: groupLimits,
                routeCollapsed: routeCollapsed,
                fetchedLaunchChildrenRevision: fetchedRevision,
                result: listed,
                launcherRollups: [:]
            )
            return listed
        }
        let liveIndex = liveLookupIndex(for: liveThreads)
        let projected = Self.computeListedThreadsWithRollups(
            pagerThreads: pagerThreads,
            workspaceThreads: liveThreads,
            liveIndex: liveIndex,
            pageIsStale: false,
            pagerFailed: false,
            pagerPending: pagerPending,
            isBrowsing: isBrowsing,
            machineFilter: machineFilter,
            selectedThreadID: selectedThreadID,
            priorityHolds: priorityHolds,
            lifecycle: lifecycle,
            hidesGoatBotThreads: hidesBots,
            knownBotSessionThreadIDs: knownBotSessionThreadIDs,
            expandedLaunchGroups: expandedGroups,
            launchGroupLimits: groupLimits,
            routeCollapsedLaunchGroups: routeCollapsed,
            fetchedLaunchChildren: fetchedChildren
        )
        computedLauncherRollups = projected.launcherRollups
        cachedListedThreads = ListedThreadsCacheEntry(
            pagerThreads: pagerThreads,
            workspaceThreads: liveThreads,
            pagerIsPending: pagerPending,
            browsing: isBrowsing,
            selectedMachineID: machineFilter,
            selectedThreadID: selectedThreadID,
            priorityHolds: priorityHolds,
            lifecycleRevision: lifecycleRevision,
            hidesGoatBotThreads: hidesBots,
            knownBotSessionThreadIDs: knownBotSessionThreadIDs,
            expandedLaunchGroups: expandedGroups,
            launchGroupLimits: groupLimits,
            routeCollapsed: routeCollapsed,
            fetchedLaunchChildrenRevision: fetchedRevision,
            result: projected.threads,
            launcherRollups: projected.launcherRollups
        )
        return projected.threads
    }

    nonisolated static func computeListedThreadsWithRollups(
        pagerThreads: [ThreadSummary],
        workspaceThreads: [ThreadSummary]?,
        liveIndex: LiveThreadsLookupIndex?,
        pageIsStale: Bool,
        pagerFailed: Bool,
        pagerPending: Bool,
        isBrowsing: Bool,
        machineFilter: String?,
        selectedThreadID: String?,
        priorityHolds: [String: Bool],
        lifecycle: ThreadListLifecycleSnapshot,
        hidesGoatBotThreads: Bool = false,
        knownBotSessionThreadIDs: Set<String> = [],
        expandedLaunchGroups: [String: Bool] = [:],
        launchGroupLimits: [String: Int] = [:],
        routeCollapsedLaunchGroups: Set<String> = [],
        fetchedLaunchChildren: [ThreadSummary] = []
    ) -> (threads: [ThreadSummary], launcherRollups: [String: ThreadLauncherCountRollup]) {
        guard !pageIsStale, !pagerFailed else { return ([], [:]) }
        func canonicalDedupKey(_ t: ThreadSummary) -> String {
            "\(t.machineID)\u{0000}\(HostScopedThreadID.rawThreadID(from: t.id))"
        }
        var seenCanonical = Set<String>()
        var listed: [ThreadSummary] = []
        listed.reserveCapacity(pagerThreads.count)
        for row in pagerThreads where seenCanonical.insert(canonicalDedupKey(row)).inserted {
            listed.append(row)
        }
        guard let liveThreads = workspaceThreads, let liveIndex else {
            if isBrowsing && !fetchedLaunchChildren.isEmpty {
                let attached = ThreadListPartition.collectFoldableDescendants(
                    of: listed,
                    from: fetchedLaunchChildren,
                    lifecycle: lifecycle
                )
                for child in attached
                    where !child.isArchived
                        && child.sideChatOfThreadID == nil
                        && (!child.isHiddenLineageChild || ThreadListPartition.isActiveLocalSubagent(child, lifecycle: lifecycle))
                        && seenCanonical.insert(canonicalDedupKey(child)).inserted {
                    listed.append(child)
                }
            }
            return (listed, [:])
        }
        var launcherRollups: [String: ThreadLauncherCountRollup] = [:]
        var queuedSendIDs = Set<String>()
        var needsInputIDs = Set<String>()
        if isBrowsing {
            for (id, life) in lifecycle.lifecycles {
                if life.hasQueuedSend { queuedSendIDs.insert(id) }
                if life.needsInput { needsInputIDs.insert(id) }
            }
        }
        if !listed.isEmpty && !liveIndex.indexByID.isEmpty {
            let preserveSearchSnippet = !isBrowsing
            listed = listed.compactMap { row -> ThreadSummary? in
                // Trust fresher live workspace card directly (matched by exact id OR canonical machine+rawID)
                // so live working <-> ready transitions beat stale paged rows without stale async lifecycle
                // re-promoting freshly finished threads or hijacking Working-shelf rows into Priority.
                guard let fresher = liveIndex.thread(matching: row) else {
                    return Self.reconcileUnindexedPagerRow(row, lifecycle: lifecycle)
                }
                if fresher.isArchived { return nil }
                if preserveSearchSnippet && !row.previewText.isEmpty && fresher.previewText != row.previewText {
                    return ThreadSummary(
                        id: fresher.id,
                        title: fresher.title,
                        projectName: fresher.projectName,
                        machineName: fresher.machineName,
                        previewText: row.previewText,
                        runState: fresher.runState,
                        unreadCount: fresher.unreadCount,
                        isPinned: fresher.isPinned,
                        isArchived: fresher.isArchived,
                        isOwnedAgent: fresher.isOwnedAgent,
                        machineID: fresher.machineID,
                        status: fresher.status,
                        projectID: fresher.projectID,
                        projectTitle: fresher.projectTitle,
                        projectWorkspaceRoot: fresher.projectWorkspaceRoot,
                        updatedAt: fresher.updatedAt,
                        lastPromptAt: fresher.lastPromptAt,
                        providerID: fresher.providerID,
                        botSession: fresher.botSession, botID: fresher.botID,
                        botWorkKind: fresher.botWorkKind,
                        launchedBy: fresher.launchedBy,
                        launchedByVia: fresher.launchedByVia,
                        launchedByEnvironmentID: fresher.launchedByEnvironmentID,
                        lineageParentThreadID: fresher.lineageParentThreadID,
                        lineageRelationship: fresher.lineageRelationship,
                        sideChatOfThreadID: fresher.sideChatOfThreadID,
                        parentThreadID: fresher.parentThreadID,
                        launchOrigin: fresher.launchOrigin,
                        organizedParent: fresher.organizedParent,
                        childCounts: fresher.childCounts
                    )
                }
                return fresher
            }
        }
        if isBrowsing {
            var seen = Set(listed.map(\.id))
            func matchesScope(_ thread: ThreadSummary) -> Bool {
                !thread.isArchived && (machineFilter == nil || thread.machineID == machineFilter)
            }
            func appendCandidate(_ thread: ThreadSummary) {
                guard matchesScope(thread),
                      thread.isVisibleBrowseRoot(inMachineID: machineFilter),
                      seen.insert(thread.id).inserted,
                      seenCanonical.insert(canonicalDedupKey(thread)).inserted else { return }
                listed.append(thread)
            }
            func orderedLookup(_ ids: some Sequence<String>) -> [ThreadSummary] {
                ids.compactMap { id -> (Int, ThreadSummary)? in
                    guard let pos = liveIndex.indexByID[id] else { return nil }
                    return (pos, liveIndex.sourceThreads[pos])
                }
                .sorted { $0.0 < $1.0 }
                .map(\.1)
            }
            for thread in orderedLookup(priorityHolds.keys) {
                appendCandidate(thread)
            }
            if let selectedThreadID, let selected = liveIndex.thread(for: selectedThreadID) {
                appendCandidate(selected)
            }
            for thread in orderedLookup(queuedSendIDs) {
                appendCandidate(thread)
            }

            // O(activeChildren) launcher rescue using pre-indexed `nonRootActiveChildIndices` +
            // `needsInputIDs` + `queuedSendIDs` + `selectedThreadID` (ZERO extra 9,630-entry hash maps!).
            var childIndicesToRescue: [Int] = liveIndex.nonRootActiveChildIndices
            var seenChildOffsets = Set(childIndicesToRescue)
            for id in needsInputIDs {
                if let pos = liveIndex.indexByID[id], !liveIndex.sourceThreads[pos].isArchived,
                   !liveIndex.sourceThreads[pos].isTopLevelRoot, seenChildOffsets.insert(pos).inserted {
                    childIndicesToRescue.append(pos)
                }
            }
            for id in queuedSendIDs {
                if let pos = liveIndex.indexByID[id], !liveIndex.sourceThreads[pos].isArchived,
                   !liveIndex.sourceThreads[pos].isTopLevelRoot, seenChildOffsets.insert(pos).inserted {
                    childIndicesToRescue.append(pos)
                }
            }
            if let selectedThreadID, let pos = liveIndex.indexByID[selectedThreadID],
               !liveIndex.sourceThreads[pos].isArchived, !liveIndex.sourceThreads[pos].isTopLevelRoot,
               seenChildOffsets.insert(pos).inserted {
                childIndicesToRescue.append(pos)
            }
            for childOffset in childIndicesToRescue {
                let child = liveIndex.sourceThreads[childOffset]
                if let machineFilter, child.machineID == machineFilter, child.isVisibleBrowseRoot(inMachineID: machineFilter) {
                    if seen.insert(child.id).inserted && seenCanonical.insert(canonicalDedupKey(child)).inserted {
                        listed.append(child)
                    }
                    continue
                }
                if let launcher = liveIndex.rootLauncher(for: child),
                   (machineFilter == nil || launcher.machineID == machineFilter),
                   seen.insert(launcher.id).inserted,
                   seenCanonical.insert(canonicalDedupKey(launcher)).inserted {
                    listed.append(launcher)
                }
            }

            if !pagerPending || !pagerThreads.isEmpty {
                for offset in liveIndex.activeNonArchivedIndices {
                    appendCandidate(liveIndex.sourceThreads[offset])
                }
                // Resolve missing launcher parents in O(depth) via `liveIndex.foldableAncestors` when
                // all listed rows are indexed (fallback to full scan only if unindexed pager rows exist).
                let allListedIndexed = listed.allSatisfy { liveIndex.liveCandidateIDs.contains($0.id) }
                let ancestors = allListedIndexed
                    ? liveIndex.foldableAncestors(of: listed, allowedMachineID: machineFilter)
                    : ThreadListPartition.collectFoldableAncestors(
                        of: listed,
                        from: liveThreads,
                        allowedMachineID: machineFilter
                    )
                for parent in ancestors
                    where seen.insert(parent.id).inserted && seenCanonical.insert(canonicalDedupKey(parent)).inserted {
                    listed.append(parent)
                }
                // C-Gate R1 P0-1 + P2-3: Exclude hidden GOAT Bot threads from rollups/lazy materialization
                // AND always run `lazyFoldableDescendants` for indexed roots so a single unindexed page-2 row
                // never disables lazy 8/25 caps for the entire list!
                let effectiveBotSessionIDs = knownBotSessionThreadIDs.union(liveIndex.botSessionThreadIDs)
                let runningBots = ThreadGoatBotVisibility.runningBotCodingThreads(in: liveThreads, lifecycle: lifecycle, machineID: machineFilter)
                let hiddenBotIDs = ThreadGoatBotVisibility.hiddenBotThreadIDs(
                    in: liveThreads,
                    knownBotSessionThreadIDs: effectiveBotSessionIDs,
                    hidesObservationThreads: hidesGoatBotThreads,
                    foldedBotThreadIDs: Set(runningBots.map(\.id))
                )
                let indexedRoots = listed.filter { liveIndex.liveCandidateIDs.contains($0.id) }
                let unindexedRoots = listed.filter { !liveIndex.liveCandidateIDs.contains($0.id) }
                var descendants: [ThreadSummary] = []
                if !indexedRoots.isEmpty {
                    let lazy = liveIndex.lazyFoldableDescendants(
                        of: indexedRoots,
                        expandedLaunchGroups: expandedLaunchGroups,
                        launchGroupLimits: launchGroupLimits,
                        routeCollapsedLaunchGroups: routeCollapsedLaunchGroups,
                        selectedThreadID: selectedThreadID,
                        lifecycle: lifecycle,
                        hiddenThreadIDs: hiddenBotIDs
                    )
                    descendants = lazy.descendants
                    launcherRollups = lazy.rollups
                }
                if !unindexedRoots.isEmpty {
                    let fallback = ThreadListPartition.collectFoldableDescendants(
                        of: unindexedRoots,
                        from: liveThreads,
                        lifecycle: lifecycle
                    )
                        .filter {
                            (!$0.isHiddenLineageChild || ThreadListPartition.isActiveLocalSubagent($0, lifecycle: lifecycle))
                                && !hiddenBotIDs.contains($0.id)
                        }
                    descendants.append(contentsOf: fallback)
                }
                for child in descendants
                    where seen.insert(child.id).inserted && seenCanonical.insert(canonicalDedupKey(child)).inserted {
                    listed.append(child)
                }
                // Merge lazily-fetched launch children (for depth 1/2/3+ parents whose children were
                // held back by host paging or not yet in `workspaceThreads`), reconciling against
                // fresher `liveIndex` rows and attaching ONLY descendants of currently listed parents
                // so finished/archived subagents never resurrect and orphaned rows never leak (C-Gate R1 P1-2).
                if !fetchedLaunchChildren.isEmpty {
                    let reconciledCandidates: [ThreadSummary] = fetchedLaunchChildren.compactMap { cached in
                        let current = liveIndex.thread(for: cached.id) ?? cached
                        guard !current.isArchived,
                              current.sideChatOfThreadID == nil,
                              (!current.isHiddenLineageChild || ThreadListPartition.isActiveLocalSubagent(current, lifecycle: lifecycle)),
                              !hiddenBotIDs.contains(current.id) else {
                            return nil
                        }
                        return current
                    }
                    if !reconciledCandidates.isEmpty {
                        let attached = ThreadListPartition.collectFoldableDescendants(
                            of: listed,
                            from: reconciledCandidates,
                            lifecycle: lifecycle
                        )
                        for child in attached
                            where seen.insert(child.id).inserted && seenCanonical.insert(canonicalDedupKey(child)).inserted {
                            listed.append(child)
                        }
                    }
                }
                // The bots fold draws these, whoever launched them; the partition keeps them out of the rows.
                for bot in runningBots where seen.insert(bot.id).inserted && seenCanonical.insert(canonicalDedupKey(bot)).inserted {
                    listed.append(bot)
                }
            }
        }
        return (listed, launcherRollups)
    }

    /// Fallback for stale pager rows absent from `liveIndex` (e.g. cold page-2/pinned rows before live
    /// card delivery): promotes `.input` (always Priority rank 0) without re-promoting finished live cards
    /// or hijacking Working-shelf rows (`status == .ready && lifecycle.isWorking`) out of the Working shelf.
    nonisolated static func reconcileUnindexedPagerRow(
        _ thread: ThreadSummary,
        lifecycle: ThreadListLifecycleSnapshot
    ) -> ThreadSummary {
        guard thread.status == .ready, !lifecycle.lifecycles.isEmpty else { return thread }
        let life: ThreadListLifecycle
        if let exact = lifecycle.lifecycles[thread.id] {
            life = exact
        } else {
            let scoped = HostScopedThreadID.format(
                environmentID: thread.machineID,
                threadID: HostScopedThreadID.rawThreadID(from: thread.id)
            )
            guard let matched = lifecycle.lifecycles[scoped] else { return thread }
            life = matched
        }
        guard life.needsInput else { return thread }
        return ThreadSummary(
            id: thread.id,
            title: thread.title,
            projectName: thread.projectName,
            machineName: thread.machineName,
            previewText: thread.previewText,
            runState: .needsApproval,
            unreadCount: thread.unreadCount,
            isPinned: thread.isPinned,
            isArchived: thread.isArchived,
            isOwnedAgent: thread.isOwnedAgent,
            machineID: thread.machineID,
            status: .input,
            projectID: thread.projectID,
            projectTitle: thread.projectTitle,
            projectWorkspaceRoot: thread.projectWorkspaceRoot,
            updatedAt: thread.updatedAt,
            lastPromptAt: thread.lastPromptAt,
            providerID: thread.providerID,
            botSession: thread.botSession, botID: thread.botID,
            botWorkKind: thread.botWorkKind,
            launchedBy: thread.launchedBy,
            launchedByVia: thread.launchedByVia,
            launchedByEnvironmentID: thread.launchedByEnvironmentID,
            lineageParentThreadID: thread.lineageParentThreadID,
            lineageRelationship: thread.lineageRelationship,
            sideChatOfThreadID: thread.sideChatOfThreadID,
            parentThreadID: thread.parentThreadID,
            launchOrigin: thread.launchOrigin,
            organizedParent: thread.organizedParent,
            childCounts: thread.childCounts
        )
    }

    private var trimmedSearch: String { searchQuery.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var browsing: Bool {
        !isSearchPresented || trimmedSearch.isEmpty
    }

    /// RN search `loading` and `failed` (`usePagedThreadList.ts:247-250`): the host search page.
    public var isSearchPending: Bool { !browsing && pageLoading }
    public var searchFailed: Bool { !browsing && !pageIsStale && pager.failed }

    /// RN `less`: browsing past page 1.
    public var showLessAvailable: Bool {
        browsing && pageLimit > ThreadListPartition.previewCount
    }

    /// RN `canPage` and `hidden` (`usePagedThreadList.ts:214-232`). A failed host page reads "Load failed · Retry"
    /// so the list never sits empty without a way back.
    public func paging(layout: ThreadListLayout) -> ThreadListPaging? {
        guard browsing else {
            // Search pages only the host's matches (RN `usePagedThreadList.ts:244-257`).
            let failed = !pageIsStale && pager.failed
            let unloaded = pageIsStale ? 0 : pager.unloadedCount
            let unknownMore = !pageIsStale && pager.hasUnknownMore
            let offersMore = unloaded > 0 || unknownMore || pageLoading || failed
            guard offersMore else { return nil }
            return ThreadListPaging(
                hidden: unloaded,
                loading: pageLoading,
                failed: failed,
                canShowLess: false,
                offersMore: true,
                hasUnknownMore: unknownMore
            )
        }
        let expanded = preferences.shelves.settledShelfExpanded
        let failed = !pageIsStale && pager.failed
        let unloaded = pageIsStale ? 0 : pager.unloadedCount
        let unknownMore = !pageIsStale && pager.hasUnknownMore
        let canPage = expanded || layout.idleCount > 0 || layout.settledCount == 0 || unloaded > 0 || unknownMore
        let hidden = layout.hiddenIdleCount + (expanded ? layout.hiddenSettledCount : 0) + unloaded
        let offersMore = canPage && (hidden > 0 || unknownMore || pageLoading || failed)
        guard offersMore || showLessAvailable else { return nil }
        return ThreadListPaging(
            hidden: hidden,
            loading: pageLoading,
            failed: failed,
            canShowLess: showLessAvailable,
            offersMore: offersMore,
            hasUnknownMore: unknownMore
        )
    }

    /// RN `more`: a failed page is asked for again; otherwise 20 more window rows and 50 more host rows. Search asks
    /// only for 50 more host rows (RN `moreTitles`).
    public func showMore() {
        guard !pageLoading else { return }
        if pager.failed {
            reloadToken &+= 1
            return
        }
        guard browsing else {
            if pager.hasMore { pager.growBudget() }
            return
        }
        if pager.hasMore { pager.growBudget() }
        pageLimit += ThreadListPartition.pageCount
    }

    public func showLess() {
        pageLimit = ThreadListPartition.previewCount
    }

    /// RN `hasAnyThreads` (`HomeScreen.tsx:775-778`): any thread at all, a settled row, or a page to load.
    public func hasAnyThreads(layout: ThreadListLayout, snapshot: WorkspaceSnapshot) -> Bool {
        let knownBotSessionIDs = Set(snapshot.bots.compactMap(\.activeThreadID))
        return hasAnyThreads(layout: layout, threads: snapshot.threads, knownBotSessionThreadIDs: knownBotSessionIDs)
    }

    public func hasAnyThreads(
        layout: ThreadListLayout,
        threads: [ThreadSummary],
        knownBotSessionThreadIDs: Set<String> = []
    ) -> Bool {
        if layout.hasAnyThreads || !layout.runningBotThreads.isEmpty || layout.settledCount > 0
            || paging(layout: layout)?.offersMore == true {
            return true
        }
        let hidesBots = !appPreferences.document.resolvedShowGoatBotThreads
        let hiddenBotIDs = ThreadGoatBotVisibility.hiddenBotThreadIDs(
            in: threads,
            knownBotSessionThreadIDs: knownBotSessionThreadIDs,
            hidesObservationThreads: hidesBots,
            foldedBotThreadIDs: Set(layout.runningBotThreads.map(\.id))
        )
        return threads.contains { thread in
            !thread.isArchived
                && thread.sideChatOfThreadID == nil
                && !hiddenBotIDs.contains(thread.id)
        }
    }
}
