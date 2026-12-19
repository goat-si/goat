import Foundation

extension GoatBotFullViewModel {
    // MARK: - Proactive briefing

    public func dismissBriefing() async {
        guard let briefing, let bot, !briefingBusy else { return }
        await briefingAction {
            try await self.service.dismissBriefing(botID: bot.id, briefingID: briefing.id)
        } onSuccess: {
            self.briefing = nil
        }
    }

    public func toggleWhy(_ causeKey: String) {
        if expandedWhyKeys.contains(causeKey) {
            expandedWhyKeys.remove(causeKey)
        } else {
            expandedWhyKeys.insert(causeKey)
        }
    }

    public func toggleSnooze(_ causeKey: String) {
        snoozeOpenKey = snoozeOpenKey == causeKey ? nil : causeKey
    }

    public func snooze(_ item: GoatBotBriefingItem, for duration: GoatBotSnoozeDuration) async {
        guard let briefing, let bot, !briefingBusy else { return }
        await briefingAction {
            try await self.service.snoozeBriefingItem(
                botID: bot.id,
                briefingID: briefing.id,
                causeKey: item.causeKey,
                duration: duration
            )
        } onSuccess: {
            self.snoozeOpenKey = nil
            self.removeBriefingItem(item.causeKey)
        }
    }

    public func mute(_ item: GoatBotBriefingItem) async {
        guard let briefing, let bot, !briefingBusy else { return }
        await briefingAction {
            try await self.service.muteBriefingItem(botID: bot.id, briefingID: briefing.id, causeKey: item.causeKey)
        } onSuccess: {
            self.removeBriefingItem(item.causeKey)
        }
    }

    public func openBriefingThread(_ item: GoatBotBriefingItem) {
        guard let threadID = item.threadID else { return }
        navigation.openThread(threadID)
    }

    public func openBriefingPR(_ item: GoatBotBriefingItem) {
        guard let url = item.externalURL else { return }
        navigation.openURL(url)
    }

    func removeBriefingItem(_ causeKey: String) {
        guard let current = briefing else { return }
        let items = current.items.filter { $0.causeKey != causeKey }
        briefing = items.isEmpty ? nil : GoatBotBriefing(
            id: current.id,
            kind: current.kind,
            title: current.title,
            summary: current.summary,
            items: items,
            trigger: current.trigger,
            sourcesScanned: current.sourcesScanned,
            incompleteSources: current.incompleteSources
        )
    }

    func briefingAction(_ work: @escaping @MainActor () async throws -> Void, onSuccess: @MainActor () -> Void) async {
        briefingBusy = true
        briefingError = nil
        let captured = generation
        do {
            try await work()
            guard captured == generation else { return }
            briefingBusy = false
            onSuccess()
        } catch {
            guard captured == generation else { return }
            briefingBusy = false
            if !(error is CancellationError) { briefingError = Self.message(for: error) }
        }
    }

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
}
