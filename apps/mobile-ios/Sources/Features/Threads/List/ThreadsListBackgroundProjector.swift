import Foundation

struct ThreadsBackgroundProjectionKey: Equatable, Sendable {
    let workspaceThreadsRevision: UInt64
    let workspaceThreadsCount: Int
    let pagerThreadsRevision: UInt64
    let machines: [MachineSummary]
    let bots: [BotRosterItem]
    let pagerIsPending: Bool
    let pagerFailed: Bool
    let pagerScope: ThreadListPager.Scope?
    let isSearchPresented: Bool
    let searchQuery: String
    let selectedMachineID: String?
    let selectedProjectName: String?
    let showsTerminals: Bool
    let selectedThreadID: String?
    let shelves: ThreadListShelfPreferences
    let priorityHolds: [String: Bool]
    let hidesGoatBotThreads: Bool
    let pageLimit: Int
    let expandedLaunchGroups: [String: Bool]
    let launchGroupLimits: [String: Int]
    let routeCollapsed: Set<String>
    let launchPages: [String: ThreadLaunchPageTarget]
    let explicitLauncherRollups: [String: ThreadLauncherCountRollup]
    let fetchedLaunchChildrenRevision: UInt64
    let loadingLaunchGroupParentIDs: Set<String>
    let failedLaunchGroupParentIDs: Set<String>
    let projectRepositoryCatalog: ThreadProjectRepositoryCatalog
    let clockTick: UInt64
    let lifecycleRevision: UInt64
}

/// Serial off-`@MainActor` projector building `LiveThreadsLookupIndex`, `listedThreads`,
/// `botSessionIDs`, `projectOptions`, and `ThreadListLayout` for large (9,630-card) fleets
/// inside an `autoreleasepool` so neither `< Back` nor live 21-host updates ever freeze `@MainActor`.
final class ThreadsListBackgroundProjector: @unchecked Sendable {
    struct Request: Sendable {
        let key: ThreadsBackgroundProjectionKey
        let workspaceThreads: [ThreadSummary]?
        let pagerThreads: [ThreadSummary]
        let machines: [MachineSummary]
        let bots: [BotRosterItem]
        let lifecycle: ThreadListLifecycleSnapshot
        let pagerIsPending: Bool
        let pagerFailed: Bool
        let pageIsStale: Bool
        let browsing: Bool
        let searchQuery: String
        let selectedMachineID: String?
        let selectedProjectName: String?
        let showsTerminals: Bool
        let selectedThreadID: String?
        let shelves: ThreadListShelfPreferences
        let priorityHolds: [String: Bool]
        let hidesGoatBotThreads: Bool
        let pageLimit: Int
        let expandedLaunchGroups: [String: Bool]
        let launchGroupLimits: [String: Int]
        let routeCollapsed: Set<String>
        let launchPages: [String: ThreadLaunchPageTarget]
        let explicitLauncherRollups: [String: ThreadLauncherCountRollup]
        let fetchedLaunchChildren: [ThreadSummary]
        let loadingLaunchGroupParentIDs: Set<String>
        let failedLaunchGroupParentIDs: Set<String>
        let projectRepositoryCatalog: ThreadProjectRepositoryCatalog
        let now: Date
    }

    struct Output: Sendable {
        let key: ThreadsBackgroundProjectionKey
        let snapshot: ThreadsViewModel.ActiveRenderSnapshot
        let launcherRollups: [String: ThreadLauncherCountRollup]
        let ranOffMainThread: Bool
    }

    private let queue = DispatchQueue(label: "si.goat.native.threads-list.projector", qos: .userInitiated)
    private let cacheLock = NSLock()
    private var cachedIndex: ThreadsViewModel.LiveThreadsLookupIndex?

    func trimCache() {
        cacheLock.withLock { cachedIndex = nil }
    }

