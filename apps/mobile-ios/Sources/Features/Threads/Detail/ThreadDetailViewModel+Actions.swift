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
        if let intercept = resolveTypedSlashIntercept(text: rawDraft, attachmentCount: attachmentsSnapshot.count) {
            await executeTypedSlashIntercept(intercept)
            return false
        }

        if isMachineOffline {
            return await enqueueSnapshotToOutbox(rawDraft: rawDraft, trimmed: trimmed, attachments: attachmentsSnapshot)
        }

        // Starting a new turn clears any prior run's stop/unresponsive state so a fresh turn never inherits it.
        ThreadRunStopCoordinator.shared.clear(for: self)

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
        if ComposerSideChatCommand.parse(rawDraft) != nil
            || resolveTypedSlashIntercept(text: rawDraft, attachmentCount: attachmentsSnapshot.count) != nil {
            return
        }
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
        let activeRunID = activeRunIDForStop
        ThreadRunStopCoordinator.shared.beginStop(for: self, runID: activeRunID)
        explicitLoadGeneration &+= 1
        silentRefreshGeneration &+= 1
        let gen = explicitLoadGeneration
        defer { isStoppingRun = false }
        let requested = beginSnapshotRequest()
        do {
            let detail = try await client.stopThreadRun(threadID: threadID)
            if gen != explicitLoadGeneration {
                if !isStreamingActive && !runState.canStop {
                    ThreadRunStopCoordinator.shared.clear(for: self)
                }
                return
            }
            applyLoadedDetail(detail, requestedAt: requested)
            if !isStreamingActive && !runState.canStop {
                ThreadRunStopCoordinator.shared.clear(for: self)
            }
        } catch {
            sendErrorMessage = error.localizedDescription
            // Match RN `ThreadDetailScreen.tsx:582-598`: clear pending stop on interrupt RPC failure so user can retry.
            ThreadRunStopCoordinator.shared.clear(for: self)
        }
    }

    // MARK: - Typed Slash Command Intercepts (P0-D1, RN `composerSendIntercept.ts:4-23`)

    public func configureSlashInterceptHandlers(_ handlers: ComposerSlashInterceptHandlers) {
        ThreadSlashInterceptRegistry.shared.set(handlers, for: self)
    }

    public func clearSlashInterceptHandlers() {
        ThreadSlashInterceptRegistry.shared.remove(for: self)
    }

    func resolveTypedSlashIntercept(text: String, attachmentCount: Int) -> ComposerSendInterceptKind? {
        let handlers = ThreadSlashInterceptRegistry.shared.handlers(for: self)
        return ComposerSendIntercept.resolve(
            ComposerSendInterceptInput(
                text: text,
                attachmentCount: attachmentCount,
                usageLimitsOffered: handlers.usageLimitsOffered,
                inThread: true,
                boardOffered: handlers.boardOffered
            )
        )
    }

    private func executeTypedSlashIntercept(_ intercept: ComposerSendInterceptKind) async {
        let handlers = ThreadSlashInterceptRegistry.shared.handlers(for: self)
        switch intercept {
        case .status:
            draftText = ""
            handlers.onOpenStatus?()
        case .board:
            draftText = ""
            handlers.onOpenBoard?()
        case .usageLimits:
            if handlers.onOpenUsageLimits?() == true {
                draftText = ""
            }
        case .fork:
            if canForkThread {
                draftText = ""
                _ = await forkThread()
            } else if isMachineOffline || connection.phase != .connected {
                sessionActionAlert = ComposerAlert(
                    title: "Could not fork thread",
                    message: "Connect to this environment to fork this thread."
                )
            } else {
                _ = await forkThread()
            }
        case .clear:
            if canClearSession {
                draftText = ""
                _ = await clearSession()
            } else if isMachineOffline || connection.phase != .connected {
                sessionActionAlert = ComposerAlert(
                    title: "Could not clear the session",
                    message: "Connect to this environment to clear the session."
                )
            } else {
                let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
                let isRemote = ThreadFloatingControlLogic.isRemoteMachineThread(threadID)
                    || ThreadFloatingControlLogic.isRemoteMachineThread(rawThreadID)
                sessionActionAlert = ComposerAlert(
                    title: "Could not clear the session",
                    message: isRemote
                        ? "Clearing a session is only supported on the local paired host."
                        : "Clearing the session is unavailable on this host."
                )
            }
        }
    }

    // MARK: - Force Stop (`orchestration_change` op: `force_stop`, P1-D1)

    /// Active run identifier from the projected thread feed when a run is still in progress.
    public var activeRunIDForStop: String? {
        guard case .loaded(let detail) = loadState,
              let latest = detail.feed?.latestRun,
              latest.status == .running || isStreamingActive || runState.canStop,
              !latest.runID.isEmpty else {
            return nil
        }
        return latest.runID
    }

    /// True when the backing client supports `force_stop` on this local, connected thread.
    public var canForceStopThread: Bool {
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        return isDetailLoaded
            && !isMachineOffline
            && connection.phase == .connected
            && !ThreadFloatingControlLogic.isRemoteMachineThread(threadID)
            && !ThreadFloatingControlLogic.isRemoteMachineThread(rawThreadID)
            && ThreadForceStopClientResolver.resolve(client) != nil
    }

    public var isForceStoppingRun: Bool {
        ThreadRunStopCoordinator.shared.isForceStopping(for: self)
    }

    var activeRunStopState: FloatingWorkingStatusInput.Stop? {
        ThreadRunStopCoordinator.shared.effectiveStopState(for: self)
    }

    @discardableResult
    public func forceStopActiveRun(runID: String? = nil) async -> Bool {
        guard !isForceStoppingRun else { return false }
        guard let forceClient = ThreadForceStopClientResolver.resolve(client) else {
            sessionActionAlert = ComposerAlert(
                title: "Could not force stop the agent",
                message: "Force stop is unavailable on this host."
            )
            return false
        }
        let targetRunID = runID
            ?? ThreadRunStopCoordinator.shared.trackedRunID(for: self)
            ?? activeRunIDForStop
        ThreadRunStopCoordinator.shared.setForceStopping(true, for: self)
        sessionActionAlert = nil
        explicitLoadGeneration &+= 1
        silentRefreshGeneration &+= 1
        let gen = explicitLoadGeneration
        let requested = beginSnapshotRequest()
        do {
            let response = try await forceClient.forceStopThread(threadID: threadID, runID: targetRunID)
            ThreadRunStopCoordinator.shared.clear(for: self)
            if let detail = try? await client.loadThreadDetail(threadID: threadID, machineID: machineID),
               gen == explicitLoadGeneration {
                applyLoadedDetail(detail, requestedAt: requested)
            }
            if let notice = Self.forceStopOutcomeAlert(for: response) {
                sessionActionAlert = notice
            }
            return true
        } catch {
            ThreadRunStopCoordinator.shared.setForceStopping(false, for: self)
            if !Self.isCancellation(error) {
                sessionActionAlert = ComposerAlert(
                    title: "Could not force stop the agent",
                    message: error.localizedDescription
                )
            }
            return false
        }
    }

    static func forceStopOutcomeAlert(for response: ThreadForceStopResponse) -> ComposerAlert? {
        let normalized = (response.outcome ?? response.status).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if normalized == "releasing" || normalized == "pending" {
            return ComposerAlert(
                title: "Turn stopped; the agent is still shutting down",
                message: "The stop request was accepted and the agent process is finishing shutdown."
            )
        }
        if normalized == "shared" {
            let count = response.sharedWithThreadIDs.count
            let message: String = if count == 0 {
                "Newer work is using it."
            } else if count == 1 {
                "It is shared with 1 working thread. Stop that thread to free it."
            } else {
                "It is shared with \(count) working threads. Stop those to free it."
            }
            return ComposerAlert(
                title: "Turn stopped; the agent process kept running",
                message: message
            )
        }
        return nil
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

// MARK: - Typed Slash Command Intercept Contract (RN `composerSendIntercept.ts:4-23`)

public enum ComposerSendInterceptKind: String, Sendable, Equatable {
    case status
    case board
    case usageLimits = "usage-limits"
    case fork
    case clear
}

public struct ComposerSendInterceptInput: Sendable, Equatable {
    public var text: String
    public var attachmentCount: Int
    public var usageLimitsOffered: Bool
    public var inThread: Bool
    public var boardOffered: Bool

    public init(
        text: String,
        attachmentCount: Int = 0,
        usageLimitsOffered: Bool = false,
        inThread: Bool = true,
        boardOffered: Bool = false
    ) {
        self.text = text
        self.attachmentCount = attachmentCount
        self.usageLimitsOffered = usageLimitsOffered
        self.inThread = inThread
        self.boardOffered = boardOffered
    }
}

public enum ComposerSendIntercept {
    public static func isUsageLimitsCommand(_ text: String) -> Bool {
        let lower = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return lower == "/usage" || lower == "/usage-limits"
    }

    public static func resolve(_ input: ComposerSendInterceptInput) -> ComposerSendInterceptKind? {
        let trimmedLower = input.text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if trimmedLower == "/status" { return .status }
        if input.boardOffered && trimmedLower == "/board" && input.attachmentCount == 0 { return .board }
        if input.usageLimitsOffered && isUsageLimitsCommand(trimmedLower) && input.attachmentCount == 0 {
            return .usageLimits
        }
        // Attachments stay in the draft for the next message (RN `composerSendIntercept.ts:19-20`).
        if input.inThread && trimmedLower == "/fork" { return .fork }
        if input.inThread && trimmedLower == "/clear" && input.attachmentCount == 0 { return .clear }
        return nil
    }
}

@MainActor
public struct ComposerSlashInterceptHandlers {
    public var boardOffered: Bool
    public var usageLimitsOffered: Bool
    public var onOpenStatus: (() -> Void)?
    public var onOpenBoard: (() -> Void)?
    public var onOpenUsageLimits: (() -> Bool)?

    public init(
        boardOffered: Bool = false,
        usageLimitsOffered: Bool = false,
        onOpenStatus: (() -> Void)? = nil,
        onOpenBoard: (() -> Void)? = nil,
        onOpenUsageLimits: (() -> Bool)? = nil
    ) {
        self.boardOffered = boardOffered
        self.usageLimitsOffered = usageLimitsOffered
        self.onOpenStatus = onOpenStatus
        self.onOpenBoard = onOpenBoard
        self.onOpenUsageLimits = onOpenUsageLimits
    }
}

@MainActor
final class ThreadSlashInterceptRegistry {
    static let shared = ThreadSlashInterceptRegistry()

    private struct Entry {
        weak var owner: ThreadDetailViewModel?
        var handlers: ComposerSlashInterceptHandlers
    }

    private var entries: [ObjectIdentifier: Entry] = [:]

    func set(_ handlers: ComposerSlashInterceptHandlers, for viewModel: ThreadDetailViewModel) {
        prune()
        entries[ObjectIdentifier(viewModel)] = Entry(owner: viewModel, handlers: handlers)
    }

    func remove(for viewModel: ThreadDetailViewModel) {
        remove(forID: ObjectIdentifier(viewModel))
    }

    func remove(forID key: ObjectIdentifier) {
        entries.removeValue(forKey: key)
        prune()
    }

    func handlers(for viewModel: ThreadDetailViewModel) -> ComposerSlashInterceptHandlers {
        prune()
        guard let entry = entries[ObjectIdentifier(viewModel)], entry.owner === viewModel else {
            return ComposerSlashInterceptHandlers()
        }
        return entry.handlers
    }

    private func prune() {
        entries = entries.filter { $0.value.owner != nil }
    }
}

// MARK: - Force Stop Client Contract (`orchestration_change` op: `force_stop`)

public struct ThreadForceStopResponse: Sendable, Equatable {
    public let status: String
    public let outcome: String?
    public let sharedWithThreadIDs: [String]

    public init(status: String, outcome: String? = nil, sharedWithThreadIDs: [String] = []) {
        self.status = status
        self.outcome = outcome
        self.sharedWithThreadIDs = sharedWithThreadIDs
    }
}

public protocol ThreadForceStopClient: Sendable {
    var supportsThreadForceStop: Bool { get }
    func forceStopThread(threadID: String, runID: String?) async throws -> ThreadForceStopResponse
}

public enum ThreadForceStopClientResolver {
    public static func resolve(_ client: any GoatCoreClientProtocol) -> (any ThreadForceStopClient)? {
        if let direct = client as? any ThreadForceStopClient, direct.supportsThreadForceStop {
            return direct
        }
        if let forwarding = client as? any GoatCoreClientForwarding,
           let ready = forwarding.readyForwardingTarget,
           let resolved = resolve(ready) {
            return resolved
        }
        return nil
    }
}

extension LiveGoatCoreClient: ThreadForceStopClient {
    public var supportsThreadForceStop: Bool { true }

    public func forceStopThread(threadID: String, runID: String?) async throws -> ThreadForceStopResponse {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        guard target.remoteMachineWire == nil else {
            throw GoatCoreError.rpcFailure(message: "Force stop is only supported on the local paired host.")
        }
        let envID = target.transportEnvironmentID
        var inputPayload: [String: Any] = ["threadId": target.wireThreadID]
        if let runID = runID?.trimmingCharacters(in: .whitespacesAndNewlines), !runID.isEmpty {
            inputPayload["runId"] = runID
        }
        let params: [String: Any] = [
            "request": [
                "op": "force_stop",
                "input": inputPayload,
            ],
        ]
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "orchestration_change",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let valueObj = (root["value"] as? [String: Any]) ?? root
        let forceStopObj = (valueObj["forceStop"] as? [String: Any]) ?? valueObj
        let status = (forceStopObj["status"] as? String) ?? "stopped"
        let outcome = forceStopObj["outcome"] as? String
        let shared = (forceStopObj["sharedWithThreadIds"] as? [String]) ?? []
        return ThreadForceStopResponse(status: status, outcome: outcome, sharedWithThreadIDs: shared)
    }
}

extension CutoverGatedGoatCoreClient: ThreadForceStopClient {
    public var supportsThreadForceStop: Bool { true }

    public func forceStopThread(threadID: String, runID: String?) async throws -> ThreadForceStopResponse {
        try await gated("force stopping thread") { underlying in
            guard let forceClient = underlying as? any ThreadForceStopClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "forceStopThread")
            }
            return try await forceClient.forceStopThread(threadID: threadID, runID: runID)
        }
    }
}

extension DeferredLiveGoatCoreClient: ThreadForceStopClient {
    var supportsThreadForceStop: Bool {
        guard let ready = resolvedClientIfReady() else { return true }
        return (ready as? any ThreadForceStopClient)?.supportsThreadForceStop ?? false
    }

    func forceStopThread(threadID: String, runID: String?) async throws -> ThreadForceStopResponse {
        guard let forceClient = resolveForPenPairing() as? any ThreadForceStopClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "forceStopThread")
        }
        return try await forceClient.forceStopThread(threadID: threadID, runID: runID)
    }
}
