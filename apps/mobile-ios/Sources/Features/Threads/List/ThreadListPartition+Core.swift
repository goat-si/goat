import Foundation
#if canImport(GoatClientCore)
import GoatClientCore

/// Translates between the phone's threads and the shared core, which has every rule of the list. Nothing is decided here.
extension ThreadListPartition {
    public static func build(_ input: ThreadListPartitionInput) -> ThreadListLayout {
        layout(from: threadListV2Partition(input: coreInput(input)), input: input)
    }

    // MARK: - Parents and children

    /// The parent row of each thread that folds under another one.
    static func parentLinks(_ threads: [ThreadSummary]) -> [(childID: String, parentID: String)] {
        guard !threads.isEmpty else { return [] }
        return threadListV2ParentLinks(threads: threads.map(coreLineage)).map { ($0.key, $0.value) }
    }

    /// The missing parents of the listed threads, and theirs.
    static func foldableAncestors(of listed: [ThreadSummary], from candidates: [ThreadSummary], allowedMachineID: String?) -> [ThreadSummary] {
        guard !listed.isEmpty, !candidates.isEmpty else { return [] }
        return threads(threadListV2CollectFoldableAncestors(
            listed: listed.map(coreLineage), candidates: candidates.map(coreLineage), allowedMachineId: allowedMachineID
        ), in: candidates)
    }

    /// Everything that folds under the listed threads.
    static func foldableDescendants(of roots: [ThreadSummary], from candidates: [ThreadSummary]) -> [ThreadSummary] {
        guard !roots.isEmpty, !candidates.isEmpty else { return [] }
        return threads(threadListV2CollectFoldableDescendants(
            roots: roots.map(coreLineage), candidates: candidates.map(coreLineage)
        ), in: candidates)
    }

    /// What the line under each of these coordinators counts, by thread id. A sheet lists what a coordinator started whether or not
    /// that is settled, and a bot's work with the rest.
    static func launchedCounts(
        in threads: [ThreadSummary], lifecycles: [String: ThreadListLifecycle], launchPages: [String: ThreadLaunchPageTarget]
    ) -> [String: LaunchedGroupCounts] {
        guard !threads.isEmpty else { return [:] }
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = ThreadListLifecycleSnapshot(lifecycles: lifecycles)
        input.launchPages = launchPages
        var core = coreInput(input)
        for index in core.threads.indices { core.threads[index].botWorkKind = nil }
        return Dictionary(threadListV2Partition(input: core).launchGroups.map { ($0.parentId, LaunchedGroupCounts($0.counts)) },
                          uniquingKeysWith: { first, _ in first })
    }

    // MARK: - Bots

    /// The running coding threads of bots, newest first, and every thread that the list leaves out because of a bot.
    static func botThreads(
        in threads: [ThreadSummary], lifecycle: ThreadListLifecycleSnapshot, machineID: String?, hidesGoatBotThreads: Bool,
        knownBotSessionThreadIDs: Set<String>, now: Date
    ) -> (running: [ThreadSummary], hiddenIDs: Set<String>) {
        guard !threads.isEmpty else { return ([], []) }
        let core = threads.map { coreBotThread($0, lifecycle: lifecycle, now: now) }
        let running = botVisibilityRunningCodingThreads(
            threads: core, machineId: machineID, showBotThreads: !hidesGoatBotThreads, heldThreadIds: []
        )
        let hidden = botVisibilityHiddenThreadIds(
            threads: core, knownBotSessions: Array(knownBotSessionThreadIDs), hidesObservationThreads: hidesGoatBotThreads, foldedBotThreadIds: running
        )
        return (self.threads(running, in: threads), Set(hidden))
    }

    /// Those of the held threads that the Bots fold still shows after their run.
    static func heldBotThreads(
        _ held: Set<String>, in threads: [ThreadSummary], lifecycle: ThreadListLifecycleSnapshot, machineID: String?, hidesGoatBotThreads: Bool, now: Date
    ) -> [ThreadSummary] {
        let candidates = threads.filter { held.contains($0.id) }
        guard !candidates.isEmpty else { return [] }
        return self.threads(botVisibilityRunningCodingThreads(
            threads: candidates.map { coreBotThread($0, lifecycle: lifecycle, now: now) }, machineId: machineID,
            showBotThreads: !hidesGoatBotThreads, heldThreadIds: Array(held)
        ), in: candidates)
    }

