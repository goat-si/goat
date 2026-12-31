import Foundation

extension GoatBotFullViewModel {
    // MARK: - Seeding & Lifecycle

    /// Seeds initial bot/chat chrome synchronously from `workspace.snapshot` so frame 0 renders immediately
    /// and `start()` can load chat concurrently with `service.listBots()`.
    public func seed(from snapshot: WorkspaceSnapshot?) {
        guard let snapshot, !snapshot.bots.isEmpty, bot == nil else { return }
        let machineNames = Dictionary(
            snapshot.machines.map { ($0.id, $0.name) },
            uniquingKeysWith: { first, _ in first }
        )
        let onlineIDs = Set(snapshot.machines.filter { $0.status.countsAsOnline }.map(\.id))
        // The live list puts the home computer first too. The Bots tab sorts main bots by name instead.
        let mainBot = snapshot.bots.first { $0.isMain == true } ?? BotRosterLayout(snapshot.bots).mainBot
        let seededBots: [GoatBotFullBot] = snapshot.bots.compactMap { item in
            guard let threadID = item.activeThreadID?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !threadID.isEmpty else { return nil }
            let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
            let trimmedMachineID = item.machineID.trimmingCharacters(in: .whitespacesAndNewlines)
            let canonicalBotID: String
            if HostScopedThreadID.parse(item.id) != nil || trimmedMachineID.isEmpty {
                canonicalBotID = item.id
            } else {
                canonicalBotID = HostScopedThreadID.format(environmentID: trimmedMachineID, threadID: item.id)
            }
            let machineName = machineNames[trimmedMachineID] ?? trimmedMachineID
            let isMainBot = item.id == mainBot?.id && item.machineID == mainBot?.machineID
            return GoatBotFullBot(
                id: canonicalBotID,
                name: item.name,
                machineName: machineName,
                machineID: trimmedMachineID.isEmpty ? nil : trimmedMachineID,
                isConnected: onlineIDs.contains(trimmedMachineID) || item.activityState != .offline,
                chats: [GoatBotChat(id: rawThreadID, title: item.name)],
                chatTabsSupported: false,
                isMain: isMainBot,
                acceptsAttachments: true,
                face: item.face
            )
        }
        guard !seededBots.isEmpty else { return }
        guard let target = selectTargetBot(from: seededBots) else { return }
        bots = seededBots
        bot = target
        chats = target.chats
        chatID = target.chats.first?.id
        syncChatTitles(from: snapshot.threads, rawChatIDs: Set(chats.map(\.id)))
        machineLabel = target.machineName
        if composerText.isEmpty, composerQuote == nil { showStoredDraft() }
    }

    /// Cancels active start, load, stream, home, and sync-retry tasks (wired to `GoatBotChatView.onDisappear`).
    public func cancelAllTasks() {
        needsResumeRefresh = true
        streamEpoch += 1
        recovery.reset()
        startTask?.cancel()
        loadTask?.cancel()
        streamTask?.cancel()
        homeTask?.cancel()
        syncObserverTask?.cancel()
        syncTimeoutTask?.cancel()
        visitTask?.cancel()
        connectionTask?.cancel()
        startTask = nil
        loadTask = nil
        streamTask = nil
        homeTask = nil
        syncObserverTask = nil
        syncTimeoutTask = nil
        visitTask = nil
        connectionTask = nil
        if loadPhase == .loading && rows.isEmpty {
            awaitingSync = false
            loadPhase = .idle
        }
    }

