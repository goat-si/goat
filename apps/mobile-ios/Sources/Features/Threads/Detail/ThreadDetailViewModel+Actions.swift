import Foundation

@MainActor
extension ThreadDetailViewModel {
    // MARK: - Session Actions (`fork_thread`, `clear_session`, `edit_queued`)

    @discardableResult
    public func forkThread(runID: String? = nil) async -> ThreadSummary? {
        guard forkingRunID == nil else { return nil }
        guard let actions = ThreadSessionActionsClientResolver.resolve(client) else {
            sessionActionAlert = ComposerAlert(title: "Could not fork thread", message: "Forking is unavailable on this host.")
            return nil
        }
        let sentinel = runID ?? "__thread__"
        forkingRunID = sentinel
        sessionActionAlert = nil
        defer { forkingRunID = nil }
        do {
            let title: String?
            if case .loaded(let detail) = loadState, !detail.summary.title.isEmpty {
                title = detail.summary.title
            } else {
                title = nil
            }
            let forked = try await actions.forkThread(threadID: threadID, runID: runID, title: title)
            openedForkedThread = forked
            return forked
        } catch {
            sessionActionAlert = ComposerAlert(title: "Could not fork thread", message: error.localizedDescription)
            return nil
        }
    }

    @discardableResult
    public func clearSession() async -> Bool {
        guard !isClearingSession else { return false }
        guard let actions = ThreadSessionActionsClientResolver.resolve(client) else {
            sessionActionAlert = ComposerAlert(title: "Could not clear the session", message: "Clearing the session is unavailable on this host.")
            return false
        }
        isClearingSession = true
        sessionActionAlert = nil
        defer { isClearingSession = false }
        let requested = beginSnapshotRequest()
        do {
            let detail = try await actions.clearThreadSession(threadID: threadID)
            silentRefreshGeneration &+= 1
            applyLoadedDetail(detail, requestedAt: requested)
            return true
        } catch {
            sessionActionAlert = ComposerAlert(title: "Could not clear the session", message: error.localizedDescription)
            return false
        }
    }

    public func consumeOpenedForkedThread() {
        openedForkedThread = nil
    }

    public func dismissSessionActionAlert() {
        sessionActionAlert = nil
    }

    public func beginEditingQueuedMessage(_ entry: OutboxMessageEntry) {
        if editingQueuedEntry == nil {
            stashedDraftBeforeQueuedEdit = draftText
        }
        editingQueuedEntry = entry
        draftText = entry.text
        requestComposerFocus()
    }

    public func cancelEditingQueuedMessage() {
        guard let entry = editingQueuedEntry else { return }
        editingQueuedEntry = nil
        let stashed = stashedDraftBeforeQueuedEdit
        stashedDraftBeforeQueuedEdit = nil
        if draftText == entry.text {
            draftText = stashed ?? ""
        }
    }