    /// The bot that started each of these threads, by thread id. One call answers for the whole fold.
    static func dispatchingBots(for rows: [ThreadSummary], among threads: [ThreadSummary], bots: [BotRosterItem]) -> [String: ThreadListDispatchingBot] {
        guard !rows.isEmpty, !bots.isEmpty else { return [:] }
        var input = ThreadListPartitionInput(threads: rows + startedFrom(rows, among: threads))
        input.hidesGoatBotThreads = true
        input.heldBotThreadIDs = Set(rows.map(\.id))
        var core = coreInput(input)
        core.botsFoldExpanded = true
        core.bots = bots.map {
            FfiBotRosterEntry(id: $0.id, name: $0.name, machineId: $0.machineID, activeThreadId: $0.activeThreadID, isMain: $0.isMain ?? false)
        }
        return threadListV2Partition(input: core).items.reduce(into: [:]) { result, item in
            guard case .botsFoldRow(let row) = item else { return }
            let bot = bots.first { $0.id == row.resolvedBotId && $0.machineID == row.resolvedBotMachineId ?? $0.machineID }
            result[row.threadId] = ThreadListDispatchingBot(bot: bot, name: row.botName)
        }
    }

    /// The threads that these name as where they came from, and those that these name in turn.
    private static func startedFrom(_ rows: [ThreadSummary], among threads: [ThreadSummary]) -> [ThreadSummary] {
        func names(_ threads: [ThreadSummary]) -> Set<String> {
            Set(threads.flatMap { [$0.launchOrigin?.threadID, $0.parentThreadID, $0.lineageParentThreadID] }.compactMap(\.self)
                .map(HostScopedThreadID.rawThreadID(from:)))
        }
        var found: [ThreadSummary] = [], seen = Set(rows.map(\.id)), wanted = names(rows)
        while !wanted.isEmpty {
            let next = threads.filter { wanted.contains(HostScopedThreadID.rawThreadID(from: $0.id)) && seen.insert($0.id).inserted }
            found += next
            wanted = names(next)
        }
        return found
    }

    static func noteBotsFold(_ entries: [ThreadBotsFoldHold.Entry], running: [String], now: Date, duration: TimeInterval) -> [ThreadBotsFoldHold.Entry] {
        botsFoldHoldNote(current: entries.map(\.core), runningIds: running, nowMs: milliseconds(now), holdDurationMs: Int64(saturating: duration * 1000))
            .map(ThreadBotsFoldHold.Entry.init)
    }

    static func expireBotsFold(_ entries: [ThreadBotsFoldHold.Entry], now: Date) -> [ThreadBotsFoldHold.Entry] {
        botsFoldHoldExpire(current: entries.map(\.core), nowMs: milliseconds(now)).map(ThreadBotsFoldHold.Entry.init)
    }

    static func nextExpiryOfBotsFold(_ entries: [ThreadBotsFoldHold.Entry]) -> Date? {
        botsFoldHoldNextExpiry(current: entries.map(\.core)).map { Date(timeIntervalSince1970: Double($0) / 1000) }
    }

    // MARK: - To the core

    private static func milliseconds(_ date: Date) -> Int64 { Int64(saturating: (date.timeIntervalSince1970 * 1000).rounded()) }

