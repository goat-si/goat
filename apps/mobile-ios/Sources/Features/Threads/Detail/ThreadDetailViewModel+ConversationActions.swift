import Foundation
import Observation

/// What a thread can do about the folder its work waits for.
@Observable
@MainActor
final class ThreadWorkspaceActionState {
    enum Action: Equatable { case retry, skipSetup, workLocally }

    var running: Action?
    /// Why the last action failed, and which row or card asked for it.
    var failure: (action: Action, message: String)?
    /// The work goes on in a new thread in the project folder.
    var leftWorktree = false
    /// The failure whose retry the machine accepted. The page that shows the new setup may arrive late or not at all.
    var retriedFailure: String?

    /// A setup that starts after the move is a new one, and its card shows how it ends.
    func setupChanged(isRunning: Bool) {
        if isRunning { leftWorktree = false }
    }
}

extension ThreadDetailViewModel {
    private static let workspaceActionStates = ThreadDetailSideStates { ThreadWorkspaceActionState() }

    var workspaceActions: ThreadWorkspaceActionState { Self.workspaceActionStates.state(for: self) }

    /// Prepares the workspace again, or goes on without the setup script. The messages waiting behind it run once it is ready.
    /// Only a skip names its run, as on the web (`setupRetry.ts`): the host checks the failure it was offered for.
    func retryWorkspacePreparation(runID: String?, skipsSetup: Bool) async {
        let failure = currentSetupFailure
        await perform(skipsSetup ? .skipSetup : .retry) { ops in
            let result = try await ops.retryThread(
                threadID: self.actionThreadID, skipSetup: skipsSetup ? true : nil, expectedRunID: skipsSetup ? runID : nil
            )
            guard result.accepted else { throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.setupNotRetried) }
            self.workspaceActions.retriedFailure = failure
        }
    }

    private func perform(
        _ action: ThreadWorkspaceActionState.Action, _ work: @MainActor (any GoatThreadOpsControlClientProtocol) async throws -> Void
    ) async {
        let state = workspaceActions
        guard state.running == nil, let ops = client as? any GoatThreadOpsControlClientProtocol else { return }
        state.running = action
        state.failure = nil
        defer { state.running = nil }
        do {
            try await work(ops)
        } catch {
            if !Self.isCancellation(error) {
                state.failure = (action, GoatCoreError.userFacingMessage(for: error, fallback: ThreadConversationL10n.setupNotRetried))
            }
        }
        // A failure may come after the machine changed something, so the thread is read again either way.
        await refreshSilently(afterSave: false)
    }
}

// MARK: - Messages started from the feed

@MainActor
private final class ThreadCardSends {
    var waiting: Set<String> = []
}

extension ThreadDetailViewModel {
    private static let cardSends = ThreadDetailSideStates { ThreadCardSends() }

    /// Puts the message as a quote above what is already written, as the bot chat does.
    func quoteReply(_ text: String) {
        let merged = GoatBotMessageActionsResolver.mergeQuotedReplyIntoDraft(existingDraft: draftText, messageText: text)
        if merged != draftText { draftText = merged }
        requestComposerFocus()
    }

    /// What a generated card in this thread can do. Checked when a button is tapped, so that no message has to follow the
    /// state of the connection.
    func genUiActions(openFile: (@MainActor @Sendable (String, Int?) -> Void)?) -> GenUiHostActions {
        GenUiHostActions(
            followUp: { [weak self] prompt in
                guard let self else { return }
                Task { await self.sendCardPrompt(prompt) }
            },
            composerPrefill: { [weak self] command in self?.prefillComposer(command) },
            openFile: openFile
        )
    }

    /// A command a card proposes. It waits in the composer, below what is already written, and nothing runs.
    func prefillComposer(_ command: String) {
        let text = GenUiValidator.jsTrimmed(command)
        guard !text.isEmpty else { return }
        draftText = draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? text : "\(draftText)\n\(text)"
        requestComposerFocus()
    }