    /// Starts observing `.goatLiveWorkspaceDidChange` while the requested bot is still syncing (or
    /// temporarily absent on a live client), auto-retrying `listBots()` as `settings` / `host_status` /
    /// `bot_changed` arrive and bounding any cold-boot wait with a retryable failure state.
    ///
    /// `changes` was opened before the first list was read, so an update that arrived since then retries at once.
    func armSyncRecovery(boundedWait: Bool, changes: GoatBotWorkspaceChanges) {
        if syncObserverTask == nil {
            syncObserverTask = Task { [weak self] in
                defer { withExtendedLifetime(changes) {} }
                for await _ in changes.stream {
                    guard let self, !Task.isCancelled else { return }
                    await self.retryRosterResolutionFromSyncEvent()
                    if self.bot != nil {
                        self.clearSyncRecovery()
                        return
                    }
                }
            }
        }
        guard boundedWait, syncTimeoutTask == nil else { return }
        let timeoutNs = syncRetryTimeoutNanoseconds
        syncTimeoutTask = Task { [weak self] in
            if timeoutNs > 0 {
                try? await Task.sleep(nanoseconds: timeoutNs)
            }
            guard let self, !Task.isCancelled else { return }
            self.syncTimeoutTask = nil
            guard self.bot == nil, self.awaitingSync else { return }
            self.awaitingSync = false
            self.loadPhase = .failed(GoatBotChatCopy.rosterSyncing)
        }
    }

    func clearSyncRecovery() {
        awaitingSync = false
        syncObserverTask?.cancel()
        syncTimeoutTask?.cancel()
        syncObserverTask = nil
        syncTimeoutTask = nil
    }

    func retryRosterResolutionFromSyncEvent() async {
        guard bot == nil, !rosterSyncRetryInFlight else { return }
        rosterSyncRetryInFlight = true
        defer { rosterSyncRetryInFlight = false }
        do {
            let listed = try await service.listBots()
            guard !Task.isCancelled, bot == nil else { return }
            bots = listed
            if let resolved = selectTargetBot(from: listed) {
                clearSyncRecovery()
                open(bot: resolved)
                return
            }
            let stillSyncing = await service.isRosterSyncing(machineID: requestedMachineID)
            guard !Task.isCancelled, bot == nil else { return }
            if !stillSyncing && awaitingSync {
                syncTimeoutTask?.cancel()
                syncTimeoutTask = nil
                awaitingSync = false
                loadPhase = .loaded
                if !(service is ClientGoatBotFullService) {
                    clearSyncRecovery()
                }
            }
        } catch {
            // Keep waiting for subsequent workspace updates or the bounded timeout.
        }
    }

    /// Resumes live event streaming (and reconciles missed updates) when returning to the chat view.
    public func resumeStreamingIfNeeded() {
        if loadPhase == .idle {
            guard needsResumeRefresh else { return }
            needsResumeRefresh = false
            startTask?.cancel()
            startTask = Task { [weak self] in await self?.start() }
            return
        }
        guard bot != nil, chatID != nil else {
            // The bots could not be listed before the person left. They came to try again.
            if case .failed = loadPhase, needsResumeRefresh {
                needsResumeRefresh = false
                retry()
            }
            return
        }
        followMissingRoster()
        if needsResumeRefresh {
            needsResumeRefresh = false
            let captured = generation
            loadTask?.cancel()
            loadTask = Task { [weak self] in await self?.loadChat(generation: captured) }
            return
        }
        if loadPhase == .loaded, streamTask == nil {
            subscribe(generation: generation)
        }
    }

    /// Pull-to-refresh handler for the active chat.
    public func refreshCurrentChat() async {
        guard bot != nil, chatID != nil else {
            await start()
            return
        }
        let captured = generation
        await loadChat(generation: captured)
    }

    /// Retries after a failed first load or a banner. With no bot open the first bot list failed, so the retry lists
    /// the bots again (RN Try again re-runs the roster or ensure step, GoatBotRouteScreen.tsx:266-283,
    /// GoatBotScreen.tsx:1113); reloading a chat there would wait for a bot that never arrives.
    public func retry() {
        banner = nil
        // The person asked, so a failure is news again.
        recovery.reset()
        guard bot != nil else {
            clearSyncRecovery()
            startTask?.cancel()
            loadTask?.cancel()
            // Keep `.loading` visible across `refreshWorkspace()` so the feed shows a spinner
            // instead of a blank screen and never sticks at `.idle` if cancelled mid-refresh.
            loadPhase = .loading
            let refreshWorkspace = onRetryWorkspaceRefresh
            startTask = Task { [weak self] in
                if let refreshWorkspace {
                    await refreshWorkspace()
                }
                guard let self else { return }
                guard !Task.isCancelled else {
                    if self.bot == nil && self.rows.isEmpty && self.loadPhase == .loading {
                        self.loadPhase = .failed(GoatBotChatCopy.rosterSyncing)
                    }
                    return
                }
                await self.start(allowAlreadyLoading: true)
            }
            return
        }
        let captured = generation
        streamTask?.cancel()
        loadTask?.cancel()
        if rows.isEmpty { loadPhase = .loading }
        loadTask = Task { [weak self] in await self?.loadChat(generation: captured) }
    }