    @discardableResult
    public func saveEditedQueuedMessage() async -> Bool {
        guard let entry = editingQueuedEntry, !isSavingQueuedEdit else { return false }
        let trimmed = draftText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            sendErrorMessage = "Queued message text cannot be empty."
            return false
        }
        isSavingQueuedEdit = true
        sendErrorMessage = nil
        defer { isSavingQueuedEdit = false }
        do {
            let updated: OutboxMessageEntry
            if let actions = ThreadSessionActionsClientResolver.resolve(client) {
                updated = try await actions.editQueuedMessage(threadID: threadID, entryID: entry.id, newText: trimmed)
            } else {
                updated = OutboxMessageEntry(
                    id: entry.id,
                    threadID: entry.threadID,
                    text: trimmed,
                    attachments: entry.attachments,
                    createdAt: entry.createdAt,
                    waitReason: entry.waitReason,
                    status: entry.status
                )
            }
            let mergedEntry = OutboxMessageEntry(
                id: updated.id,
                threadID: updated.threadID,
                text: updated.text,
                attachments: updated.attachments.isEmpty ? entry.attachments : updated.attachments,
                createdAt: entry.createdAt,
                waitReason: updated.waitReason,
                status: updated.status
            )
            // Never re-insert a zombie entry if the queued message already drained or was cancelled while awaiting.
            if outboxEntries.contains(where: { $0.id == mergedEntry.id }) {
                outboxEntries = ThreadQueuedMessages.replacingEntry(mergedEntry, in: outboxEntries)
                locallyQueuedOutboxEntries = locallyQueuedOutboxEntries.map { local in
                    local.entry.id == mergedEntry.id
                        ? LocallyQueuedOutboxEntry(entry: mergedEntry, queuedAfter: local.queuedAfter)
                        : local
                }
            }
            editingQueuedEntry = nil
            let stashed = stashedDraftBeforeQueuedEdit
            stashedDraftBeforeQueuedEdit = nil
            draftText = stashed ?? ""
            return true
        } catch {
            sendErrorMessage = error.localizedDescription
            return false
        }
    }

    /// Swift task cancellation, a cancelled URL request, or the calling task cancelled while it waited.
    static func isCancellation(_ error: any Error) -> Bool {
        if error is CancellationError || Task.isCancelled { return true }
        if let urlError = error as? URLError, urlError.code == .cancelled { return true }
        return false
    }

    /// Sends the draft. While a turn runs the tap steers or queues per the follow-up preference and the
    /// long-press alternate picks the other (RN `use-thread-composer-state.ts:815-867`).
    /// Returns whether the message went out (dispatched, or queued in the outbox), so the caller follows up on the
    /// send itself and never on whatever the draft holds after it (RN ThreadDetailScreen.tsx:1295-1333).
    @discardableResult
    public func sendDraft(action: ComposerSendAction = .primary) async -> Bool {
        if editingQueuedEntry != nil {
            return await saveEditedQueuedMessage()
        }
        guard !isSending, !isStagingAttachments else { return false }
        // A simultaneous approval permits drafting feedback, never bypassing a pending question.
        guard !awaitingQuestionAnswer else { return false }
        guard case .loaded(let loadedDetail) = loadState else {
            sendErrorMessage = "Cannot send while thread is not loaded."
            return false
        }
        if let scopedMachineID = machineID, loadedDetail.summary.machineID != scopedMachineID {
            sendErrorMessage = "Thread belongs to a different host."
            return false
        }
        let rawDraft = draftText
        let trimmed = rawDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let attachmentsSnapshot = stagedAttachments
        guard !trimmed.isEmpty || !attachmentsSnapshot.isEmpty else { return false }
        if let side = ComposerSideChatCommand.parse(rawDraft) {
            await startSideChat(side)
            return false
        }

        if isMachineOffline {
            return await enqueueSnapshotToOutbox(rawDraft: rawDraft, trimmed: trimmed, attachments: attachmentsSnapshot)
        }

        let dispatchMode = ComposerSendPresentation.dispatchMode(trailingControlInput, action: action)
        // The saved copies stay while this send reads them, whatever is typed meanwhile.
        pinDraftAttachments(attachmentsSnapshot)
        defer { unpinDraftAttachments(attachmentsSnapshot) }
        isSending = true
        sendErrorMessage = nil
        draftText = ""
        stagedAttachments = []
        defer { isSending = false }

        // Optimistic user message ensures the utterance never vanishes during network latency (Audit-N2 P1-4).
        let optimisticID = "optimistic-\(UUID().uuidString)"
        let attachmentSuffix = attachmentsSnapshot.isEmpty
            ? ""
            : "\n\nAttachments: " + attachmentsSnapshot.map(\.fileName).joined(separator: ", ")
        let optimisticMessage = ThreadMessageItem(
            id: optimisticID,
            role: .user,
            authorLabel: "You",
            body: trimmed + attachmentSuffix,
            timestampLabel: "Sending…",
            isStreaming: false,
            localTime: .sending
        )
        pendingOptimisticMessages.append(optimisticMessage)
        upsertMessage(optimisticMessage, countAsUnread: false)

        do {
            let result = try await client.dispatchMessage(
                threadID: threadID,
                text: trimmed,
                attachments: attachmentsSnapshot,
                configuration: composerConfig,
                dispatchMode: dispatchMode
            )
            let appended = result.message
            runState = result.runState
            // Bump ONLY silentRefreshGeneration (never explicitLoadGeneration, so concurrent load() finishes cleanly).
            silentRefreshGeneration &+= 1
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            recordSentAttachmentPreviews(from: appended)
            recordRecentlyConfirmed(appended)
            replaceOptimisticMessage(optimisticID: optimisticID, with: appended)
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
            return true
        } catch GoatCoreError.environmentOffline {
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            removeMessage(id: optimisticID)
            do {
                let queued = try await client.queueOutboxMessage(
                    threadID: threadID,
                    text: trimmed,
                    attachments: attachmentsSnapshot
                )
                locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: queued, queuedAfter: snapshotRequestCounter))
                outboxEntries.append(queued)
                sendErrorMessage = "Host offline. Queued in outbox for retry."
                return true
            } catch {
                restoreFailedDraft(rawDraft: rawDraft, attachments: attachmentsSnapshot, error: error)
                return false
            }
        } catch {
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            removeMessage(id: optimisticID)
            restoreFailedDraft(rawDraft: rawDraft, attachments: attachmentsSnapshot, error: error)
            return false
        }
    }

    public func queueCurrentDraftToOutbox() async {
        guard !isSending, !isStagingAttachments else { return }
        guard case .loaded(let loadedDetail) = loadState else {
            sendErrorMessage = "Cannot queue while thread is not loaded."
            return
        }
        if let scopedMachineID = machineID, loadedDetail.summary.machineID != scopedMachineID {
            sendErrorMessage = "Thread belongs to a different host."
            return
        }
        let rawDraft = draftText
        let trimmed = rawDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let attachmentsSnapshot = stagedAttachments
        guard !trimmed.isEmpty || !attachmentsSnapshot.isEmpty else { return }
        await enqueueSnapshotToOutbox(rawDraft: rawDraft, trimmed: trimmed, attachments: attachmentsSnapshot)
    }

    @discardableResult
    func enqueueSnapshotToOutbox(
        rawDraft: String,
        trimmed: String,
        attachments: [ComposerAttachmentItem]
    ) async -> Bool {
        isSending = true
        sendErrorMessage = nil
        pinDraftAttachments(attachments)
        defer { unpinDraftAttachments(attachments) }
        // Clear draft & attachments BEFORE suspending so newer edits typed mid-flight are never wiped.
        draftText = ""
        stagedAttachments = []
        defer { isSending = false }

        do {
            let entry = try await client.queueOutboxMessage(
                threadID: threadID,
                text: trimmed,
                attachments: attachments
            )
            // The outbox entry keeps the files pinned from here (outboxEntries didSet).
            locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: entry, queuedAfter: snapshotRequestCounter))
            outboxEntries.append(entry)
            return true
        } catch {
            restoreFailedDraft(rawDraft: rawDraft, attachments: attachments, error: error)
            return false
        }
    }

    public func retryOutboxEntry(id: String) async {
        guard !inFlightOutboxIDs.contains(id) else { return }
        inFlightOutboxIDs.insert(id)
        sendErrorMessage = nil
        defer { inFlightOutboxIDs.remove(id) }

        let attachmentsSnapshot = outboxEntries.first(where: { $0.id == id })?.attachments ?? []

        do {
            let sent = try await client.retryOutboxMessage(entryID: id)
            silentRefreshGeneration &+= 1
            if case .queued(let requeued) = sent.localTime {
                if let idx = outboxEntries.firstIndex(where: { $0.id == id }) {
                    outboxEntries[idx] = requeued
                }
                return
            }
            recordRecentlyConfirmed(sent)
            locallyQueuedOutboxEntries.removeAll { $0.entry.id == id }
            outboxEntries.removeAll { $0.id == id }
            upsertMessage(sent, countAsUnread: false)
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func cancelOutboxEntry(id: String) async {
        guard !inFlightOutboxIDs.contains(id) else { return }
        inFlightOutboxIDs.insert(id)
        sendErrorMessage = nil
        defer { inFlightOutboxIDs.remove(id) }

        let attachmentsSnapshot = outboxEntries.first(where: { $0.id == id })?.attachments ?? []

        do {
            try await client.cancelOutboxMessage(entryID: id)
            locallyQueuedOutboxEntries.removeAll { $0.entry.id == id }
            outboxEntries.removeAll { $0.id == id }
            if editingQueuedEntry?.id == id {
                cancelEditingQueuedMessage()
            }
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func stopActiveRun() async {
        guard !isStoppingRun else { return }
        isStoppingRun = true
        explicitLoadGeneration &+= 1
        silentRefreshGeneration &+= 1
        let gen = explicitLoadGeneration
        defer { isStoppingRun = false }
        let requested = beginSnapshotRequest()
        do {
            let detail = try await client.stopThreadRun(threadID: threadID)
            guard gen == explicitLoadGeneration else { return }
            applyLoadedDetail(detail, requestedAt: requested)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    /// Applies on tap (U3-33): the choice shows at once, writes reach the host one at a time in tap order, and only
    /// the newest write's answer (or its failure) changes the shown configuration. In-flight or pre-write refreshes
    /// are prevented from snapping `composerConfig` back to an older model.
    public func updateComposerConfiguration(_ next: ComposerConfiguration) async {
        configWriteGeneration &+= 1
        let generation = configWriteGeneration
        activeConfigWriteCount += 1
        lastConfigWriteSnapshotMark = max(lastConfigWriteSnapshotMark, snapshotRequestCounter)
        composerConfig = next
        sendErrorMessage = nil
        patchLoadedComposerConfig(next)
        let previous = configWriteChain
        let write = Task { @MainActor [client, threadID, machineID] in
            await previous?.value
            defer { self.activeConfigWriteCount = max(0, self.activeConfigWriteCount - 1) }
            do {
                let saved: ComposerConfiguration
                if let scopedClient = client as? any ThreadDetailResendActionsClient {
                    saved = try await scopedClient.updateThreadComposerConfiguration(
                        threadID: threadID,
                        machineID: machineID,
                        configuration: next
                    )
                } else {
                    saved = try await client.updateComposerConfiguration(threadID: threadID, configuration: next)
                }
                self.lastConfigWriteSnapshotMark = max(self.lastConfigWriteSnapshotMark, self.snapshotRequestCounter)
                self.confirmedComposerConfig = saved
                if generation == self.configWriteGeneration {
                    self.sendErrorMessage = nil
                    self.composerConfig = saved
                    self.patchLoadedComposerConfig(saved)
                }
            } catch {
                self.lastConfigWriteSnapshotMark = max(self.lastConfigWriteSnapshotMark, self.snapshotRequestCounter)
                if generation == self.configWriteGeneration {
                    self.composerConfig = self.confirmedComposerConfig
                    self.patchLoadedComposerConfig(self.confirmedComposerConfig)
                    self.sendErrorMessage = error.localizedDescription
                }
            }
        }
        configWriteChain = write
        await write.value
    }

    private func patchLoadedComposerConfig(_ config: ComposerConfiguration) {
        guard case .loaded(let existing) = loadState else { return }
        loadState = .loaded(
            existing.replacing(
                messages: existing.messages,
                activeModelLabel: config.modelLabel,
                composerConfig: config,
                outboxEntries: outboxEntries,
                isStreamingActive: existing.isStreamingActive,
                runState: existing.runState
            )
        )
    }
}