    /// Sends a card's answer as a message of its own. The draft and its attachments stay as they are.
    @discardableResult
    func sendCardPrompt(_ prompt: String) async -> Bool {
        let text = GenUiValidator.jsTrimmed(prompt)
        guard !text.isEmpty else { return false }
        // A card has its own fields and no way to ask first.
        guard !ComposerSecretScanner.containsSecret(text) else {
            sendErrorMessage = SecretVaultL10n.pick("카드에 적은 글에 키가 들어 있어 보내지 않았어요. 필요하면 메시지로 직접 보내 주세요.",
                                                    "The text in the card contains a key, so it was not sent. Send it as a message if you need to.")
            return false
        }
        let sends = Self.cardSends.state(for: self)
        // A second tap on the same button while its message is on the way.
        guard sends.waiting.insert(text).inserted else { return false }
        defer { sends.waiting.remove(text) }
        // The card already reads as sent, so its message waits for the one before it.
        while isSending {
            do { try await Task.sleep(for: .milliseconds(50)) } catch { return false }
        }
        guard case .loaded = loadState, !awaitingQuestionAnswer, !turnControl.control.isProviderSubagent else {
            sendErrorMessage = ThreadConversationL10n.cardCannotSend
            return false
        }
        isSending = true
        sendErrorMessage = nil
        defer { isSending = false }
        if isMachineOffline { return await queueCardPrompt(text) }
        ThreadRunStopCoordinator.shared.clear(for: self)
        let optimistic = ThreadMessageItem(
            id: "optimistic-\(UUID().uuidString)", role: .user, authorLabel: "You", body: text, timestampLabel: ThreadDetailCopy.sending(),
            isStreaming: false, localTime: .sending
        )
        pendingOptimisticMessages.append(optimistic)
        upsertMessage(optimistic, countAsUnread: false)
        do {
            let result = try await client.dispatchMessage(
                threadID: actionThreadID, text: text, attachments: [], configuration: composerConfig,
                dispatchMode: ComposerSendPresentation.dispatchMode(trailingControlInput, action: .primary)
            )
            if case .queued(let kept) = result.message.localTime {
                showKeptMessage(kept, replacing: optimistic.id)
                return true
            }
            runState = result.runState
            silentRefreshGeneration &+= 1
            pendingOptimisticMessages.removeAll { $0.id == optimistic.id }
            recordRecentlyConfirmed(result.message)
            replaceOptimisticMessage(optimisticID: optimistic.id, with: result.message)
            return true
        } catch {
            pendingOptimisticMessages.removeAll { $0.id == optimistic.id }
            removeMessage(id: optimistic.id)
            if case GoatCoreError.environmentOffline = error { return await queueCardPrompt(text) }
            sendErrorMessage = error.localizedDescription
            return false
        }
    }

    private func queueCardPrompt(_ text: String) async -> Bool {
        do {
            let entry = try await client.queueOutboxMessage(threadID: actionThreadID, text: text, attachments: [])
            locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: entry, queuedAfter: snapshotRequestCounter))
            outboxEntries.append(entry)
            return true
        } catch {
            sendErrorMessage = error.localizedDescription
            return false
        }
    }
}

// MARK: - Provider subagents

extension ThreadDetailViewModel {
    /// The recorded work of an agent the provider runs itself. The item is looked up on every read, because a later line
    /// may carry it.
    func subagentTranscript(_ subagent: ThreadFeedSubagent) -> ThreadSubagentTranscriptModel? {
        guard let details = client as? any GoatCoreTurnItemDetailClient else { return nil }
        let scopedThreadID = inlineDiffScopedThreadID
        return ThreadSubagentTranscriptModel(title: subagent.title, modelLabel: subagent.modelLabel) { [weak self] in
            let item = self?.feedDetail?.feed?.entries.reversed().lazy.compactMap { entry -> ThreadFeedActivity? in
                if case .activity(let activity) = entry, activity.subagent?.id == subagent.id { activity } else { nil }
            }.first
            guard let item else { throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.agentNoActivity(GoatL10n.activeLocale)) }
            return try await details.loadTurnItemRawJSON(threadID: scopedThreadID, itemID: item.id, runID: item.runID)
        }
    }
}