    public func dismissBanner() { banner = nil }

    // MARK: - Home: routines and channels

    /// Reads the bot's Home again. In place, it keeps the list on screen while it reads and keeps it on a failed read, the
    /// way RN's routine list follows its subscription after a save (MobileBotCheckInForm.tsx:96-106).
    public func reloadHome(inPlace: Bool = false) {
        guard let bot else { return }
        homeTask?.cancel()
        let captured = homeGeneration
        if !inPlace { homePhase = .loading }
        routineEdit.deletedSinceLoad = []
        homeTask = Task { [weak self] in
            guard let self else { return }
            do {
                let home = try await self.service.loadHome(botID: bot.id)
                guard captured == self.homeGeneration, !Task.isCancelled else { return }
                self.machineLabel = home.machineLabel
                let deleted = self.routineEdit.deletedSinceLoad
                self.routines = goatBotSortedRoutines(home.routines.filter { !deleted.contains($0.id) })
                self.channels = home.channels
                self.routineEdit.access = home.routineAccess
                self.homePhase = .loaded
            } catch {
                guard captured == self.homeGeneration, !(error is CancellationError), !Task.isCancelled, !inPlace else { return }
                self.homePhase = .failed
            }
        }
    }

    /// The routine list RN draws: five until Show more (MobileBotRoutines.tsx:76).
    public var shownRoutines: [GoatBotRoutine] {
        routinesShowAll ? routines : Array(routines.prefix(GoatBotRoutineCopy.collapsedCount))
    }

    public func isSwitchDisabled(_ routine: GoatBotRoutine) -> Bool {
        routinesBusy.contains(routine.id) || !routine.switchAllowed
    }

    /// RN toggle (MobileBotRoutines.tsx:218-233): one request per row at a time, not optimistic.
    public func setRoutineEnabled(_ routineID: String, enabled: Bool) async {
        guard let bot, let routine = routines.first(where: { $0.id == routineID }), !isSwitchDisabled(routine) else { return }
        routinesBusy.insert(routineID)
        routineErrors[routineID] = nil
        let captured = homeGeneration
        let wasEnabled = routine.enabled
        do {
            let updated = try await service.setRoutineEnabled(botID: bot.id, routineID: routineID, enabled: enabled)
            guard captured == homeGeneration else { return }
            routinesBusy.remove(routineID)
            if let index = routines.firstIndex(where: { $0.id == routineID }) {
                routines[index] = updated
                routines = goatBotSortedRoutines(routines)
            }
        } catch {
            guard captured == homeGeneration else { return }
            routinesBusy.remove(routineID)
            guard !(error is CancellationError) else { return }
            let message = Self.message(for: error)
            routineErrors[routineID] = wasEnabled
                ? GoatBotRoutineCopy.pauseFailed(message)
                : GoatBotRoutineCopy.resumeFailed(message)
        }
    }

    /// RN requestRunNow: on a GOAT 2 paired phone every run asks first (MobileBotRoutines.tsx:197-217).
    public func requestRunNow(_ routineID: String) {
        guard let routine = routines.first(where: { $0.id == routineID }), routine.showsRunNow,
              !runsInFlight.contains(routineID) else { return }
        pendingRunConfirmation = GoatBotRunConfirmation(
            routineID: routineID,
            routineTitle: routine.title,
            machineLabel: machineLabel
        )
    }

    public func cancelRunNow() { pendingRunConfirmation = nil }

    public func confirmRunNow() async {
        guard let confirmation = pendingRunConfirmation else { return }
        await confirmRunNow(confirmation)
    }

