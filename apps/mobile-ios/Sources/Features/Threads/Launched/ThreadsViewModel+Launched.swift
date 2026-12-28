import Foundation

/// What the list gives the open sheet, and what the hosts say about groups and jobs.
extension ThreadsViewModel {
    /// Runs when the workspace changed.
    func syncLaunched(client: any GoatCoreClientProtocol) async {
        let groups = ReadyClient.find(client, as: (any LaunchedGroupsClient).self)
        launchedSheets.refreshJobs(from: groups)
        syncMainListFill(client: client)
        let targets = groups?.launchPageTargets() ?? [:]
        if targets != launchPages { launchPages = targets }
        for model in launchedSheets.openGroups { await syncGroupSheet(model, client: client) }
    }

    /// Jobs have no project, so a project filter and a search leave them out.
    var shownJobs: [ExternalJobItem] { showsJobs ? launchedSheets.jobs.filter { isInView($0.environmentID) } : [] }

    private var showsJobs: Bool { (!isSearchPresented || searchQuery.isEmpty) && selectedProjectName == nil }
    private func isInView(_ environmentID: String) -> Bool { selectedMachineID == nil || environmentID == selectedMachineID }

    /// The ended jobs of the hosts in view, for the last line of the list.
    var shownPastJobs: [PastJobsCount] { showsJobs ? launchedSheets.pastJobs.filter { isInView($0.environmentID) } : [] }

    /// The thread on screen keeps a row that the list has. Opening a thread from its job gives it none. Where a job has no row, as
    /// in a project, its threads keep theirs.
    func jobRows(selectedThreadID: String?) -> JobThreadRows {
        var places = launchedSheets.places
        places.jobs = showsJobs ? places.jobs.filter { isInView($0.key) } : [:]
        guard let selectedThreadID, !places.jobs.isEmpty else { return JobThreadRows(places: places) }
        let rawID = HostScopedThreadID.rawThreadID(from: selectedThreadID)
        let kept = lastActiveRenderSnapshot?.layout.rows.first { $0.thread.externalJob != nil && HostScopedThreadID.rawThreadID(from: $0.id) == rawID }
        return JobThreadRows(places: places, keptThreadID: kept?.id)
    }

    /// Puts the threads that the phone holds for the coordinator into its sheet.
    func syncGroupSheet(_ model: GroupSheetModel, client: any GoatCoreClientProtocol) async {
        guard let threads = workspaceThreads else { return }
        let turn = model.beginSync()
        let index = liveLookupIndex(for: threads)
        let children = (index.childrenByParentID[model.id] ?? []).map { index.sourceThreads[$0] }
        let ids = children.map(\.id)
        let snapshot = try? await ThreadListClientResolver.resolve(client)?.loadThreadListLifecycle(threadIDs: ids)
        guard model.isLatestSync(turn) else { return }
        let groups = ReadyClient.find(client, as: (any LaunchedGroupsClient).self)
        let targets = groups?.readTargets(threadIDs: ids) ?? [:]
        func launched(_ thread: ThreadSummary) -> LaunchedThread {
            LaunchedThread(
                thread: thread, lifecycle: (snapshot ?? lifecycle).lifecycle(for: thread.id), sequence: thread.cardSequence,
                read: targets[thread.id], isListed: true
            )
        }
        func counts(of thread: ThreadSummary) -> LaunchedGroupCounts? {
            thread.childCounts.group ?? index.childrenByParentID[thread.id].map { offsets in
                Self.launchedCounts(offsets.map { launched(index.sourceThreads[$0]) }, of: thread, page: launchPages[thread.id])
            }
        }
        let coordinator = index.indexByID[model.id].map { index.sourceThreads[$0] }
        let startsAgain = model.takeSources(of: groups)
        model.takeLive(
            children.map(launched), coordinator: coordinator, counts: coordinator.flatMap(counts),
            nested: children.reduce(into: [:]) { nested, child in nested[child.id] = counts(of: child) }, isInList: { index.indexByID[$0] != nil }
        )
        if startsAgain { Task { await model.loadMore() } }
    }

