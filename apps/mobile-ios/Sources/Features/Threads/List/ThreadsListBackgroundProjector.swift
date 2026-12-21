import Foundation

/// O(1) array identity token using Swift's CoW backing buffer address + count so SwiftUI `.onChange`
/// and background projection keys never deep-compare 9,630 `ThreadSummary` structs on `@MainActor`.
struct ThreadsArrayBufferToken: Equatable, Sendable {
    static let empty = ThreadsArrayBufferToken(baseAddress: 0, count: 0, firstID: nil, lastID: nil)

    let baseAddress: UInt
    let count: Int
    let firstID: String?
    let lastID: String?

    init(baseAddress: UInt, count: Int, firstID: String?, lastID: String?) {
        self.baseAddress = baseAddress
        self.count = count
        self.firstID = firstID
        self.lastID = lastID
    }

    init(_ threads: [ThreadSummary]?) {
        guard let threads, !threads.isEmpty else {
            self = .empty
            return
        }
        let addr: UInt = threads.withUnsafeBufferPointer { buf in
            buf.baseAddress.map { UInt(bitPattern: $0) } ?? 0
        }
        self.baseAddress = addr
        self.count = threads.count
        self.firstID = threads.first?.id
        self.lastID = threads.last?.id
    }
}

struct ThreadsBackgroundProjectionKey: Equatable, Sendable {
    let workspaceThreadsToken: ThreadsArrayBufferToken
    let pagerThreadsToken: ThreadsArrayBufferToken
    let machinesCount: Int
    let firstMachineStatus: String?
    let botsCount: Int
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
        let now: Date
    }

    struct Output: Sendable {
        let key: ThreadsBackgroundProjectionKey
        let snapshot: ThreadsViewModel.ActiveRenderSnapshot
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

                    let listed = ThreadsViewModel.computeListedThreads(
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
                        lifecycle: request.lifecycle
                    )

                    var botSessionIDs = Set(request.bots.compactMap(\.activeThreadID))
                    if let liveIndex {
                        botSessionIDs.formUnion(liveIndex.botSessionThreadIDs)
                    } else if let liveThreads = request.workspaceThreads {
                        for thread in liveThreads where thread.botSession == true {
                            botSessionIDs.insert(thread.id)
                        }
                    }

                    let projectOptions = ThreadsViewModel.computeProjectOptions(from: listed)
                    let resolvedProject: String? = request.showsTerminals
                        ? nil
                        : request.selectedProjectName.flatMap { key in
                            projectOptions.contains(where: { $0.key == key }) ? key : nil
                        }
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
                    return Output(key: request.key, snapshot: snapshot, ranOffMainThread: ranOffMain)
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
            if let frozen = projectedRenderSnapshot ?? lastActiveRenderSnapshot {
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

        if let projected = projectedRenderSnapshot, lastPublishedProjectionKey == projectionKey {
            lastActiveRenderSnapshot = projected
            return projected
        }

        let isLargeFleet = (liveThreads?.count ?? 0) > Self.asyncProjectionThreadThreshold
        let transitioningFromInactive = !self.isTabActive && isLargeFleet && backReturnSettleDelayNanoseconds > 0
        let deferForBackTransition = (isResumingFromInactive || transitioningFromInactive)
            && (projectedRenderSnapshot ?? lastActiveRenderSnapshot) != nil

        if isLargeFleet || deferForBackTransition {
            let request = makeBackgroundProjectionRequest(
                key: projectionKey,
                workspaceThreads: liveThreads,
                machines: machines,
                bots: bots,
                selectedThreadID: selectedThreadID
            )
            if deferForBackTransition {
                pendingProjectionRequestAfterSettle = request
            } else {
                scheduleBackgroundProjection(request)
            }
            if let existing = projectedRenderSnapshot ?? lastActiveRenderSnapshot {
                return existing
            }
            // Very first frame on a large fleet before background projection finishes: project ONLY the
            // small host page (`pager.threads`, <= 50 rows) synchronously in < 0.5ms without touching the
            // 9,630-element `workspaceThreads` array on `@MainActor`.
            let quickThreads = pager.failed ? [] : pager.threads
            let quickBotIDs = Set(bots.compactMap(\.activeThreadID))
            let quickProjects = Self.computeProjectOptions(from: quickThreads)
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

        // Small fleet (<= 256 threads, previews & unit tests): synchronous immediate path.
        let resolvedThreads = listedThreads(
            workspaceThreads: liveThreads,
            selectedThreadID: selectedThreadID
        )
        let botSessionIDs = knownBotSessionThreadIDs(bots: bots, threads: liveThreads ?? [])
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
        lastPublishedProjectionKey = projectionKey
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
            workspaceThreadsToken: ThreadsArrayBufferToken(liveThreads),
            pagerThreadsToken: ThreadsArrayBufferToken(pager.threads),
            machinesCount: machines.count,
            firstMachineStatus: machines.first?.status.rawValue,
            botsCount: bots.count,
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
            now: now()
        )
    }

    func scheduleBackgroundProjection(_ request: ThreadsListBackgroundProjector.Request) {
        if lastScheduledProjectionKey == request.key, backgroundProjectionTask != nil {
            return
        }
        lastScheduledProjectionKey = request.key
        backgroundProjectionGeneration &+= 1
        let generation = backgroundProjectionGeneration
        backgroundProjectionTask?.cancel()
        let projector = backgroundProjector
        backgroundProjectionTask = Task { @MainActor [weak self] in
            let output = await projector.projectAsync(request)
            guard let self,
                  !Task.isCancelled,
                  self.backgroundProjectionGeneration == generation,
                  self.isTabActive else {
                return
            }
            self.perfBackgroundProjectionCount &+= 1
            if output.ranOffMainThread {
                self.perfBackgroundProjectionOffMainCount &+= 1
            }
            self.lastPublishedProjectionKey = output.key
            self.lastActiveRenderSnapshot = output.snapshot
            self.projectedRenderSnapshot = output.snapshot
            self.backgroundProjectionTask = nil
        }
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
    /// lightweight visible `projectedRenderSnapshot` / `lastActiveRenderSnapshot` intact.
    public func trimVolatileCaches() {
        cachedLiveLookupIndex = nil
        cachedListedThreads = nil
        cachedBotSessionIDs = nil
        cachedLayouts.removeAll()
        cachedProjectOptions = nil
        backgroundProjector.trimCache()
    }
}