    /// The alert's Run action, for the routine it confirms; the alert closes before or after its action runs.
    public func confirmRunNow(_ confirmation: GoatBotRunConfirmation) async {
        guard let bot else { return }
        pendingRunConfirmation = nil
        let routineID = confirmation.routineID
        guard let routine = routines.first(where: { $0.id == routineID }), routine.showsRunNow,
              !runsInFlight.contains(routineID) else { return }
        runsInFlight.insert(routineID)
        runErrors[routineID] = nil
        let captured = homeGeneration
        do {
            try await service.runRoutineNow(botID: bot.id, routineID: routineID)
            guard captured == homeGeneration else { return }
            runsInFlight.remove(routineID)
            reloadHome(inPlace: true)
        } catch {
            guard captured == homeGeneration else { return }
            runsInFlight.remove(routineID)
            guard !(error is CancellationError) else { return }
            runErrors[routineID] = GoatBotRoutineCopy.runFailed(Self.message(for: error))
        }
    }

    public func toggleRoutineExpanded(_ routineID: String) {
        if expandedRoutineIDs.contains(routineID) {
            expandedRoutineIDs.remove(routineID)
        } else {
            expandedRoutineIDs.insert(routineID)
        }
    }

    /// RN run strip: tapping a dot opens its panel, tapping it again closes it.
    public func toggleRunPanel(routineID: String, firingID: String) {
        openRunByRoutineID[routineID] = openRunByRoutineID[routineID] == firingID ? nil : firingID
    }

    /// RN New routine shows whenever the chat can take a draft (mobileBotRoutineEntry.ts:37).
    public var canDraftRoutine: Bool { bot?.isConnected == true && chatID != nil }

    public func newRoutine() {
        guard canDraftRoutine else { return }
        composerText = GoatBotRoutineCopy.newRoutineDraft
    }

    public func openChannels() { navigation.openChannels() }

    /// P7T1a-05: the Channels action shows only while its destination can open.
    public var showsChannelsAction: Bool { navigation.channelsAvailable() }

    public var showsBotSettingsAction: Bool { navigation.botSettingsAvailable() }
    public var showsMemoryAction: Bool { navigation.memoryAvailable() }
    public var showsMachinesAction: Bool { navigation.machinesAvailable() }
    public var showsPairMachineAction: Bool { navigation.pairMachineAvailable() }

    public func openBotSettings() { navigation.openBotSettings() }
    public func openMemory() { navigation.openMemory() }
    public func openMachines() { navigation.openMachines() }
    public func openPairMachine() { navigation.openPairMachine() }

    /// Combined running background work from the chat projection AND live running child threads
    /// launched by this bot's chat thread (RN `mobileBotActiveWork` parity), excluding any thread
    /// already reported as settled/archived by `workspace.snapshot.threads`.
    public var activeWork: [GoatBotActiveWorkItem] {
        var merged: [GoatBotActiveWorkItem] = []
        var seenKeys: Set<String> = []
        for item in workspaceActiveWork {
            let key = item.threadID.map { HostScopedThreadID.rawThreadID(from: $0) } ?? item.id
            if seenKeys.insert(key).inserted {
                merged.append(item)
            }
        }
        for item in snapshotActiveWork {
            let rawThreadID = item.threadID.map { HostScopedThreadID.rawThreadID(from: $0) }
            let rawItemID = HostScopedThreadID.rawThreadID(from: item.id)
            if let rawThreadID, settledWorkspaceThreadIDs.contains(rawThreadID) { continue }
            if settledWorkspaceThreadIDs.contains(rawItemID) { continue }
            let key = rawThreadID ?? item.id
            if seenKeys.insert(key).inserted {
                merged.append(item)
            }
        }
        return merged
    }

    /// Opens a running background work item: single item with a worker thread opens that thread directly
    /// (preserving machine scope and pushing above `.goatBot` so Back returns to Bot Chat); otherwise opens Bot Home.
    public func openActiveWork(_ item: GoatBotActiveWorkItem) {
        if let raw = item.threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty {
            let targetID: String
            if HostScopedThreadID.parse(raw) == nil,
               let envID = (item.machineID ?? bot?.machineID ?? requestedMachineID)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !envID.isEmpty {
                targetID = HostScopedThreadID.format(environmentID: envID, threadID: raw)
            } else {
                targetID = raw
            }
            navigation.openThread(targetID)
        } else {
            navigation.openHome()
        }
    }

