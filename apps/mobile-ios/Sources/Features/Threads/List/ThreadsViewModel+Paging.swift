import Foundation

/// Host paging of the Threads list (R7-07, RN `usePagedThreadList.ts:80-262`).
extension ThreadsViewModel {
    /// Frozen presentation snapshot reused while the Threads tab is hidden/backgrounded so
    /// `WorkspaceRetainedSlots` preserves scroll position with zero background body recomputation.
    struct ActiveRenderSnapshot {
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

    /// Cached O(1) lookup & parent-child folding index built once per `workspaceThreads` snapshot,
    /// avoiding O(9,622) dictionary & `ThreadLookupIndex` rebuilds on every SwiftUI body evaluation
    /// without duplicating `ThreadSummary` structs in a secondary dictionary.
    struct LiveThreadsLookupIndex {
        let sourceThreads: [ThreadSummary]
        let indexByID: [String: Int]
        let activeNonArchived: [ThreadSummary]
        let liveCandidateIDs: Set<String>
        let childrenByParentID: [String: [ThreadSummary]]

        init(threads: [ThreadSummary]) {
            self.sourceThreads = threads
            var idxMap: [String: Int] = [:]
            idxMap.reserveCapacity(threads.count)
            var active: [ThreadSummary] = []
            var liveCandidates: [ThreadSummary] = []
            liveCandidates.reserveCapacity(threads.count)
            var candidateIDs = Set<String>()
            candidateIDs.reserveCapacity(threads.count)

            for (offset, thread) in threads.enumerated() {
                if idxMap[thread.id] == nil {
                    idxMap[thread.id] = offset
                }
                if !thread.isArchived {
                    if [.approval, .input, .working, .waiting].contains(thread.status) {
                        active.append(thread)
                    }
                    if thread.sideChatOfThreadID == nil {
                        liveCandidates.append(thread)
                        candidateIDs.insert(thread.id)
                    }
                }
            }
            self.indexByID = idxMap
            self.activeNonArchived = active
            self.liveCandidateIDs = candidateIDs

            // Precompute parent -> foldable children adjacency using ThreadListPartition's exact lookup index.
            let lookup = ThreadListPartition.ThreadLookupIndex(liveCandidates)
            var childrenMap: [String: [ThreadSummary]] = [:]
            for thread in liveCandidates {
                if let parentID = lookup.resolveCandidateParentID(for: thread) {
                    childrenMap[parentID, default: []].append(thread)
                }
            }
            self.childrenByParentID = childrenMap
        }

        func thread(for id: String) -> ThreadSummary? {
            indexByID[id].map { sourceThreads[$0] }
        }

        func foldableDescendants(of roots: [ThreadSummary]) -> [ThreadSummary] {
            guard !roots.isEmpty, !childrenByParentID.isEmpty else { return [] }
            var known = Set<String>()
            known.reserveCapacity(roots.count)
            var queue: [String] = []
            queue.reserveCapacity(roots.count)
            for root in roots where known.insert(root.id).inserted {
                queue.append(root.id)
            }
            var result: [ThreadSummary] = []
            var cursor = 0
            while cursor < queue.count {
                let parentID = queue[cursor]
                cursor += 1
                for child in childrenByParentID[parentID] ?? [] where known.insert(child.id).inserted {
                    result.append(child)
                    queue.append(child.id)
                }
            }
            return result
        }
    }

    struct ListedThreadsCacheEntry {
        let pagerThreads: [ThreadSummary]
        let workspaceThreads: [ThreadSummary]?
        let pagerIsPending: Bool
        let browsing: Bool
        let selectedMachineID: String?
        let selectedThreadID: String?
        let priorityHolds: [String: Bool]
        let queuedSendIDs: Set<String>
        let needsInputIDs: Set<String>
        let result: [ThreadSummary]
    }

    /// O(1) CoW-buffer-identity fast path for retained Swift arrays (safe because the cache retains
    /// `lhs`, preventing in-place CoW mutation of its backing buffer), falling back to `==`.
    static func sameArray<T: Equatable>(_ lhs: [T], _ rhs: [T]) -> Bool {
        guard lhs.count == rhs.count else { return false }
        if lhs.isEmpty { return true }
        let sameBuffer = lhs.withUnsafeBufferPointer { lBuf in
            rhs.withUnsafeBufferPointer { rBuf in
                lBuf.baseAddress != nil && lBuf.baseAddress == rBuf.baseAddress
            }
        }
        return sameBuffer || lhs == rhs
    }