    func projectAsync(_ request: Request) async -> Output {
        await withCheckedContinuation { continuation in
            queue.async { [weak self] in
                let output: Output = autoreleasepool {
                    let ranOffMain = !Thread.isMainThread
                    let liveIndex: ThreadsViewModel.LiveThreadsLookupIndex? = {
                        guard let liveThreads = request.workspaceThreads else { return nil }
                        if let existing = self?.cacheLock.withLock({ self?.cachedIndex }),
                           ThreadsViewModel.sameArray(existing.sourceThreads, liveThreads) {
                            return existing
                        }
                        let built = ThreadsViewModel.LiveThreadsLookupIndex(threads: liveThreads)
                        self?.cacheLock.withLock { self?.cachedIndex = built }
                        return built
                    }()

                    var botSessionIDs = Set(request.bots.compactMap(\.activeThreadID))
                    if let liveIndex {
                        botSessionIDs.formUnion(liveIndex.botSessionThreadIDs)
                    } else if let liveThreads = request.workspaceThreads {
                        for thread in liveThreads where thread.botSession == true {
                            botSessionIDs.insert(thread.id)
                        }
                    }

                    let projectedListed = ThreadsViewModel.computeListedThreadsWithRollups(
                        pagerThreads: request.pagerThreads,
                        workspaceThreads: request.workspaceThreads,
                        liveIndex: liveIndex,
                        pageIsStale: request.pageIsStale,
                        pagerFailed: request.pagerFailed,
                        pagerPending: request.pagerIsPending,
                        isBrowsing: request.browsing,
                        machineFilter: request.selectedMachineID,
                        selectedThreadID: request.selectedThreadID,
                        priorityHolds: request.priorityHolds,
                        lifecycle: request.lifecycle,
                        hidesGoatBotThreads: request.hidesGoatBotThreads,
                        knownBotSessionThreadIDs: botSessionIDs,
                        expandedLaunchGroups: request.expandedLaunchGroups,
                        launchGroupLimits: request.launchGroupLimits,
                        routeCollapsedLaunchGroups: request.routeCollapsed,
                        fetchedLaunchChildren: request.fetchedLaunchChildren
                    )
                    let listed = projectedListed.threads
                    let mergedRollups = ThreadsViewModel.mergeLauncherRollups(
                        computed: projectedListed.launcherRollups,
                        explicit: request.explicitLauncherRollups
                    )

                    let projectOptions = ThreadsViewModel.computeProjectOptions(
                        from: listed,
                        catalog: request.projectRepositoryCatalog
                    )
                    let resolvedProject: String? = request.showsTerminals
                        ? nil
                        : ThreadProjectRepositoryCatalog.resolveScopedProjectKey(
                            request.selectedProjectName,
                            in: projectOptions
                        )
                    var input = ThreadListPartitionInput(threads: listed)
                    input.lifecycle = request.lifecycle
                    input.searchQuery = request.searchQuery
                    input.machineID = request.selectedMachineID
                    input.projectName = resolvedProject
                    input.preferences = request.shelves
                    input.selectedThreadID = request.selectedThreadID
                    input.priorityHolds = request.priorityHolds
                    input.hidesGoatBotThreads = request.hidesGoatBotThreads
                    input.knownBotSessionThreadIDs = botSessionIDs
                    input.pageLimit = request.pageLimit
                    input.expandedLaunchGroups = request.expandedLaunchGroups
                    input.launchGroupLimits = request.launchGroupLimits
                    input.routeCollapsedLaunchGroups = request.routeCollapsed
                    input.launchPages = request.launchPages
                    input.launcherRollups = mergedRollups
                    input.loadingLaunchGroupParentIDs = request.loadingLaunchGroupParentIDs
                    input.failedLaunchGroupParentIDs = request.failedLaunchGroupParentIDs
                    input.projectRepositoryCatalog = request.projectRepositoryCatalog
                    input.now = request.now
                    let layout = ThreadListPartition.build(input)

                    let snapshot = ThreadsViewModel.ActiveRenderSnapshot(
                        threads: listed,
                        machines: request.machines,
                        bots: request.bots,
                        botSessionIDs: botSessionIDs,
                        projectOptions: projectOptions,
                        layout: layout
                    )
                    return Output(
                        key: request.key,
                        snapshot: snapshot,
                        launcherRollups: projectedListed.launcherRollups,
                        ranOffMainThread: ranOffMain
                    )
                }
                continuation.resume(returning: output)
            }
        }
    }

    func requiresHostPageReloadAsync(
        previous: [ThreadSummary]?,
        next: [ThreadSummary]?
    ) async -> Bool {
        await withCheckedContinuation { continuation in
            queue.async {
                let result = autoreleasepool {
                    ThreadsViewModel.requiresHostPageReload(previous: previous, next: next)
                }
                continuation.resume(returning: result)
            }
        }
    }
}

