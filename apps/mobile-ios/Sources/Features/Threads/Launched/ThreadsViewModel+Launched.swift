import Foundation

/// What the list gives the open sheet, and what the hosts say about groups and jobs.
extension ThreadsViewModel {
    /// Runs when the workspace changed.
    func syncLaunched(client: any GoatCoreClientProtocol) async {
        launchedSheets.refreshJobs(client: client)
        let targets = ReadyClient.find(client, as: (any LaunchedGroupsClient).self)?.launchPageTargets() ?? [:]
        if targets != launchPages { launchPages = targets }
        if case .group(let model)? = launchedSheets.open { await syncGroupSheet(model, client: client) }
    }

    /// Jobs have no project, so a project filter and a search leave them out.
    var shownJobs: [ExternalJobItem] {
        guard !isSearchPresented || searchQuery.isEmpty, selectedProjectName == nil else { return [] }
        return launchedSheets.jobs.filter { selectedMachineID == nil || $0.environmentID == selectedMachineID }
    }

    /// Puts the threads that the phone holds for the coordinator into its sheet.
    func syncGroupSheet(_ model: GroupSheetModel, client: any GoatCoreClientProtocol) async {
        guard let threads = workspaceThreads else { return }
        let index = liveLookupIndex(for: threads)
        let children = (index.childrenByParentID[model.id] ?? []).map { index.sourceThreads[$0] }
        let ids = children.map(\.id)
        let snapshot = try? await ThreadListClientResolver.resolve(client)?.loadThreadListLifecycle(threadIDs: ids)
        let sequences = ReadyClient.find(client, as: (any LaunchedGroupsClient).self)?.cardSequences(threadIDs: ids) ?? [:]
        func launched(_ thread: ThreadSummary) -> LaunchedThread {
            LaunchedThread(
                thread: thread, lifecycle: (snapshot ?? lifecycle).lifecycle(for: thread.id), sequence: sequences[thread.id] ?? 0, read: nil
            )
        }
        func counts(of thread: ThreadSummary) -> LaunchedGroupCounts? {
            thread.childCounts.group ?? index.childrenByParentID[thread.id].map { offsets in
                Self.launchedCounts(offsets.map { launched(index.sourceThreads[$0]) }, of: thread, page: launchPages[thread.id])
            }
        }
        let coordinator = index.indexByID[model.id].map { index.sourceThreads[$0] }
        model.takeLive(
            children.map(launched), coordinator: coordinator, counts: coordinator.flatMap(counts),
            nested: children.reduce(into: [:]) { nested, child in nested[child.id] = counts(of: child) }
        )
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
        guard case .group(let model)? = launchedSheets.open else { return }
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

    /// Marks every unread thread of the open coordinator read, also those the phone does not hold.
    func markGroupRead(_ model: GroupSheetModel, client: any GoatCoreClientProtocol, refresh: @escaping @MainActor () async -> Void) async {
        guard model.canMarkAllRead else { return }
        // Noted before anything is sent: what arrives from here on stays unread.
        let seen = model.unreadThreads
        let targets = seen.reduce(into: [String: ThreadReadTarget]()) { $0[$1.id] = $1.read }
        let reads = noteReads(
            of: ThreadGroupReadPlan(threadID: model.id, machineID: model.thread.machineID, childIDs: seen.map(\.id)), targets: targets, client: client
        )
        model.markingRead(true)
        let failed = await send(reads, visitedAt: nil, refresh: refresh)
        model.markingRead(false)
        model.noteRead(seen.filter { !failed.contains($0.id) && !failed.contains(model.id) })
        await syncGroupSheet(model, client: client)
    }
}