    private func syncChatTitles(from threads: [ThreadSummary], rawChatIDs: Set<String>) {
        guard let machine = bot?.machineID ?? requestedMachineID else { return }
        for thread in threads where thread.machineID == machine {
            let id = HostScopedThreadID.rawThreadID(from: thread.id)
            guard rawChatIDs.contains(id), let title = BotL10n.ownTitle(thread.title, source: thread.titleSource) else { continue }
            let previous = chatCardTitles[id]
            guard thread.cardSequence >= (previous?.sequence ?? 0) else { continue }
            let manual = thread.titleSource == "person"
            if let previous, previous.origin == .pendingRename {
                // Card updates can lag the RPC. A newer manual rename can also subsume its echo.
                guard thread.cardSequence > previous.sequence || thread.cardSequence == 0,
                      manual || (thread.titleSource == nil && title == previous.text) else { continue }
            } else if previous?.text == title && previous?.sequence == thread.cardSequence {
                continue
            }
            chatCardTitles[id] = ChatTitle(text: title, sequence: thread.cardSequence, origin: manual ? .person : .other)
        }
        let updated = chats.map { withCardTitle($0) }
        if updated != chats { chats = updated }
    }

    /// Synchronizes Bot Home work threads, paired machines summary, and live background active-work
    /// threads from `workspace.snapshot`. `includesHomeWork` is false while Bot Home is closed, since nothing else
    /// reads its work list.
    public func syncWorkspaceContext(from snapshot: WorkspaceSnapshot?, includesHomeWork: Bool = true) {
        guard let snapshot else {
            if !homeWorkThreads.isEmpty { homeWorkThreads = [] }
            if !homeNestedThreads.isEmpty { homeNestedThreads = [] }
            if !homeWorkItems.isEmpty { homeWorkItems = [] }
            if !homeMachines.isEmpty { homeMachines = [] }
            if !workspaceActiveWork.isEmpty { workspaceActiveWork = [] }
            if !settledWorkspaceThreadIDs.isEmpty { settledWorkspaceThreadIDs = [] }
            return
        }
        let settled = Set(
            snapshot.threads
                .filter { $0.isArchived || ($0.status != .working && $0.runState != .running) }
                .map { HostScopedThreadID.rawThreadID(from: $0.id) }
                .filter { !$0.isEmpty }
        )
        if settledWorkspaceThreadIDs != settled {
            settledWorkspaceThreadIDs = settled
        }
        if homeMachines != snapshot.machines {
            homeMachines = snapshot.machines
        }

        let rawChatIDs: Set<String> = Set(
            ([chatID].compactMap { $0 } + (chats + closedChats).map(\.id))
                .map { HostScopedThreadID.rawThreadID(from: $0) }
                .filter { !$0.isEmpty }
        )

        syncChatTitles(from: snapshot.threads, rawChatIDs: rawChatIDs)
        let nonArchived = snapshot.threads.filter { !$0.isArchived }
        guard includesHomeWork else {
            setRunningActiveWork(launchedByChats(nonArchived.filter {
                $0.status == .working || $0.runState == .running
            }, rawChatIDs: rawChatIDs))
            return
        }
        let sorted = nonArchived.sorted { lhs, rhs in
            let lhsActive = lhs.status == .working || lhs.runState == .running
            let rhsActive = rhs.status == .working || rhs.runState == .running
            if lhsActive != rhsActive { return lhsActive }
            return (lhs.updatedAt ?? .distantPast) > (rhs.updatedAt ?? .distantPast)
        }

        // Child threads launched by this bot's active chat(s).
        let botLaunchedChildren = launchedByChats(sorted, rawChatIDs: rawChatIDs)
        setRunningActiveWork(botLaunchedChildren.filter { $0.status == .working || $0.runState == .running })

        // Only threads one of the bot's chats started; a side chat is a conversation, not work (botWorkCards,
        // botChannelMethods.ts:119-136). Workers those threads started count for the status line alone.
        let workList = botLaunchedChildren.filter { $0.sideChatOfThreadID == nil }
        let listed = Set(workList.map(\.id))
        let lineage = GoatBotThreadLineage(nonArchived)
        let nested = sorted.filter { !listed.contains($0.id) && $0.sideChatOfThreadID == nil && lineage.isStarted($0, by: rawChatIDs) }
        if homeNestedThreads != nested { homeNestedThreads = nested }
        let childrenByParentID: [String: [ThreadSummary]] = Dictionary(grouping: nonArchived.filter {
            $0.parentThreadID != nil || $0.launchOrigin?.threadID != nil
        }) { thread in
            HostScopedThreadID.rawThreadID(from: thread.parentThreadID ?? thread.launchOrigin?.threadID ?? "")
        }
        let items: [GoatBotHomeWorkItem] = workList.map { thread in
            let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
            let children = (childrenByParentID[rawID] ?? []).filter { $0.id != thread.id }
            let activity: [GoatBotHomeWorkItem.ActivityEntry] = children.map { child in
                GoatBotHomeWorkItem.ActivityEntry(
                    id: child.id,
                    text: BotL10n.threadTitle(child.title, GoatL10n.activeLocale),
                    actorLabel: child.machineName.isEmpty ? GoatL10n.sourceText("Bot") : child.machineName,
                    at: child.updatedAt
                )
            }
            return GoatBotHomeWorkItem(
                thread: thread,
                summary: InlineMarkScanner.strip(thread.previewText),
                isSnoozed: false,
                childThreads: children,
                activityEntries: activity
            )
        }
        setHomeWorkItems(items)
    }