extension ThreadsViewModel {
    static let asyncProjectionThreadThreshold = 256
    static let defaultBackReturnSettleDelayNanoseconds: UInt64 = 350_000_000

    /// Returns a monotonic O(1) revision for `liveThreads` using strong CoW buffer retention:
    /// because `retainedObservedWorkspaceThreads` retains the previous array's backing storage,
    /// neither malloc ABA address reuse nor in-place CoW mutation can occur while retained,
    /// making the pointer fast-path 100% sound without deep-comparing 9,630 structs on `@MainActor`.
    func workspaceThreadsRevision(for liveThreads: [ThreadSummary]?) -> UInt64 {
        if Self.sameOptionalThreads(retainedObservedWorkspaceThreads, liveThreads) {
            return observedWorkspaceThreadsRevision
        }
        retainedObservedWorkspaceThreads = liveThreads
        observedWorkspaceThreadsRevision &+= 1
        return observedWorkspaceThreadsRevision
    }

    /// Updates whether the Threads tab is currently visible; releases pinned full-list caches while
    /// hidden and defers pending refresh/projection flushes until the `< Back` pop animation settles.
    public func setTabActive(_ active: Bool) {
        let wasActive = isTabActive
        isTabActive = active
        if !active {
            isResumingFromInactive = false
            resumeSettleTask?.cancel()
            resumeSettleTask = nil
            pendingProjectionRequestAfterSettle = nil
            backgroundProjectionGeneration &+= 1
            backgroundProjectionTask?.cancel()
            backgroundProjectionTask = nil
            lastScheduledProjectionKey = nil
            projectionPacer.projectionCancelled()
            if pageReloadCheckTask != nil { pendingWorkspaceRefreshOnActivate = true }
            projectionPacer.pageReloadBaseline = nil
            pageReloadCheckTask?.cancel()
            pageReloadCheckTask = nil
            retainedObservedWorkspaceThreads = nil
            observedWorkspaceThreadsRevision &+= 1
            cachedLiveLookupIndex = nil
            cachedListedThreads = nil
            cachedBotSessionIDs = nil
            backgroundProjector.trimCache()
            return
        }
        guard !wasActive else { return }
        let shouldDeferBackSettle = backReturnSettleDelayNanoseconds > 0
            && (
                (workspaceThreads?.count ?? 0) > Self.asyncProjectionThreadThreshold
                    || (lastActiveRenderSnapshot?.threads.count ?? 0) > Self.asyncProjectionThreadThreshold
                    || (pendingProjectionRequestAfterSettle?.workspaceThreads?.count ?? 0) > Self.asyncProjectionThreadThreshold
            )
        guard shouldDeferBackSettle else {
            isResumingFromInactive = false
            resumeSettleTask?.cancel()
            resumeSettleTask = nil
            flushDeferredActiveSignals()
            return
        }
        isResumingFromInactive = true
        resumeSettleTask?.cancel()
        let delayNs = backReturnSettleDelayNanoseconds
        resumeSettleTask = Task { @MainActor [weak self] in
            if delayNs > 0 {
                try? await Task.sleep(nanoseconds: delayNs)
            }
            guard let self, !Task.isCancelled, self.isTabActive else { return }
            self.isResumingFromInactive = false
            self.resumeSettleTask = nil
            self.flushDeferredActiveSignals()
        }
    }

    private func flushDeferredActiveSignals() {
        if pendingWorkspaceRefreshOnActivate {
            pendingWorkspaceRefreshOnActivate = false
            hostRevision &+= 1
        }
        if pendingLifecycleRefreshOnActivate {
            pendingLifecycleRefreshOnActivate = false
            lastLiveLifecycleSignalAt = now()
            liveLifecycleToken &+= 1
        }
        if pendingTerminalsRefreshOnActivate {
            pendingTerminalsRefreshOnActivate = false
            terminalsRevision &+= 1
        }
        if let deferred = pendingProjectionRequestAfterSettle {
            pendingProjectionRequestAfterSettle = nil
            scheduleBackgroundProjection(deferred)
        }
    }

    func waitForBackTransitionSettleIfNeeded() async {
        guard isResumingFromInactive, let settle = resumeSettleTask else { return }
        await settle.value
    }

