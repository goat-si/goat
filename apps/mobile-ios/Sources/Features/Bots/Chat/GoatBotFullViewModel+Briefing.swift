import Foundation

/// The main bot's proactive briefing above the chat (web bot-home/ProactiveBriefingCard.tsx).
extension GoatBotFullViewModel {
    public func dismissBriefing() async {
        guard let briefing, let bot, !briefingBusy else { return }
        await briefingAction {
            try await self.service.dismissBriefing(botID: bot.id, briefingID: briefing.id)
        } onSuccess: {
            self.openedBriefing = nil
            self.briefing = nil
        }
    }

    /// The briefing without the items snoozed or muted here.
    func showBriefing(_ next: GoatBotBriefing?) {
        let shown = hiddenBriefingItems.filter(next, environmentID: bot?.machineID ?? "", botID: bot?.id ?? "")
        if briefing != shown { briefing = shown }
    }

    func applyPushedBriefing(_ push: GoatBotBriefingPush?) {
        switch push {
        case .unread(let briefing): showBriefing(briefing)
        case .settled(let id) where briefing?.id == id && openedBriefing?.id != id: briefing = nil
        case .settled, nil: break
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
            if self.briefing?.id == briefing.id { self.removeBriefingItem(item.causeKey) }
        }
    }

    public func mute(_ item: GoatBotBriefingItem) async {
        guard let briefing, let bot, !briefingBusy else { return }
        await briefingAction {
            try await self.service.muteBriefingItem(botID: bot.id, briefingID: briefing.id, causeKey: item.causeKey)
        } onSuccess: {
            self.hiddenBriefingItems.hideSource(of: item, in: briefing, environmentID: bot.machineID ?? "", botID: bot.id)
            if self.briefing?.id == briefing.id { self.showBriefing(self.briefing) }
        }
    }

    public func openBriefingThread(_ item: GoatBotBriefingItem) {
        guard let threadID = item.threadID else { return }
        navigation.openThread(threadID)
        markBriefingRead()
    }

    public func openBriefingPR(_ item: GoatBotBriefingItem) {
        guard let url = item.externalURL else { return }
        if openChatLink(url) { markBriefingRead() }
    }

    func removeBriefingItem(_ causeKey: String) {
        guard let current = briefing else { return }
        hiddenBriefingItems.hide(causeKey, in: current.id, environmentID: bot?.machineID ?? "", botID: bot?.id ?? "")
        showBriefing(current)
    }

    /// Opening an item reads its briefing. The destination never waits for the host.
    private func markBriefingRead() {
        guard let briefing, let bot, openedBriefing?.id != briefing.id else { return }
        openedBriefing = briefing
        briefingError = nil
        let captured = generation
        Task {
            do {
                try await service.markBriefingRead(botID: bot.id, briefingID: briefing.id)
            } catch {
                guard captured == generation, !(error is CancellationError) else { return }
                if openedBriefing?.id == briefing.id { openedBriefing = nil }
                briefingError = Self.message(for: error)
            }
        }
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
}