    private static func threads(_ ids: [String], in threads: [ThreadSummary]) -> [ThreadSummary] {
        guard !ids.isEmpty else { return [] }
        let byID = Dictionary(threads.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return ids.compactMap { byID[$0] }
    }

    private static func coreInput(_ input: ThreadListPartitionInput) -> FfiThreadListPartitionInput {
        let prefs = input.preferences
        return FfiThreadListPartitionInput(
            threads: input.threads.map { coreThread($0, input: input) },
            // The ids of the bots' own threads come with knownBotSessionThreadIDs. Only the open fold needs the bots.
            bots: [],
            nowMs: milliseconds(input.now),
            searchQuery: input.searchQuery,
            // The host found the page by the messages too, so a row that the words on the phone do not explain stays.
            keepsUnmatchedSearchRows: true,
            machineId: input.machineID,
            projectKey: input.projectName,
            isDisjointScope: false,
            keepCrossProjectActiveWork: true,
            preferences: FfiThreadListShelfPreferences(
                workingShelfEnabled: prefs.workingShelfEnabled, workingShelfExpanded: prefs.workingShelfExpanded,
                snoozedShelfExpanded: prefs.snoozedShelfExpanded, settledShelfExpanded: prefs.settledShelfExpanded,
                sort: prefs.sort == .created ? .created : .lastActivity
            ),
            selectedThreadId: input.selectedThreadID,
            onScreenThreadIds: [],
            keptJobRowIds: input.jobRows.keptThreadID.map { [$0] } ?? [],
            priorityHolds: input.priorityHolds.map { FfiThreadListHoldEntry(key: $0.key, settled: $0.value) },
            priorityReleases: [],
            hidesGoatBotThreads: input.hidesGoatBotThreads,
            knownBotSessionThreadIds: Array(input.knownBotSessionThreadIDs),
            heldBotThreadIds: Array(input.heldBotThreadIDs),
            botsFoldExpanded: false,
            pageLimit: UInt32(clamping: input.pageLimit),
            pageOneLimit: nil,
            launchPages: input.launchPages.map { id, page in
                FfiLaunchPageMetadata(
                    parentId: id, machineId: page.machineID, unsent: UInt32(clamping: page.unsent), hostTotal: page.hostTotal.map { UInt32(clamping: $0) },
                    crossMachineLaunchChildren: page.crossMachineLaunchChildren
                )
            },
            launcherRollups: input.launcherRollups.map { id, rollup in
                FfiLauncherCountRollupEntry(parentId: id, rollup: FfiLauncherCountRollup(
                    totalCards: UInt32(clamping: rollup.totalCards), runningCards: UInt32(clamping: rollup.runningCards),
                    needsYouCards: UInt32(clamping: rollup.needsYouCards), includesPinnedOrDetached: rollup.includesPinnedOrDetached
                ))
            },
            projectView: input.projectView.map { coreProjectView($0, input: input) },
            showsJobs: !input.jobRows.places.jobs.isEmpty
        )
    }

    private static func coreThread(_ thread: ThreadSummary, input: ThreadListPartitionInput) -> FfiThreadListThreadInput {
        let life = input.lifecycle.lifecycle(for: thread.id), caps = input.lifecycle.capabilities(forMachine: thread.machineID)
        // A host without the read call reads nothing, so nothing counts as readable there.
        let canSendReads = input.lifecycle.calls.contains(.markRead)
        let place = thread.place, children = thread.childCounts
        var core = coreLineage(thread)
        core.machineName = thread.machineName
        core.title = thread.title
        core.projectId = thread.projectID.isEmpty ? place?.projectID ?? "" : thread.projectID
        core.projectName = thread.projectName
        // An empty key matches no choice.
        core.projectFilterKey = input.projectName.map { input.projectRepositoryCatalog.matches(thread: thread, selectedProjectKey: $0) ? $0 : "" }
        core.groupKey = LiveGoatCoreClientFrames.mainGroupKey(thread)
        core.lastMessagePreview = thread.previewText
        core.pinOrderKey = input.lifecycle.pinOrderKeys[thread.id]
        core.status = coreStatus(thread.status)
        core.needsInput = life.needsInput
        core.hasChildAttention = life.hasChildAttention
        core.isWorking = life.isWorking
        core.isWaiting = life.isWaiting
        core.hasQueuedSend = life.hasQueuedSend
        core.unreadCount = UInt32(clamping: thread.unreadCount)
        core.isMarkedUnread = life.isMarkedUnread
        core.isWoke = life.isWoke
        core.isKeptActive = life.isKeptActive
        core.settled = life.settled
        core.snoozedUntilMs = life.snoozedUntil.map(milliseconds)
        core.raisedHandWhileSnoozed = life.raisedHandWhileSnoozed
        core.supportsSnooze = caps.contains(.snooze)
        core.supportsSettlement = caps.contains(.settlement)
        core.canOperate = canSendReads && life.canOperate
        core.keepsReads = canSendReads && life.keepsReads
        core.hostChildrenTotal = UInt32(clamping: children.total)
        core.hostChildrenRunning = UInt32(clamping: children.running)
        core.hostChildrenNeedsYou = UInt32(clamping: children.needsYou)
        core.hostGroupCounts = children.group?.core
        core.jobPlacement = input.jobRows.places.isBehindJob(thread, lifecycle: life, isOnScreen: false) ? .hiddenBehindJob : .ownRow
        core.createdAtMs = thread.createdAt.map(milliseconds)
        core.updatedAtMs = thread.updatedAt.map(milliseconds)
        core.cardUpdatedAtMs = thread.cardUpdatedAt.map(milliseconds)
        core.lastPromptAtMs = thread.lastPromptAt.map(milliseconds)
        core.workspaceRoot = place?.workspaceRoot
        core.cwd = place?.cwd ?? ""
        core.worktreePath = place?.worktreePath
        core.hasCheckoutReport = place?.hasCheckout ?? false
        core.checkoutMainRoot = place?.mainRoot
        core.repositoryKey = place?.repositoryKey
        core.rootCommitSha = place?.rootCommitSha
        core.latestUserMessageMs = place?.latestUserMessageMs
        return core
    }

    /// Only what says where a thread came from. The rest is empty, so the calls about parents stay cheap for a whole fleet.
    private static func coreLineage(_ thread: ThreadSummary) -> FfiThreadListThreadInput {
        let mode: FfiOrganizedParentMode, organizedParentID: String?
        switch thread.organizedParent {
        case .unspecified: (mode, organizedParentID) = (.unspecified, nil)
        case .detached: (mode, organizedParentID) = (.detached, nil)
        case .parent(let id): (mode, organizedParentID) = (.parent, id)
        }
        return FfiThreadListThreadInput(
            id: thread.id, machineId: thread.machineID, machineName: "", title: "", projectId: "", projectName: "", projectFilterKey: nil, groupKey: nil,
            lastMessagePreview: "", isArchived: thread.isArchived, isPinned: thread.isPinned, pinOrderKey: nil, activeOrderKey: nil,
            sideChatOfThreadId: thread.sideChatOfThreadID, parentThreadId: thread.parentThreadID, lineageParentThreadId: thread.lineageParentThreadID,
            lineageRelationship: thread.lineageRelationship, isProviderNative: false, organizedParentMode: mode,
            organizedParentThreadId: organizedParentID, launchOrigin: coreOrigin(thread.launchOrigin), launchedBy: thread.launchedBy,
            launchedByVia: thread.launchedByVia, launchedByEnvironmentId: thread.launchedByEnvironmentID, botSession: thread.botSession ?? false,
            botWorkKind: thread.botWorkKind, botId: thread.botID, isHiddenBotObservation: false, status: .ready, needsInput: false,
            hasChildAttention: false, isWorking: false, isWaiting: false, hasQueuedSend: false, unreadCount: 0, isMarkedUnread: false, isWoke: false,
            isKeptActive: false, settled: false, snoozedUntilMs: nil, raisedHandWhileSnoozed: false, supportsSnooze: false, supportsSettlement: false,
            canOperate: false, keepsReads: false, hostChildrenTotal: 0, hostChildrenRunning: 0, hostChildrenNeedsYou: 0, hostGroupCounts: nil,
            jobPlacement: .ownRow, createdAtMs: nil, updatedAtMs: nil, cardUpdatedAtMs: nil, lastPromptAtMs: nil, unsettledAtMs: nil,
            activeRunStartedAtMs: nil, workspaceRoot: nil, cwd: "", worktreePath: nil, hasCheckoutReport: false, checkoutMainRoot: nil,
            repositoryKey: nil, rootCommitSha: nil, latestUserMessageMs: nil, hasMessageSearchMatch: false
        )
    }

    private static func coreBotThread(_ thread: ThreadSummary, lifecycle: ThreadListLifecycleSnapshot, now: Date) -> FfiBotVisibilityThread {
        let life = lifecycle.lifecycle(for: thread.id)
        return FfiBotVisibilityThread(
            id: thread.id, machineId: thread.machineID, isArchived: thread.isArchived, isPinned: thread.isPinned,
            isSnoozed: lifecycle.isSnoozed(thread, now: now), sideChatOfThreadId: thread.sideChatOfThreadID, parentThreadId: thread.parentThreadID,
            lineageParentThreadId: thread.lineageParentThreadID, lineageRelationship: thread.lineageRelationship,
            launchOrigin: coreOrigin(thread.launchOrigin), launchedBy: thread.launchedBy, botSession: thread.botSession ?? false,
            botWorkKind: thread.botWorkKind, botId: thread.botID, isHiddenBotObservation: false, status: coreStatus(thread.status),
            isWorking: life.isWorking, isWaiting: life.isWaiting, activeRunStartedAtMs: nil, updatedAtMs: thread.updatedAt.map(milliseconds),
            lastPromptAtMs: thread.lastPromptAt.map(milliseconds)
        )
    }

    private static func coreOrigin(_ origin: ThreadLaunchOrigin?) -> FfiBotLaunchOrigin? {
        origin.map { FfiBotLaunchOrigin(kind: $0.kind, threadId: $0.threadID, environmentId: $0.environmentID, via: $0.via, workKind: $0.workKind) }
    }

    private static func coreStatus(_ status: ThreadListStatus) -> FfiThreadListStatus {
        switch status {
        case .approval: .approval
        case .input: .input
        case .request: .request
        case .working: .working
        case .waiting: .waiting
        case .failed: .failed
        case .limited: .limited
        case .ready: .ready
        }
    }

    private static func coreProjectView(_ view: ThreadProjectView, input: ThreadListPartitionInput) -> FfiThreadListProjectViewInput {
        let homeID = view.facts.homeID
        return FfiThreadListProjectViewInput(
            homeId: homeID,
            projects: view.facts.projects.map { project in
                FfiSectionProject(
                    nodeId: project.place.machineID == homeID ? nil : project.place.machineID, id: project.place.projectID, title: project.card.title,
                    hasCustomTitle: project.card.hasCustomTitle, workspaceRoot: project.workspaceRoot, repository: project.card.repository,
                    createdMs: project.card.createdMs, updatedMs: project.card.updatedMs
                )
            },
            // The threads bring the names of their machines.
            machines: [],
            closedKeys: view.closedKeys.map(Array.init),
            limits: view.limits.map { FfiThreadListProjectLimit(key: $0.key, limit: UInt32(clamping: $0.value)) },
            hasUnloadedPages: view.hasUnloadedPages,
            fillGroups: view.fill.groups.map {
                FfiThreadListFillGroup(id: $0.id, machineId: $0.machineID, kind: $0.row.kind, projectId: $0.row.projectId, total: $0.row.counts.total,
                                       state: $0.state, isStale: $0.isStale)
            },
            fillMachines: Array(view.fill.machines),
            fillTopLevelMachines: Array(view.fill.topLevel),
            fillIsLoading: view.fill.isLoading,
            projectFilterKeys: input.projectName.map { key in
                view.facts.projects.filter { input.projectRepositoryCatalog.matches(project: $0.place, selectedProjectKey: key) }
                    .map { FfiThreadListProjectFilterKey(machineId: $0.place.machineID, projectId: $0.place.projectID, key: key) }
            } ?? []
        )
    }

    // MARK: - From the core

    private static func layout(from core: FfiThreadListLayout, input: ThreadListPartitionInput) -> ThreadListLayout {
        let byID = Dictionary(input.threads.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        guard !core.panicRecovered else {
            var layout = ThreadListLayout(items: [], hasAnyThreads: !input.threads.isEmpty)
            layout.hasFailed = true
            return layout
        }
        var layout = ThreadListLayout(
            items: core.items.compactMap { item($0, byID: byID, lifecycle: input.lifecycle) },
            priorityThreadIDs: core.priorityThreadIds,
            workingCount: Int(core.workingCount),
            snoozedCount: Int(core.snoozedCount),
            settledCount: Int(core.settledCount),
            hiddenSettledCount: Int(core.hiddenSettledCount),
            hiddenIdleCount: Int(core.hiddenIdleCount),
            idleCount: Int(core.idleCount),
            hasAnyThreads: core.hasAnyThreads,
            foldedUnseenByParentID: Dictionary(core.foldedUnseenByParentId.map { ($0.key, $0.ids) }, uniquingKeysWith: { first, _ in first }),
            runningBotThreads: running(core.runningBotThreadIds.compactMap { byID[$0] }, input: input)
        )
        // The reads belong to the rows of Priority, so without it there are none.
        if let roots = core.everyPriority {
            let idByScopeKey = Dictionary(roots.map { ($0.scopeKey, $0.threadId) }, uniquingKeysWith: { first, _ in first })
            layout.everyPriorityThreadID = roots.map(\.threadId)
            layout.settledByPriorityID = Dictionary(roots.map { ($0.threadId, $0.settled) }, uniquingKeysWith: { first, _ in first })
            layout.markAllReadPlan = readPlan(core.markAllReadPlan, byID: byID, idByScopeKey: idByScopeKey)
            layout.clearReadPlan = readPlan(core.clearReadPlan, byID: byID, idByScopeKey: idByScopeKey)
        }
        layout.projects = core.projectsState.map {
            ThreadProjectsState(closedKeys: Set($0.closedKeys), showsFailure: $0.showsFailure, hasMoreOutside: $0.hasMoreOutside)
        }
        return layout
    }

    /// The core names the held threads with the running ones. A held thread must not start its hold again, so only those that run count.
    private static func running(_ fold: [ThreadSummary], input: ThreadListPartitionInput) -> [ThreadSummary] {
        guard fold.contains(where: { input.heldBotThreadIDs.contains($0.id) }) else { return fold }
        return threads(botVisibilityRunningCodingThreads(
            threads: fold.map { coreBotThread($0, lifecycle: input.lifecycle, now: input.now) }, machineId: input.machineID,
            showBotThreads: !input.hidesGoatBotThreads, heldThreadIds: []
        ), in: fold)
    }

    private static func item(_ item: FfiThreadListItem, byID: [String: ThreadSummary], lifecycle: ThreadListLifecycleSnapshot) -> ThreadListItem? {
        switch item {
        case .pinnedHeader(let count): return .pinnedHeader(count: Int(count))
        // The tab draws the fold itself, over the list.
        case .botsFoldHeader, .botsFoldRow: return nil
        case .priorityHeader(let count, _, _): return .priorityHeader(count: Int(count))
        case .threadsDivider: return .threadsDivider
        case .row(let row):
            guard let thread = byID[row.threadId] else { return nil }
            var model = ThreadListRowModel(
                thread: thread, lifecycle: lifecycle.lifecycle(for: thread.id), variant: row.variant == .card ? .card : .slim, snoozed: row.snoozed,
                pinned: row.pinned, canMoveUp: row.canMoveUp, canMoveDown: row.canMoveDown, depth: Int(row.depth),
                lift: row.lift.map { lift in
                    switch lift { case .approval: .approval; case .input: .input; case .working: .working; case .unseen: .unseen }
                },
                hasLaunchGroup: row.hasLaunchGroup
            )
            model.priorityRank = row.priorityRank.map(Int.init)
            return .row(model)
        case .launchGroup(let group):
            return byID[group.parentId].map { .launchGroup(ThreadListLaunchGroupModel(thread: $0, counts: LaunchedGroupCounts(group.counts))) }
        case .shelfHeader(let shelf, let count, let expanded):
            let kind: ThreadListShelf = switch shelf { case .working: .working; case .settled: .settled; case .snoozed: .snoozed }
            return .shelfHeader(kind, count: Int(count), expanded: expanded)
        case .projectHeader(let header):
            return .projectHeader(ThreadProjectHeaderModel(
                key: header.key, label: header.label, note: header.note, count: Int(header.count), isAtLeast: header.isAtLeast,
                counts: LaunchedGroupCounts(header.counts), isExpanded: header.isExpanded, groupIDs: header.groupIds
            ))
        case .projectMore(let more):
            var paging = ThreadListPaging(
                hidden: Int(more.paging.hidden), loading: more.paging.isLoading, failed: more.paging.isFailed, canShowLess: more.paging.canShowLess,
                offersMore: more.paging.offersMore, hasUnknownMore: more.paging.hasUnknownMore
            )
            (paging.step, paging.isAtLeast, paging.remaining) = (Int(more.paging.step), more.paging.isAtLeast, Int(more.paging.remaining))
            return .projectMore(ThreadProjectMoreModel(key: more.key, paging: paging, canFill: more.paging.canFill, groupIDs: more.groupIds))
        }
    }

    private static func readPlan(
        _ plan: FfiThreadListPriorityReadPlan, byID: [String: ThreadSummary], idByScopeKey: [String: String]
    ) -> ThreadsPriorityClearPlan {
        ThreadsPriorityClearPlan(
            releaseIDs: plan.releaseKeys.compactMap { idByScopeKey[$0] }.sorted(),
            markReadIDs: plan.markReadThreadIds,
            groups: plan.groups.compactMap { group in
                guard let coordinator = byID[group.coordinatorId] else { return nil }
                return ThreadGroupReadPlan(
                    threadID: coordinator.id, machineID: coordinator.machineID,
                    children: group.unseenChildIds.compactMap { byID[$0] }.map { .init(id: $0.id, machineID: $0.machineID, sequence: $0.cardSequence) },
                    groups: coordinator.childCounts.counted, isCountedByHost: true
                )
            },
            rowIDs: Dictionary(plan.rowKeyByThreadId.compactMap { entry in idByScopeKey[entry.value].map { (entry.key, $0) } },
                               uniquingKeysWith: { first, _ in first })
        )
    }
}

extension ThreadBotsFoldHold.Entry {
    fileprivate init(_ core: FfiBotsFoldHoldEntry) { self.init(id: core.threadId, untilMs: core.holdUntilMs) }
    fileprivate var core: FfiBotsFoldHoldEntry { FfiBotsFoldHoldEntry(threadId: id, holdUntilMs: untilMs) }
}
#else

/// Without the core there is no thread list. A build like this only checks that the app compiles.
extension ThreadListPartition {
    private static func missingCore() -> Never {
        fatalError("""
        The thread list needs GoatClientCore, which is not linked. Run native/goat-pen-rs/scripts/build-goat-pen-rs.sh macos (or ios for the app), \
        then apps/mobile-ios/scripts/sync-goat-client-core.sh.
        """)
    }

    public static func build(_ input: ThreadListPartitionInput) -> ThreadListLayout { missingCore() }
    static func parentLinks(_ threads: [ThreadSummary]) -> [(childID: String, parentID: String)] { missingCore() }
    static func foldableAncestors(of listed: [ThreadSummary], from candidates: [ThreadSummary], allowedMachineID: String?) -> [ThreadSummary] {
        missingCore()
    }
    static func foldableDescendants(of roots: [ThreadSummary], from candidates: [ThreadSummary]) -> [ThreadSummary] { missingCore() }
    static func launchedCounts(
        in threads: [ThreadSummary], lifecycles: [String: ThreadListLifecycle], launchPages: [String: ThreadLaunchPageTarget]
    ) -> [String: LaunchedGroupCounts] { missingCore() }
    static func botThreads(
        in threads: [ThreadSummary], lifecycle: ThreadListLifecycleSnapshot, machineID: String?, hidesGoatBotThreads: Bool,
        knownBotSessionThreadIDs: Set<String>, now: Date
    ) -> (running: [ThreadSummary], hiddenIDs: Set<String>) { missingCore() }
    static func heldBotThreads(
        _ held: Set<String>, in threads: [ThreadSummary], lifecycle: ThreadListLifecycleSnapshot, machineID: String?, hidesGoatBotThreads: Bool, now: Date
    ) -> [ThreadSummary] { missingCore() }
    static func dispatchingBots(for rows: [ThreadSummary], among threads: [ThreadSummary], bots: [BotRosterItem]) -> [String: ThreadListDispatchingBot] {
        missingCore()
    }
    static func noteBotsFold(_ entries: [ThreadBotsFoldHold.Entry], running: [String], now: Date, duration: TimeInterval) -> [ThreadBotsFoldHold.Entry] {
        missingCore()
    }
    static func expireBotsFold(_ entries: [ThreadBotsFoldHold.Entry], now: Date) -> [ThreadBotsFoldHold.Entry] { missingCore() }
    static func nextExpiryOfBotsFold(_ entries: [ThreadBotsFoldHold.Entry]) -> Date? { missingCore() }
}
#endif