    /// Resolves the snapshot for `ThreadsTabView.body` without ever blocking `@MainActor` on O(9,630)
    /// indexing/partitioning during `< Back` pop transitions or live 21-host streaming updates.
    func resolveRenderSnapshot(
        active: Bool,
        workspaceThreads liveThreads: [ThreadSummary]?,
        machines: [MachineSummary],
        bots: [BotRosterItem],
        selectedThreadID: String?
    ) -> ActiveRenderSnapshot {
        guard active else {
            if let frozen = lastActiveRenderSnapshot ?? projectedRenderEntry?.snapshot {
                return frozen
            }
            return ActiveRenderSnapshot(
                threads: [],
                machines: [],
                bots: [],
                botSessionIDs: [],
                projectOptions: [],
                layout: layout(threads: [], selectedThreadID: nil, knownBotSessionThreadIDs: [])
            )
        }

        let projectionKey = makeBackgroundProjectionKey(
            workspaceThreads: liveThreads,
            machines: machines,
            bots: bots,
            selectedThreadID: selectedThreadID
        )

        if let entry = projectedRenderEntry, entry.key == projectionKey {
            // The list is back in the state on screen; a request queued for the state between is out of date.
            if projectionPacer.queued != nil {
                projectionPacer.queued = nil
                lastScheduledProjectionKey = projectionKey
            }
            lastActiveRenderSnapshot = entry.snapshot
            return entry.snapshot
        }

        let isLargeFleet = (liveThreads?.count ?? 0) > Self.asyncProjectionThreadThreshold
        let awaitingTabActivation = !self.isTabActive
        let deferForBackTransition = isResumingFromInactive && (lastActiveRenderSnapshot ?? projectedRenderEntry?.snapshot) != nil

        if isLargeFleet || deferForBackTransition {
            let request = makeBackgroundProjectionRequest(
                key: projectionKey,
                workspaceThreads: liveThreads,
                machines: machines,
                bots: bots,
                selectedThreadID: selectedThreadID
            )
            if deferForBackTransition || awaitingTabActivation {
                pendingProjectionRequestAfterSettle = request
            } else {
                scheduleBackgroundProjection(request)
            }
            if let existing = lastActiveRenderSnapshot ?? projectedRenderEntry?.snapshot {
                return existing
            }
            // Very first frame on a large fleet before background projection finishes: project ONLY the
            // small current-scope host page (`pager.threads`, <= 50 rows) synchronously in < 0.5ms
            // without touching the 9,630-element `workspaceThreads` array on `@MainActor`.
            let quickThreads = (pager.scope != pagerScope || pager.failed) ? [] : pager.threads
            let quickBotIDs = Set(bots.compactMap(\.activeThreadID))
            let quickProjects = Self.computeProjectOptions(from: quickThreads, catalog: projectRepositoryCatalog)
            let quickLayout = layout(
                threads: quickThreads,
                selectedThreadID: selectedThreadID,
                knownBotSessionThreadIDs: quickBotIDs
            )
            let quickSnap = ActiveRenderSnapshot(
                threads: quickThreads,
                machines: machines,
                bots: bots,
                botSessionIDs: quickBotIDs,
                projectOptions: quickProjects,
                layout: quickLayout
            )
            lastActiveRenderSnapshot = quickSnap
            return quickSnap
        }

        // Small fleet (<= 256 threads or nil `workspaceThreads`, previews & unit tests): cancel any
        // superseded large-fleet background work so stale large-fleet projections can never overwrite
        // or shadow this synchronous snapshot.
        if backgroundProjectionTask != nil || pendingProjectionRequestAfterSettle != nil || lastScheduledProjectionKey != nil {
            backgroundProjectionGeneration &+= 1
            backgroundProjectionTask?.cancel()
            backgroundProjectionTask = nil
            pendingProjectionRequestAfterSettle = nil
            lastScheduledProjectionKey = nil
            projectionPacer.projectionCancelled()
        }

        let botSessionIDs = knownBotSessionThreadIDs(bots: bots, threads: liveThreads ?? [])
        let resolvedThreads = listedThreads(
            workspaceThreads: liveThreads,
            selectedThreadID: selectedThreadID,
            knownBotSessionThreadIDs: botSessionIDs
        )
        let projectOptions = projectOptions(from: resolvedThreads)
        let builtLayout = layout(
            threads: resolvedThreads,
            selectedThreadID: selectedThreadID,
            knownBotSessionThreadIDs: botSessionIDs
        )
        let snap = ActiveRenderSnapshot(
            threads: resolvedThreads,
            machines: machines,
            bots: bots,
            botSessionIDs: botSessionIDs,
            projectOptions: projectOptions,
            layout: builtLayout
        )
        lastActiveRenderSnapshot = snap
        return snap
    }

