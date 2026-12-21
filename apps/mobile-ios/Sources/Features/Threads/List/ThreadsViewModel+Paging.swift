import Foundation

/// Host paging of the Threads list (R7-07, RN `usePagedThreadList.ts:80-262`).
extension ThreadsViewModel {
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
    /// monolithic `workspace.snapshot`. Preserves FTS match snippets (`previewText`) while searching
    /// and defensively deduplicates relayed-vs-direct rows by canonical `(machineID, rawThreadID)`.
    public func listedThreads(workspaceThreads: [ThreadSummary]?, selectedThreadID: String? = nil) -> [ThreadSummary] {
        guard !pageIsStale, !pager.failed else { return [] }
        func canonicalDedupKey(_ t: ThreadSummary) -> String {
            "\(t.machineID)\u{0000}\(HostScopedThreadID.rawThreadID(from: t.id))"
        }
        var seenCanonical = Set<String>()
        var listed: [ThreadSummary] = []
        listed.reserveCapacity(pager.threads.count)
        for row in pager.threads where seenCanonical.insert(canonicalDedupKey(row)).inserted {
            listed.append(row)
        }
        guard let liveThreads = workspaceThreads else { return listed }
        let liveByID = Dictionary(
            liveThreads.map { ($0.id, $0) },
            uniquingKeysWith: { first, _ in first }
        )
        // Overlay fresher live ThreadSummary values in-place (O(N)) so Working/NeedsYou/Unread/ChildCounts
        // update on the very same frame `workspace.threads` changes. While searching (`!browsing`),
        // preserve the server FTS match snippet in `row.previewText` instead of clobbering it with `latestAnswerExcerpt`.
        if !listed.isEmpty && !liveByID.isEmpty {
            let preserveSearchSnippet = !browsing
            listed = listed.compactMap { row -> ThreadSummary? in
                guard let fresher = liveByID[row.id] else { return row }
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
        guard browsing else { return listed }
        var seen = Set(listed.map(\.id))
        let allNonArchived = liveThreads.filter { !$0.isArchived }
        let machineID = selectedMachineID
        let candidates = allNonArchived.filter { thread in
            machineID == nil || thread.machineID == machineID
        }
        func add(where include: (ThreadSummary) -> Bool) {
            for thread in candidates
                where include(thread)
                    && seen.insert(thread.id).inserted
                    && seenCanonical.insert(canonicalDedupKey(thread)).inserted {
                listed.append(thread)
            }
        }
        add { $0.isVisibleBrowseRoot(inMachineID: machineID) && priorityHolds[$0.id] != nil }
        if let selectedThreadID { add { $0.isVisibleBrowseRoot(inMachineID: machineID) && $0.id == selectedThreadID } }
        add { $0.isVisibleBrowseRoot(inMachineID: machineID) && lifecycle.lifecycle(for: $0.id).hasQueuedSend }

        // Scan ALL non-archived `snapshot.threads` when rescuing quiet top-level parent launchers belonging
        // to `selectedMachineID` whose local or remote folded child is running, needs approval, selected,
        // or has a queued send, so active child work is never orphaned off page 1.
        let childrenNeedingLauncher = allNonArchived.filter { thread in
            guard !thread.isTopLevelRoot else { return false }
            let life = lifecycle.lifecycle(for: thread.id)
            return thread.runState == .running
                || thread.runState == .needsApproval
                || life.needsInput
                || life.hasQueuedSend
                || (selectedThreadID != nil && thread.id == selectedThreadID)
        }
        if !childrenNeedingLauncher.isEmpty {
            var byID: [String: ThreadSummary] = [:]
            var byScopedKey: [String: ThreadSummary] = [:]
            byID.reserveCapacity(allNonArchived.count)
            byScopedKey.reserveCapacity(allNonArchived.count)
            for thread in allNonArchived {
                byID[thread.id] = thread
                let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
                byScopedKey[HostScopedThreadID.format(environmentID: thread.machineID, threadID: rawID)] = thread
            }
            for child in childrenNeedingLauncher {
                if let machineID, child.machineID == machineID, child.isVisibleBrowseRoot(inMachineID: machineID) {
                    if seen.insert(child.id).inserted && seenCanonical.insert(canonicalDedupKey(child)).inserted {
                        listed.append(child)
                    }
                    continue
                }
                if let launcher = ThreadSummary.rootLauncher(for: child, byID: byID, byScopedKey: byScopedKey),
                   (machineID == nil || launcher.machineID == machineID),
                   seen.insert(launcher.id).inserted,
                   seenCanonical.insert(canonicalDedupKey(launcher)).inserted {
                    listed.append(launcher)
                }
            }
        }
        // Only overlay new live active/child cards once the host page has hydrated at least one row
        // (or when the host page finished non-pending with empty/partial data), preserving fail-closed tests.
        if !pager.isPending || !pager.threads.isEmpty {
            add { $0.isVisibleBrowseRoot(inMachineID: machineID) && [.approval, .input, .working, .waiting].contains($0.status) }
            // C-Gate P1-2: resolve only foldable descendants whose ancestor is already in `listed`
            // (spanning machines so cross-machine children stay attached to their launcher when a
            // machine filter is active, without injecting orphaned/detached children past pagination).
            let descendants = ThreadListPartition.collectFoldableDescendants(of: listed, from: liveThreads)
            for child in descendants
                where seen.insert(child.id).inserted && seenCanonical.insert(canonicalDedupKey(child)).inserted {
                listed.append(child)
            }
        }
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
        let hidesBots = !appPreferences.document.resolvedShowGoatBotThreads
        let hiddenBotIDs = ThreadGoatBotVisibility.hiddenBotThreadIDs(
            in: threads,
            knownBotSessionThreadIDs: knownBotSessionThreadIDs,
            hidesObservationThreads: hidesBots,
            foldedBotThreadIDs: Set(layout.runningBotThreads.map(\.id))
        )
        let listable = threads.contains { thread in
            !thread.isArchived
                && thread.sideChatOfThreadID == nil
                && !hiddenBotIDs.contains(thread.id)
        }
        return layout.hasAnyThreads || !layout.runningBotThreads.isEmpty || listable || layout.settledCount > 0
            || paging(layout: layout)?.offersMore == true
    }
}
