import Foundation

/// Whether a Stop has been heard.
enum GoatBotStopState: Equatable {
    case idle
    case stopping
    /// The computer took the Stop and the agent did not end its turn.
    case notResponding
}

extension GoatBotFullViewModel {
    func loadChat(generation captured: Int) async {
        guard let bot, let chatID else { return }
        let serviceBotID = canonicalServiceBotID(for: bot)
        let startedModelSwitchSeq = currentModelSwitchSeq
        recovery.cancelWait()
        followConnection()
        await showSavedMessages(serviceBotID: serviceBotID, chatID: chatID, generation: captured)
        guard captured == generation, !Task.isCancelled else { return }
        let connection = currentConnection()
        do {
            let snapshot = try await service.loadChat(botID: serviceBotID, chatID: chatID)
            guard captured == generation, !Task.isCancelled else { return }
            claimSurface(isLoaded: true)
            isShowingSavedMessages = false
            apply(snapshot: snapshot, startedModelSwitchSeq: startedModelSwitchSeq)
            restoreOutboxRows()
            loadPhase = .loaded
            syncUnreadStateAfterRowChange(
                snapshotLastVisitedAt: snapshot.lastVisitedAt,
                snapshotHasUnread: snapshot.hasUnreadAtOpen
            )
            noteChatRecovered()
            subscribe(generation: captured)
        } catch {
            guard captured == generation, !(error is CancellationError), !Task.isCancelled else { return }
            if rows.isEmpty && loadPhase != .loaded {
                link.noteFailure(Self.linkFailure(error), isCold: true)
                loadPhase = .failed(Self.message(for: error))
                // Unsent messages are on this phone, so they show without the computer.
                restoreOutboxRows()
                if !rows.isEmpty { loadPhase = .loaded }
            } else {
                showRecoveryBanner(error)
            }
            recoverChat(after: error, generation: captured, startedOn: connection)
        }
    }

    /// Something to read at once. The computer's page replaces it, and a failed load leaves it on screen.
    private func showSavedMessages(serviceBotID: String, chatID: String, generation captured: Int) async {
        guard rows.isEmpty, loadPhase != .loaded, let saved = await service.savedChat(botID: serviceBotID, chatID: chatID),
              captured == generation, !Task.isCancelled, rows.isEmpty, loadPhase != .loaded else { return }
        isShowingSavedMessages = true
        // The way up from the saved messages. The computer's page can start later than they do.
        take(window: saved, rows: saved.rows)
        activityPlacement = saved.activityPlacement
        restoreOutboxRows()
        loadPhase = .loaded
    }

    // MARK: - Sending

    var isBotOnline: Bool { bot?.isConnected == true && !parity.live.isHomeOffline }

    /// Messages can be written while the computer is away: the outbox holds them until it is back.
    public var chatCanCompose: Bool { bot != nil && chatID != nil }

    var outboxEnvironmentID: String {
        guard let bot else { return "" }
        return [bot.machineID, HostScopedThreadID.parse(bot.id)?.environmentID].compactMap { $0 }.first { !$0.isEmpty } ?? bot.machineName
    }

    /// Card replies use the same delivery and retry path without consuming the composer's draft. False when the message
    /// could not be kept; the alert says so and the draft stays.
    @discardableResult
    func enqueueMessage(
        _ text: String, attachments sent: [ComposerAttachmentItem], followUp: ComposerFollowUpBehavior? = nil, to target: GoatBotComposerTarget? = nil
    ) -> Bool {
        guard chatCanCompose, let bot, let chatID else { return false }
        let key = (target == nil ? "local-" : "local-bot-") + UUID().uuidString
        let createdAt = now()
        let record = GoatBotOutboxRecord(
            clientKey: key, text: text, createdAt: createdAt.ISO8601Format(),
            bot: .init(environmentId: outboxEnvironmentID, threadId: chatID), serviceBotID: bot.id, mode: sendMode(followUp),
            addressedBot: target.map { .init(botID: $0.botID, name: $0.name) }
        )
        do {
            try outbox.submit(record, attachments: sent)
        } catch {
            showNotKept(error)
            return false
        }
        if let target { GoatBotPendingSendTargetBridge.shared.register(target, clientKey: key) }
        show(GoatBotOutboxEntry(state: .waiting, record: record), attachments: sent, createdAt: createdAt)
        clearUnreadOnUserSend()
        pumpOutbox()
        refreshOutboxLine()
        return true
    }

    private func showNotKept(_ error: any Error) {
        alert = GoatBotAlertMessage(title: GoatBotParityCopy(GoatL10n.activeLocale).couldNotKeepMessage, message: Self.message(for: error))
    }

    /// Sends what waits for this chat, now that the computer can take it.
    func pumpOutbox() {
        followOutbox()
        guard isBotOnline, let chatID else { return }
        outbox.pump(environmentID: outboxEnvironmentID, chatID: chatID, service: service)
    }

    private func followOutbox() {
        outboxObservation = outboxObservation ?? outbox.observe { [weak self] key, outcome in self?.applyOutcome(outcome, key: key) }
    }