    private func launchedByChats(_ threads: [ThreadSummary], rawChatIDs: Set<String>) -> [ThreadSummary] {
        threads.filter { thread in
            if rawChatIDs.contains(HostScopedThreadID.rawThreadID(from: thread.id)) { return false }
            return [thread.parentThreadID, thread.launchOrigin?.threadID].contains { launcher in
                launcher.map { rawChatIDs.contains(HostScopedThreadID.rawThreadID(from: $0)) } ?? false
            }
        }
    }

    /// Newest first, whichever list the threads came from.
    private func setRunningActiveWork(_ threads: [ThreadSummary]) {
        let newestFirst = threads.enumerated().sorted { lhs, rhs in
            let left = lhs.element.updatedAt ?? .distantPast
            let right = rhs.element.updatedAt ?? .distantPast
            return left != right ? left > right : lhs.offset < rhs.offset
        }
        let running = newestFirst.map { _, thread in
            GoatBotActiveWorkItem(
                id: thread.id, title: BotL10n.threadTitle(thread.title, GoatL10n.activeLocale), threadID: thread.id, machineID: thread.machineID
            )
        }
        if workspaceActiveWork != running {
            workspaceActiveWork = running
        }
    }

    // MARK: - Approvals

    public func canRespond(to approval: GoatBotApproval) -> Bool {
        approval.responseCapability == .live
            && approval.canOperate
            && !approvalsInFlight.contains(approval.requestID)
            && !closedApprovalIDs.contains(approval.requestID)
    }

    /// RN ChildApproval onRespond (ChildThreadApprovals.tsx:45-86): one decision at a time; success holds the lock until
    /// the approval leaves the projection; failure and a closed request release it.
    public func respond(to approval: GoatBotApproval, decision: GoatBotApprovalDecision) async {
        guard canRespond(to: approval), let bot, let chatID else { return }
        let requestID = approval.requestID
        approvalsInFlight.insert(requestID)
        approvalErrors[requestID] = nil
        let captured = generation
        do {
            try await service.respondToApproval(botID: bot.id, chatID: chatID, requestID: requestID, decision: decision)
        } catch GoatBotServiceError.requestNoLongerOpen {
            guard captured == generation else { return }
            approvalsInFlight.remove(requestID)
            closedApprovalIDs.insert(requestID)
        } catch is CancellationError {
            guard captured == generation else { return }
            approvalsInFlight.remove(requestID)
        } catch {
            guard captured == generation else { return }
            approvalsInFlight.remove(requestID)
            let message = Self.message(for: error)
            approvalErrors[requestID] = message.isEmpty ? GoatBotApprovalCopy.failedFallback : message
        }
    }
}
