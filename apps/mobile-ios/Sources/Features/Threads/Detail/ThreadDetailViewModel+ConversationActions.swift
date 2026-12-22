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
    /// The thread was moved to the project folder from this screen.
    var leftWorktree = false

    /// A setup that starts after the move is a new one, and its card shows how it ends.
    func setupChanged(isRunning: Bool) {
        if isRunning { leftWorktree = false }
    }
}

extension ThreadDetailViewModel {
    private static let workspaceActionStates = ThreadDetailSideStates { ThreadWorkspaceActionState() }

    var workspaceActions: ThreadWorkspaceActionState { Self.workspaceActionStates.state(for: self) }

    var canChangeWorkspace: Bool { canUseThreadOpsControl && !isMachineOffline }

    /// Prepares the workspace again, or goes on without the setup script. The messages waiting behind it run once it is ready.
    /// Only a skip names its run, as on the web (`setupRetry.ts`): the host checks the failure it was offered for.
    func retryWorkspacePreparation(runID: String?, skipsSetup: Bool) async {
        await perform(skipsSetup ? .skipSetup : .retry) { ops in
            let result = try await ops.retryThread(
                threadID: self.actionThreadID, skipSetup: skipsSetup ? true : nil, expectedRunID: skipsSetup ? runID : nil
            )
            guard result.accepted else { throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.setupNotRetried) }
        }
    }

    /// Moves the thread to the project folder. A running setup is cancelled first. Cancelling holds the queue on the machine,
    /// so the messages in it are released at the end.
    func workLocally(cancelling setup: ThreadWorktreeSetupController?) async {
        guard workspaceActions.running == nil else { return }
        if let setup, setup.heldSnapshot?.phase == .running {
            workspaceActions.running = .workLocally
            let cancelled = await setup.cancelSetup(viewModel: self)
            workspaceActions.running = nil
            // The card shows why the setup could not be cancelled.
            guard cancelled else { return }
        }
        await perform(.workLocally) { ops in
            try await self.changeToProjectFolder(ops)
            _ = try await self.client.resumeThread(threadID: self.actionThreadID)
            self.workspaceActions.leftWorktree = true
        }
    }

    /// The machine refuses the change until the cancelled setup has settled.
    private func changeToProjectFolder(_ ops: any GoatThreadOpsControlClientProtocol) async throws {
        let deadline = ContinuousClock.now + Self.setupSettleLimit
        while true {
            do {
                let result = try await ops.changeThreadWorkspace(
                    threadID: actionThreadID, strategy: .root(), expectedWorktreePath: .omit, expectedBranch: .omit
                )
                guard result.accepted else { throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.workspaceNotChanged) }
                return
            } catch {
                guard Self.isStillSettling(error), ContinuousClock.now < deadline else { throw error }
                try await Task.sleep(for: Self.setupSettlePoll)
            }
        }
    }

    static let setupSettleLimit: Duration = .seconds(15)
    static let setupSettlePoll: Duration = .milliseconds(400)

    /// The refusals of `change_thread_workspace` that pass once the setup has stopped (`commands/workspace.rs`).
    static func isStillSettling(_ error: any Error) -> Bool {
        let message = error.localizedDescription.lowercased()
        return ["stop the thread before", "thread workspace changed", "another workspace change"].contains { message.contains($0) }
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
                state.failure = (action, GoatCoreError.userFacingMessage(for: error, fallback: ThreadConversationL10n.workspaceNotChanged))
            }
        }
        // A failure may come after the machine changed something, so the thread is read again either way.
        await refreshSilently(afterSave: false)
    }
}

// MARK: - Messages started from the feed

extension ThreadDetailViewModel {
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
        guard !text.isEmpty, !isSending, case .loaded = loadState else { return false }
        guard !awaitingQuestionAnswer, !turnControl.control.isProviderSubagent else {
            sendErrorMessage = ThreadConversationL10n.cardCannotSend
            return false
        }
        isSending = true
        sendErrorMessage = nil
        defer { isSending = false }
        if isMachineOffline { return await queueCardPrompt(text) }
        ThreadRunStopCoordinator.shared.clear(for: self)
        let optimistic = ThreadMessageItem(
            id: "optimistic-\(UUID().uuidString)", role: .user, authorLabel: "You", body: text, timestampLabel: "Sending…",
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