    private func applyOutcome(_ outcome: GoatBotOutbox.Outcome, key: String) {
        refreshOutboxLine()
        guard let index = rowIndexByID[key] else {
            // The same words on the computer's page took this row's place. They may be another message, so it returns.
            if case .failed = outcome { restoreOutboxRows() }
            return
        }
        switch outcome {
        case .sending: rows[index].delivery = .sending
        case .sent:
            // The host wrote a message to another bot into that bot's chat, so its row leaves this one.
            if key.hasPrefix("local-bot-") { return dropLocalRow(key) }
            guard rows[index].delivery == .sending else { return }
            rows[index].delivery = .sent
        case .failed(let rejection, let reason): rows[index].delivery = .failed(rejection: rejection, reason: reason)
        }
        refreshFeedRow(at: index)
    }

    /// Puts back the messages the outbox still holds for this chat, such as those of an app that was closed.
    func restoreOutboxRows() {
        guard let chatID, bot != nil else { return }
        followOutbox()
        let kept = outbox.entries(environmentID: outboxEnvironmentID, chatID: chatID)
        for entry in kept where rowIndexByID[entry.record.clientKey] == nil {
            if let address = entry.record.addressedBot {
                GoatBotPendingSendTargetBridge.shared.register(.init(botID: address.botID, name: address.name), clientKey: entry.record.clientKey)
            }
            show(entry, attachments: outbox.attachments(of: entry.record), createdAt: try? Date(entry.record.createdAt, strategy: .iso8601))
        }
        if kept.contains(where: { $0.state == .waiting }) { pumpOutbox() }
        refreshOutboxLine()
    }

    /// The outbox sends one message of a chat at a time. A failed one does not hold up the ones after it.
    private func refreshOutboxLine() {
        var line: [String: Bool] = [:]
        if let chatID, bot != nil {
            let entries = outbox.entries(environmentID: outboxEnvironmentID, chatID: chatID)
            let isSending = entries.contains { $0.state == .sending }
            for entry in entries where entry.state == .waiting { line[entry.record.clientKey] = isSending }
        }
        if line != outboxLine { outboxLine = line }
    }

    /// What is known about a message on its way; nil for one the computer has.
    func outboxFacts(for row: GoatBotChatRow) -> MobileOutboxFacts? {
        let standing: MobileOutboxFacts.Standing
        switch row.delivery {
        // A connection that broke, or an answer that never came, does not tell whether the computer has the message.
        case .failed(rejection: nil, reason: .unknownDelivery), .failed(rejection: nil, reason: .connection): standing = .unconfirmed
        case .failed: standing = .failed
        case .sending: standing = outboxLine[row.id] == nil ? .inFlight : .waiting
        case .queued, .waitingForConnection: standing = .waiting
        case .sent, .delivered, .read: return nil
        }
        return MobileOutboxFacts(
            standing: standing, isOnPhone: row.id.hasPrefix("local-"), isMachineOffline: !isBotOnline || ![.quiet, .slow].contains(link.shown),
            isBehindEarlier: outboxLine[row.id] == true, machine: bot?.machineName
        )
    }

    private func show(_ entry: GoatBotOutboxEntry, attachments: [ComposerAttachmentItem], createdAt: Date?) {
        let key = entry.record.clientKey
        let row = GoatBotChatRow(
            id: key, kind: .user, text: entry.record.text, createdAt: createdAt ?? now(),
            delivery: GoatBotDelivery(entry, isOnline: isBotOnline), attachments: attachments.map(ThreadMessageAttachment.init(onPhone:))
        )
        let match = Self.matchKey(row)
        let newest = rows.compactMap(\.origin.seq).max()
        optimisticNewestSeqByKey[key] = newest
        optimisticBaselineUserCountByKey[key] = rows.count {
            $0.kind == .user && !$0.id.hasPrefix("local-") && (newest == nil || $0.origin.seq == nil) && Self.matchKey($0) == match
        }
        sentAttachmentsByKey[key] = attachments
        replaceRows(rows + [row])
    }

    /// RN Retry: the same message again under its key. While the computer is away it waits for it.
    public func retry(rowID: String) {
        guard let index = rowIndexByID[rowID], chatCanCompose, let bot, let chatID else { return }
        switch rows[index].delivery {
        case .failed(rejection: nil, _), .waitingForConnection: break
        default: return
        }
        guard allowsAIData(to: GoatBotPendingSendTargetBridge.shared.peek(clientKey: rowID), resume: { $0.retry(rowID: rowID) }) else { return }
        let row = rows[index]
        do {
            if try !outbox.retry(clientKey: rowID, environmentID: outboxEnvironmentID) {
                let target = GoatBotPendingSendTargetBridge.shared.peek(clientKey: rowID)
                let record = GoatBotOutboxRecord(
                    clientKey: rowID, text: row.text, createdAt: row.createdAt.ISO8601Format(),
                    bot: .init(environmentId: outboxEnvironmentID, threadId: chatID), serviceBotID: bot.id, mode: sendMode(nil),
                    addressedBot: target.map { .init(botID: $0.botID, name: $0.name) }
                )
                try outbox.submit(record, attachments: sentAttachmentsByKey[rowID] ?? [])
            }
        } catch {
            return showNotKept(error)
        }
        rows[index].delivery = isBotOnline ? .sending : .waitingForConnection
        refreshFeedRow(at: index)
        pumpOutbox()
        refreshOutboxLine()
    }