    func makeBackgroundProjectionKey(
        workspaceThreads liveThreads: [ThreadSummary]?,
        machines: [MachineSummary],
        bots: [BotRosterItem],
        selectedThreadID: String?
    ) -> ThreadsBackgroundProjectionKey {
        let query = isSearchPresented ? searchQuery : ""
        let routeCollapsed = selectedThreadID.flatMap { routeCollapsedLaunchGroupsBySelection[$0] } ?? []
        return ThreadsBackgroundProjectionKey(
            workspaceThreadsRevision: workspaceThreadsRevision(for: liveThreads),
            workspaceThreadsCount: liveThreads?.count ?? 0,
            pagerThreadsRevision: pager.threadsRevision,
            machines: machines,
            bots: bots,
            pagerIsPending: pager.isPending,
            pagerFailed: pager.failed,
            pagerScope: pager.scope,
            isSearchPresented: isSearchPresented,
            searchQuery: query,
            selectedMachineID: selectedMachineID,
            selectedProjectName: selectedProjectName,
            showsTerminals: showsTerminals,
            selectedThreadID: selectedThreadID,
            shelves: preferences.shelves,
            priorityHolds: priorityHolds,
            hidesGoatBotThreads: !appPreferences.document.resolvedShowGoatBotThreads,
            pageLimit: pageLimit,
            expandedLaunchGroups: preferences.expandedLaunchGroups,
            launchGroupLimits: launchGroupLimits,
            routeCollapsed: routeCollapsed,
            launchPages: launchPages,
            explicitLauncherRollups: explicitLauncherRollups,
            fetchedLaunchChildrenRevision: fetchedLaunchChildrenRevision,
            loadingLaunchGroupParentIDs: loadingLaunchGroupParentIDs,
            failedLaunchGroupParentIDs: failedLaunchGroupParentIDs,
            projectRepositoryCatalog: projectRepositoryCatalog,
            clockTick: clockTick,
            lifecycleRevision: lifecycleRevision
        )
    }

    func makeBackgroundProjectionRequest(
        key: ThreadsBackgroundProjectionKey,
        workspaceThreads liveThreads: [ThreadSummary]?,
        machines: [MachineSummary],
        bots: [BotRosterItem],
        selectedThreadID: String?
    ) -> ThreadsListBackgroundProjector.Request {
        let query = isSearchPresented ? searchQuery : ""
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let isBrowsing = !isSearchPresented || trimmed.isEmpty
        let routeCollapsed = selectedThreadID.flatMap { routeCollapsedLaunchGroupsBySelection[$0] } ?? []
        return ThreadsListBackgroundProjector.Request(
            key: key,
            workspaceThreads: liveThreads,
            pagerThreads: pager.threads,
            machines: machines,
            bots: bots,
            lifecycle: lifecycle,
            pagerIsPending: pager.isPending,
            pagerFailed: pager.failed,
            pageIsStale: pager.scope != pagerScope,
            browsing: isBrowsing,
            searchQuery: query,
            selectedMachineID: selectedMachineID,
            selectedProjectName: selectedProjectName,
            showsTerminals: showsTerminals,
            selectedThreadID: selectedThreadID,
            shelves: preferences.shelves,
            priorityHolds: priorityHolds,
            hidesGoatBotThreads: !appPreferences.document.resolvedShowGoatBotThreads,
            pageLimit: pageLimit,
            expandedLaunchGroups: preferences.expandedLaunchGroups,
            launchGroupLimits: launchGroupLimits,
            routeCollapsed: routeCollapsed,
            launchPages: launchPages,
            explicitLauncherRollups: explicitLauncherRollups,
            fetchedLaunchChildren: Self.flattenFetchedLaunchChildren(fetchedLaunchChildrenByParentID),
            loadingLaunchGroupParentIDs: loadingLaunchGroupParentIDs,
            failedLaunchGroupParentIDs: failedLaunchGroupParentIDs,
            projectRepositoryCatalog: projectRepositoryCatalog,
            now: now()
        )
    }