    private static func sameOptionalThreads(_ lhs: [ThreadSummary]?, _ rhs: [ThreadSummary]?) -> Bool {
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
    /// unrelated bots/inbox/machines updates never trigger pager checks.
    public func noteWorkspaceThreads(_ threads: [ThreadSummary]?) {
        guard threads != workspaceThreads else { return }
        let previous = workspaceThreads
        workspaceThreads = threads
        guard Self.requiresHostPageReload(previous: previous, next: threads) else { return }
        guard isTabActive else {
            pendingWorkspaceRefreshOnActivate = true
            return
        }
        hostRevision &+= 1
    }

    private static func requiresHostPageReload(previous: [ThreadSummary]?, next: [ThreadSummary]?) -> Bool {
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

    public func loadPage(fetch: ThreadListPager.Fetch) async {
        await pager.load(scope: pagerScope, pageLimit: pageLimit, fetch: fetch)
    }

    /// The threads the list partitions: the host page overlaid with fresher live `ThreadSummary` entries from
    /// `snapshot.threads` (so live `card_changed` status transitions like `idle` -> `working` render immediately
    /// without waiting for an async pager round-trip), plus browsing exemptions (held Priority rows, selected
    /// thread, queued sends, live active work, and foldable child threads of listed parents).
    public func listedThreads(snapshot: WorkspaceSnapshot?, selectedThreadID: String? = nil) -> [ThreadSummary] {
        listedThreads(workspaceThreads: snapshot?.threads, selectedThreadID: selectedThreadID)
    }

    /// Domain-sliced variant taking `workspace.threads` directly so `ThreadsTabView` never observes
    /// monolithic `workspace.snapshot`. Preserves FTS match snippets (`previewText`) while searching,
    /// defensively deduplicates relayed-vs-direct rows by canonical `(machineID, rawThreadID)`, and
    /// memoizes both the derived list and the live lookup index so repeated SwiftUI body reads are O(1).
    public func listedThreads(workspaceThreads: [ThreadSummary]?, selectedThreadID: String? = nil) -> [ThreadSummary] {
        guard !pageIsStale, !pager.failed else { return [] }
        let isBrowsing = browsing
        let pagerThreads = pager.threads
        let pagerPending = pager.isPending
        let machineFilter = selectedMachineID
        var queuedSendIDs = Set<String>()
        var needsInputIDs = Set<String>()
        if isBrowsing {
            for (id, life) in lifecycle.lifecycles {
                if life.hasQueuedSend { queuedSendIDs.insert(id) }
                if life.needsInput { needsInputIDs.insert(id) }
            }
        }
        if let cached = cachedListedThreads,
           cached.pagerIsPending == pagerPending,
           cached.browsing == isBrowsing,
           cached.selectedMachineID == machineFilter,
           cached.selectedThreadID == selectedThreadID,
           cached.priorityHolds == priorityHolds,
           cached.queuedSendIDs == queuedSendIDs,
           cached.needsInputIDs == needsInputIDs,
           Self.sameArray(cached.pagerThreads, pagerThreads),
           Self.sameOptionalThreads(cached.workspaceThreads, workspaceThreads) {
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
        guard let liveThreads = workspaceThreads else {
            cachedListedThreads = ListedThreadsCacheEntry(
                pagerThreads: pagerThreads,
                workspaceThreads: nil,
                pagerIsPending: pagerPending,
                browsing: isBrowsing,
                selectedMachineID: machineFilter,
                selectedThreadID: selectedThreadID,
                priorityHolds: priorityHolds,
                queuedSendIDs: queuedSendIDs,
                needsInputIDs: needsInputIDs,
                result: listed
            )
            return listed
        }
        let liveIndex = liveLookupIndex(for: liveThreads)
        // Overlay fresher live ThreadSummary values in-place (O(P)) so Working/NeedsYou/Unread/ChildCounts
        // update on the very same frame `workspace.threads` changes. While searching (`!browsing`),
        // preserve the server FTS match snippet in `row.previewText` instead of clobbering it with `latestAnswerExcerpt`.
        if !listed.isEmpty && !liveIndex.indexByID.isEmpty {
            let preserveSearchSnippet = !isBrowsing
            listed = listed.compactMap { row -> ThreadSummary? in
                guard let fresher = liveIndex.thread(for: row.id) else { return row }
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
                        providerID: fresher.providerID,
                        botSession: fresher.botSession,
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

            // Scan ALL non-archived `workspaceThreads` when rescuing quiet top-level parent launchers belonging
            // to `selectedMachineID` whose local or remote folded child is running, needs approval, selected,
            // or has a queued send, so active child work is never orphaned off page 1 (#6838).
            let childrenNeedingLauncher = liveThreads.filter { thread in
                guard !thread.isArchived, !thread.isTopLevelRoot else { return false }
                return thread.runState == .running
                    || thread.runState == .needsApproval
                    || needsInputIDs.contains(thread.id)
                    || queuedSendIDs.contains(thread.id)
                    || (selectedThreadID != nil && thread.id == selectedThreadID)
            }
            if !childrenNeedingLauncher.isEmpty {
                var byID: [String: ThreadSummary] = [:]
                var byScopedKey: [String: ThreadSummary] = [:]
                byID.reserveCapacity(liveThreads.count)
                byScopedKey.reserveCapacity(liveThreads.count)
                for thread in liveThreads where !thread.isArchived {
                    byID[thread.id] = thread
                    let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
                    byScopedKey[HostScopedThreadID.format(environmentID: thread.machineID, threadID: rawID)] = thread
                }
                for child in childrenNeedingLauncher {
                    if let machineFilter, child.machineID == machineFilter, child.isVisibleBrowseRoot(inMachineID: machineFilter) {
                        if seen.insert(child.id).inserted && seenCanonical.insert(canonicalDedupKey(child)).inserted {
                            listed.append(child)
                        }
                        continue
                    }
                    if let launcher = ThreadSummary.rootLauncher(for: child, byID: byID, byScopedKey: byScopedKey),
                       (machineFilter == nil || launcher.machineID == machineFilter),
                       seen.insert(launcher.id).inserted,
                       seenCanonical.insert(canonicalDedupKey(launcher)).inserted {
                        listed.append(launcher)
                    }
                }
            }

            // Only overlay new live active/child cards once the host page has hydrated at least one row
            // (or when the host page finished non-pending with empty/partial data), preserving fail-closed tests.
            if !pagerPending || !pagerThreads.isEmpty {
                for thread in liveIndex.activeNonArchived {
                    appendCandidate(thread)
                }
                // Pull in missing launcher parents for any listed child lane so cross-host children ALWAYS
                // fold under their parent (lifting the parent into Priority) instead of leaking as orphans.
                let ancestors = ThreadListPartition.collectFoldableAncestors(
                    of: listed,
                    from: liveThreads,
                    allowedMachineID: machineFilter
                )
                for parent in ancestors
                    where seen.insert(parent.id).inserted && seenCanonical.insert(canonicalDedupKey(parent)).inserted {
                    listed.append(parent)
                }
                // C-Gate P1-2: resolve only foldable descendants whose ancestor is already in `listed`
                // (spanning machines so cross-machine children stay attached to their launcher when a
                // machine filter is active, without injecting orphaned/detached children past pagination).
                let allRootsIndexed = listed.allSatisfy { liveIndex.liveCandidateIDs.contains($0.id) }
                let descendants = allRootsIndexed
                    ? liveIndex.foldableDescendants(of: listed)
                    : ThreadListPartition.collectFoldableDescendants(of: listed, from: liveThreads)
                for child in descendants
                    where seen.insert(child.id).inserted && seenCanonical.insert(canonicalDedupKey(child)).inserted {
                    listed.append(child)
                }
            }
        }
        cachedListedThreads = ListedThreadsCacheEntry(
            pagerThreads: pagerThreads,
            workspaceThreads: liveThreads,
            pagerIsPending: pagerPending,
            browsing: isBrowsing,
            selectedMachineID: machineFilter,
            selectedThreadID: selectedThreadID,
            priorityHolds: priorityHolds,
            queuedSendIDs: queuedSendIDs,
            needsInputIDs: needsInputIDs,
            result: listed
        )
        return listed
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