    /// RN Edit (offered with text and no attachments): the words go back to the box and the failed copy leaves the chat.
    public func edit(rowID: String) {
        guard canEdit(rowID: rowID), let row = rows.first(where: { $0.id == rowID }) else { return }
        composerText = row.draftText
        discard(rowID: rowID)
    }

    /// Not while a queued message is being changed: the box holds one message at a time.
    public func canEdit(rowID: String) -> Bool {
        rows.first { $0.id == rowID }.map(canEdit) ?? false
    }

    func canEdit(_ row: GoatBotChatRow) -> Bool {
        queuedEdit == nil && !row.text.isEmpty && (sentAttachmentsByKey[row.id] ?? []).isEmpty
    }

    public func discard(rowID: String) {
        guard rowIndexByID[rowID] != nil else { return }
        outbox.discard(clientKey: rowID, environmentID: outboxEnvironmentID)
        dropLocalRow(rowID)
        refreshOutboxLine()
    }

    private func dropLocalRow(_ rowID: String) {
        sentAttachmentsByKey[rowID] = nil
        optimisticBaselineUserCountByKey[rowID] = nil
        optimisticNewestSeqByKey[rowID] = nil
        replaceRows(rows.filter { $0.id != rowID })
    }

    // MARK: - Steer or queue

    /// How a message sent now joins the running turn, or nil when there is nothing to choose.
    var followUp: ComposerFollowUpBehavior? {
        guard turnRunning, isBotOnline, !parity.live.collectsFollowUps else { return nil }
        let preference = ComposerFollowUpBehavior(rawValue: followUpPreference().rawValue) ?? .default
        return .resolve(preference: preference, approvalOpen: !approvals.isEmpty, userInputRequestOpen: !questions.isEmpty || !personRequests.isEmpty)
    }

    /// The wire word for a send (followUpModeOf, packages/goat2-client/src/followUpMode.ts).
    func sendMode(_ chosen: ComposerFollowUpBehavior?) -> String {
        if parity.live.collectsFollowUps { return "collect" }
        return followUp.map { chosen ?? $0 } == .steer ? "steer" : "followup"
    }

    // MARK: - Queued messages

    /// The person's messages that the bot has not started on, in order.
    var queuedRows: [GoatBotChatRow] { rows.filter { $0.kind == .user && ($0.delivery == .queued || $0.delivery == .waitingForConnection) } }

    /// The host moves only its own queued messages into the running turn.
    func canSteerNow(rowID: String) -> Bool {
        turnRunning && chatCanSend && !rowID.hasPrefix("local-") && !modelSwitchState.queuedActionsInFlight.contains(rowID)
    }

    func steerNow(rowID: String) async {
        guard canSteerNow(rowID: rowID), let bot, let chatID else { return }
        modelSwitchState.queuedActionsInFlight.insert(rowID)
        defer { modelSwitchState.queuedActionsInFlight.remove(rowID) }
        let captured = generation
        do {
            try await service.steerQueued(botID: canonicalServiceBotID(for: bot), chatID: chatID, inputID: rowID)
            guard captured == generation, let index = rowIndexByID[rowID], rows[index].delivery == .queued else { return }
            rows[index].delivery = .sent
            refreshFeedRow(at: index)
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            banner = Self.message(for: error)
        }
    }

    // MARK: - Stop

    /// Also a Stop that came from another device: the computer reports it on the chat's card.
    var stopState: GoatBotStopState {
        guard turnRunning else { return .idle }
        if parity.live.runStop == .notResponding || (stopPending && parity.isStopUnanswered) { return .notResponding }
        return stopPending || parity.live.runStop == .stopping ? .stopping : .idle
    }

    /// RN turn stop; the pending state holds until the host reports the turn ended. A Stop nobody answered can be sent again.
    public func stop() async {
        guard showsStop, stopState != .stopping else { return }
        await requestStop()
    }

    func requestStop() async {
        guard let bot, let chatID else { return }
        stopPending = true
        parity.isStopUnanswered = false
        let captured = generation
        do {
            try await service.stopTurn(botID: bot.id, chatID: chatID)
            guard captured == generation, stopPending else { return }
            taskBox.set("stopGrace", Task { [weak self, grace = parity.stopGrace] in
                try? await Task.sleep(for: grace)
                guard let self, !Task.isCancelled, captured == self.generation, self.stopPending else { return }
                self.parity.isStopUnanswered = true
            })
        } catch {
            guard captured == generation else { return }
            stopPending = false
            if !(error is CancellationError) { banner = Self.message(for: error) }
        }
    }
}