    func scheduleBackgroundProjection(_ request: ThreadsListBackgroundProjector.Request) {
        if lastScheduledProjectionKey == request.key, backgroundProjectionTask != nil {
            return
        }
        let previousKey = lastScheduledProjectionKey
        lastScheduledProjectionKey = request.key
        projectionPacer.queued = request
        let isLiveOnly = previousKey.map { request.key.differsOnlyInLiveData(from: $0) } ?? false
        if isLiveOnly {
            let answersPerson = projectionPacer.followsRecentInteraction
            if answersPerson { projectionPacer.skipNextRest() }
            // The task already waiting or projecting takes the queued request next; only a wait is cut short.
            if backgroundProjectionTask != nil, projectionPacer.isProjecting || !answersPerson { return }
        } else {
            projectionPacer.noteInteraction()
        }
        backgroundProjectionGeneration &+= 1
        let generation = backgroundProjectionGeneration
        backgroundProjectionTask?.cancel()
        projectionPacer.projectionCancelled(keepingQueue: true)
        let projector = backgroundProjector
        let firstRest: Duration = isLiveOnly ? projectionPacer.remainingRest() : .zero
        backgroundProjectionTask = Task { @MainActor [weak self] in
            var rest: Duration? = firstRest
            while let pause = rest {
                if pause > .zero { try? await Task.sleep(for: pause) }
                guard let next = self?.takeQueuedProjection(generation: generation) else { return }
                let output = await projector.projectAsync(next)
                rest = self?.commitProjection(output, generation: generation)
            }
        }
    }

    private func isCurrentProjection(_ generation: UInt64) -> Bool {
        !Task.isCancelled && backgroundProjectionGeneration == generation && isTabActive
    }

    private func takeQueuedProjection(generation: UInt64) -> ThreadsListBackgroundProjector.Request? {
        guard isCurrentProjection(generation), let next = projectionPacer.queued else {
            if backgroundProjectionGeneration == generation { backgroundProjectionTask = nil }
            return nil
        }
        projectionPacer.queued = nil
        projectionPacer.projectionStarted()
        return next
    }

    /// Shows the finished pass and returns how long to rest before the queued one, or nil when none is queued.
    private func commitProjection(_ output: ThreadsListBackgroundProjector.Output, generation: UInt64) -> Duration? {
        // A replaced task leaves the newer task's state alone.
        if backgroundProjectionGeneration == generation { projectionPacer.projectionFinished() }
        guard isCurrentProjection(generation) else {
            if backgroundProjectionGeneration == generation { backgroundProjectionTask = nil }
            return nil
        }
        perfBackgroundProjectionCount &+= 1
        if output.ranOffMainThread {
            perfBackgroundProjectionOffMainCount &+= 1
        }
        computedLauncherRollups = output.launcherRollups
        lastActiveRenderSnapshot = output.snapshot
        projectedRenderEntry = (key: output.key, snapshot: output.snapshot)
        guard projectionPacer.queued != nil else {
            backgroundProjectionTask = nil
            return nil
        }
        return projectionPacer.remainingRest()
    }

    /// Awaits any pending back-return settle or off-`@MainActor` projection (deterministic test hook).
    func waitForBackgroundProjectionIdle() async {
        if let settle = resumeSettleTask {
            await settle.value
        }
        if let task = backgroundProjectionTask {
            await task.value
        }
        if let reloadTask = pageReloadCheckTask {
            await reloadTask.value
        }
    }

    /// Releases heavy volatile lookup/layout caches on system memory pressure while keeping the
    /// lightweight visible `lastActiveRenderSnapshot` / `projectedRenderEntry` intact.
    public func trimVolatileCaches() {
        retainedObservedWorkspaceThreads = nil
        observedWorkspaceThreadsRevision &+= 1
        cachedLiveLookupIndex = nil
        cachedListedThreads = nil
        cachedBotSessionIDs = nil
        cachedLayouts.removeAll()
        cachedProjectOptions = nil
        backgroundProjector.trimCache()
    }
}