    /// The counts of a host that does not report them, worked out as the line in the list does it.
    static func launchedCounts(_ children: [LaunchedThread], of thread: ThreadSummary, page: ThreadLaunchPageTarget?) -> LaunchedGroupCounts {
        let states = children.map(\.core)
        let summary = ThreadLaunchPageResolver.summarize(
            loadedStates: states.map { $0.needsYou ? .attention : $0.running ? .working : .finished },
            sameMachineLoadedCount: children.count { $0.thread.machineID == thread.machineID }, rollup: nil, unfoldedAll: nil, unfoldedEscaped: nil,
            launchPage: page, hostCounts: thread.childCounts
        ).summary
        return LaunchedGroupCounts(total: summary.count, running: summary.running, needsYou: summary.attention, unread: states.count(where: \.unread))
    }

    func openGroupSheet(_ thread: ThreadSummary, counts: LaunchedGroupCounts, client: any GoatCoreClientProtocol) {
        launchedSheets.openGroup(thread, counts: counts, client: client)
        fillTopGroup(client: client)
    }

    /// For the line of a thread in an open group. Closing it goes back to that group.
    func openInsideGroupSheet(_ thread: ThreadSummary, counts: LaunchedGroupCounts, client: any GoatCoreClientProtocol) {
        launchedSheets.openInside(thread, counts: counts, client: client)
        fillTopGroup(client: client)
    }

    private func fillTopGroup(client: any GoatCoreClientProtocol) {
        guard let model = launchedSheets.openGroups.last else { return }
        Task {
            await syncGroupSheet(model, client: client)
            await model.loadMore()
        }
    }

    func openJobSheet(_ item: ExternalJobItem, client: any GoatCoreClientProtocol) {
        launchedSheets.openJob(item, client: client)
        guard case .job(let model)? = launchedSheets.open else { return }
        Task { await model.refresh() }
    }

    func openPastJobsSheet(client: any GoatCoreClientProtocol) {
        launchedSheets.openPastJobs(shownPastJobs, client: ReadyClient.find(client, as: (any LaunchedGroupsClient).self))
        guard case .pastJobs(let model)? = launchedSheets.open else { return }
        Task { await model.loadMore() }
    }

    func openPastJobSheet(_ item: ExternalJobItem, client: any GoatCoreClientProtocol) {
        launchedSheets.openPastJob(item, client: ReadyClient.find(client, as: (any LaunchedGroupsClient).self))
        guard let model = launchedSheets.pastJob else { return }
        Task { await model.refresh() }
    }

    func markJobRead(_ model: JobSheetModel) async {
        do {
            try await model.markAllRead()
            effects.lightImpact()
        } catch {
            alert = ThreadsAlert(title: LaunchedText.markAllRead(GoatL10n.activeLocale),
                                 message: GoatCoreError.userFacingMessage(for: error, fallback: ThreadOrganizeCopy.tryAgain))
        }
    }

    /// Marks every unread thread of the open coordinator read, also those the phone does not hold.
    func markGroupRead(_ model: GroupSheetModel, client: any GoatCoreClientProtocol, refresh: @escaping @MainActor () async -> Void) async {
        guard model.canMarkAllRead else { return }
        // The threads and counts of the sheet, which are on screen. What arrived since then stays unread.
        let seen = model.unreadThreads, counts = model.counts
        let reads = noteReads(of: ThreadGroupReadPlan(
            threadID: model.id, machineID: model.thread.machineID,
            children: seen.map { .init(id: $0.id, machineID: $0.thread.machineID, sequence: $0.sequence, target: $0.read) },
            groups: model.counted, isCountedByHost: model.thread.childCounts.group != nil
        ), client: client)
        model.markingRead(true)
        let failed = await send(reads, visitedAt: nil, refresh: refresh)
        model.markingRead(false)
        model.noteRead(seen.filter { !failed.contains($0.id) && !failed.contains(model.id) }, whole: failed.isEmpty ? counts : nil)
        await syncGroupSheet(model, client: client)
    }
}
