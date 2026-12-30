import Foundation

/// Pure queue row controls & reorder math (RN `threadQueueControlPresentation.ts:24-60`).
public enum ThreadQueueControlLogic {
    public enum MoveDirection: Sendable, Equatable {
        case up
        case down
    }

    public struct RowControls: Sendable, Equatable {
        public let canMoveUp: Bool
        public let canMoveDown: Bool
        public let canPromoteToSteer: Bool
        public let canEdit: Bool
        public let canRemove: Bool
    }

    public static func rowControls(
        index: Int,
        count: Int,
        busy: Bool,
        isEditing: Bool,
        canReorder: Bool,
        canPromoteToSteer: Bool
    ) -> RowControls {
        let enabled = !busy
        return RowControls(
            canMoveUp: enabled && canReorder && index > 0,
            canMoveDown: enabled && canReorder && index < count - 1,
            canPromoteToSteer: enabled && canPromoteToSteer && !isEditing,
            canEdit: enabled && !isEditing,
            canRemove: enabled
        )
    }

    public static func reorderedIDs(
        from ids: [String],
        movingID id: String,
        direction: MoveDirection
    ) -> [String]? {
        guard let idx = ids.firstIndex(of: id) else { return nil }
        let target: Int
        switch direction {
        case .up:
            guard idx > 0 else { return nil }
            target = idx - 1
        case .down:
            guard idx < ids.count - 1 else { return nil }
            target = idx + 1
        }
        var next = ids
        next.swapAt(idx, target)
        return next
    }

    public static func applyingOrder(
        _ orderedIDs: [String],
        to inputs: [ThreadQueuedInputSummary]
    ) -> [ThreadQueuedInputSummary] {
        let byID = Dictionary(inputs.map { ($0.inputID, $0) }, uniquingKeysWith: { first, _ in first })
        var ordered: [ThreadQueuedInputSummary] = []
        ordered.reserveCapacity(inputs.count)
        var seen: Set<String> = []
        for id in orderedIDs {
            if let entry = byID[id], seen.insert(id).inserted {
                ordered.append(entry)
            }
        }
        for entry in inputs where seen.insert(entry.inputID).inserted {
            ordered.append(entry)
        }
        return ordered
    }
}

/// Wires the 4 existing `GoatThreadOpsControlClientProtocol` queue & revert RPCs into `ThreadDetailViewModel` (S2-10):
/// `reorderQueuedMessages`, `promoteQueuedToSteer`, `stopHeldTurn`, and `revertThreadCheckpoint`.
/// Host queue RPCs strictly operate on server `hostQueuedInputs` (`inputId`s), never local offline `outbox-*` IDs (P1-8).
@MainActor
extension ThreadDetailViewModel {
    public func beginEditingQueuedMessage(_ entry: OutboxMessageEntry) {
        if editingQueuedEntry == nil {
            stashedDraftBeforeQueuedEdit = draftText
        }
        editingQueuedEntry = entry
        draftText = queuedEditText(entry.quotedText.body)
        requestComposerFocus()
    }

    public func cancelEditingQueuedMessage() {
        guard let entry = editingQueuedEntry else { return }
        editingQueuedEntry = nil
        let stashed = stashedDraftBeforeQueuedEdit
        stashedDraftBeforeQueuedEdit = nil
        if draftText == queuedEditText(entry.quotedText.body) {
            draftText = stashed ?? ""
        } else {
            addReviewComments(from: stashed ?? "")
        }
    }

    public var canUseThreadOpsControl: Bool {
        client is any GoatThreadOpsControlClientProtocol
    }

    /// False on a phone: the host refuses revert_checkpoint and its undo there (phone_policy.rs:792).
    public var canRevertCheckpoint: Bool {
        ThreadHeaderLogic.phoneAllowed([.revertCheckpoint]).contains(.revertCheckpoint)
            && canUseThreadOpsControl && !isMachineOffline && !isStreamingActive
    }

    public var canUndoLastCheckpointRevert: Bool {
        lastCheckpointRevertResult?.undoAvailable == true && !isMachineOffline
    }

    @discardableResult
    public func moveQueuedMessageUp(id: String) async -> Bool {
        guard let nextIDs = ThreadQueueControlLogic.reorderedIDs(
            from: hostQueuedInputs.map(\.inputID),
            movingID: id,
            direction: .up
        ) else { return false }
        return await reorderQueuedMessages(inputIDs: nextIDs)
    }

    @discardableResult
    public func moveQueuedMessageDown(id: String) async -> Bool {
        guard let nextIDs = ThreadQueueControlLogic.reorderedIDs(
            from: hostQueuedInputs.map(\.inputID),
            movingID: id,
            direction: .down
        ) else { return false }
        return await reorderQueuedMessages(inputIDs: nextIDs)
    }

    @discardableResult
    public func reorderQueuedMessages(inputIDs: [String]) async -> Bool {
        guard !isQueueMutating, !inputIDs.isEmpty else { return false }
        // Never send local offline `outbox-*` IDs to host `reorder_queued` (P1-8).
        guard inputIDs.allSatisfy({ !$0.hasPrefix("outbox-") }) else { return false }
        guard let ops = client as? any GoatThreadOpsControlClientProtocol else {
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Could not reorder queue"),
                message: GoatL10n.sourceText("Queue reordering is unavailable on this host.")
            )
            return false
        }
        isQueueMutating = true
        defer { isQueueMutating = false }
        do {
            let snap = try await ops.reorderQueuedMessages(
                threadID: actionThreadID,
                inputIDs: inputIDs,
                expectedQueueRevision: currentQueueRevision
            )
            silentRefreshGeneration &+= 1
            queueRevision = snap.queueRevision
            if !snap.queuedInputs.isEmpty {
                adoptQueuedInputs(snap.queuedInputs)
            } else {
                hostQueuedInputs = ThreadQueueControlLogic.applyingOrder(inputIDs, to: hostQueuedInputs)
            }
            return true
        } catch {
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Could not reorder queue"),
                message: error.localizedDescription
            )
            return false
        }
    }

    @discardableResult
    public func promoteQueuedMessageToSteer(id: String) async -> Bool {
        guard !isQueueMutating, !id.isEmpty, !id.hasPrefix("outbox-") else { return false }
        guard let ops = client as? any GoatThreadOpsControlClientProtocol else {
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Could not steer queued message"),
                message: GoatL10n.sourceText("Promoting queued messages is unavailable on this host.")
            )
            return false
        }
        isQueueMutating = true
        inFlightOutboxIDs.insert(id)
        turnControl.steerRefusals[id] = nil
        defer {
            isQueueMutating = false
            inFlightOutboxIDs.remove(id)
        }
        do {
            let result = try await ops.promoteQueuedToSteer(threadID: actionThreadID, inputID: id)
            silentRefreshGeneration &+= 1
            if let snap = result.queueState {
                queueRevision = snap.queueRevision
                adoptQueuedInputs(snap.queuedInputs)
            } else if result.accepted {
                hostQueuedInputs.removeAll { $0.inputID == id }
            }
            await refreshSilently()
            if !result.accepted {
                turnControl.steerRefusals[id] = GoatL10n.sourceText("The agent can't take it right now, so it stays in the queue.")
            }
            return result.accepted
        } catch {
            // The reason stays on the row it is about.
            if !Self.isCancellation(error) { turnControl.steerRefusals[id] = error.localizedDescription }
            return false
        }
    }

    @discardableResult
    public func stopHeldTurn(nativeTurnID: String) async -> ThreadStopHeldTurnOutcome? {
        let trimmed = nativeTurnID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !isStoppingRun else { return nil }
        guard let ops = client as? any GoatThreadOpsControlClientProtocol else {
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Could not stop the Codex turn"),
                message: GoatL10n.sourceText("Stopping held turns is unavailable on this host.")
            )
            return nil
        }
        isStoppingRun = true
        defer { isStoppingRun = false }
        do {
            let outcome = try await ops.stopHeldTurn(threadID: actionThreadID, nativeTurnID: trimmed)
            heldNativeTurnID = nil
            switch outcome {
            case .stopping:
                sessionActionAlert = ComposerAlert(
                    title: GoatL10n.sourceText("Codex is stopping the turn"),
                    message: GoatL10n.sourceText("Your message starts once it ends.")
                )
            case .none:
                sessionActionAlert = ComposerAlert(
                    title: GoatL10n.sourceText("That Codex turn no longer holds this thread"),
                    message: ""
                )
            case .stopped:
                break
            }
            await refreshSilently()
            return outcome
        } catch {
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Could not stop the Codex turn"),
                message: error.localizedDescription
            )
            return nil
        }
    }

    @discardableResult
    public func revertCheckpoint(
        turn: Int?,
        restoreFiles: Bool,
        undo: Bool? = false
    ) async -> ThreadCheckpointRevertResult? {
        guard !isRevertingCheckpoint else { return nil }
        lastCheckpointRevertError = nil
        guard let ops = client as? any GoatThreadOpsControlClientProtocol else {
            let message = GoatL10n.sourceText("Checkpoint revert is unavailable on this host.")
            lastCheckpointRevertError = message
            sessionActionAlert = ComposerAlert(title: GoatL10n.sourceText("Could not revert checkpoint"), message: message)
            return nil
        }
        isRevertingCheckpoint = true
        defer { isRevertingCheckpoint = false }
        do {
            let result = try await ops.revertThreadCheckpoint(
                threadID: actionThreadID,
                turn: turn,
                restoreFiles: restoreFiles,
                undo: undo
            )
            lastCheckpointRevertResult = result
            lastCheckpointRevertError = nil
            await refreshSilently()
            return result
        } catch {
            let message = error.localizedDescription
            lastCheckpointRevertError = message
            if !isCheckpointRevertSheetPresented {
                sessionActionAlert = ComposerAlert(title: GoatL10n.sourceText("Could not revert checkpoint"), message: message)
            }
            return nil
        }
    }

    @discardableResult
    public func undoLastCheckpointRevert() async -> ThreadCheckpointRevertResult? {
        guard let last = lastCheckpointRevertResult, last.undoAvailable else { return nil }
        return await revertCheckpoint(turn: nil, restoreFiles: last.restoredFiles, undo: true)
    }

    // MARK: - Host-Queued Edit / Cancel (S1-P0-3) & Local Outbox `editPending` (S2-P2-1)

    /// Begins editing a host-queued input (`edit_queued`) inside the composer.
    public func beginEditingHostQueuedInput(_ input: ThreadQueuedInputSummary) {
        let entry = OutboxMessageEntry(
            id: input.inputID,
            threadID: threadID,
            text: input.text,
            attachments: [],
            createdAt: Date(),
            status: .queued,
            quote: input.quote
        )
        beginEditingQueuedMessage(entry)
    }

    /// Cancels a host-queued input directly via `cancel_queued`, propagating host RPC failures
    /// instead of requiring a local SQLite outbox row or swallowing errors (S1-P0-3).
    @discardableResult
    public func cancelHostQueuedInput(id: String) async -> Bool {
        let trimmed = id.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              !trimmed.hasPrefix("outbox-"),
              !isQueueMutating,
              !inFlightOutboxIDs.contains(trimmed) else { return false }
        isQueueMutating = true
        inFlightOutboxIDs.insert(trimmed)
        sendErrorMessage = nil
        defer {
            isQueueMutating = false
            inFlightOutboxIDs.remove(trimmed)
        }
        do {
            if let hostCancel = client as? any ThreadHostQueueCancelClient {
                try await hostCancel.cancelHostQueuedInput(
                    threadID: threadID,
                    machineID: machineID,
                    inputID: trimmed
                )
            } else {
                try await client.cancelOutboxMessage(entryID: trimmed)
            }
            silentRefreshGeneration &+= 1
            hostQueuedInputs.removeAll { $0.inputID == trimmed }
            locallyQueuedOutboxEntries.removeAll { $0.entry.id == trimmed }
            outboxEntries.removeAll { $0.id == trimmed }
            if editingQueuedEntry?.id == trimmed {
                cancelEditingQueuedMessage()
            }
            return true
        } catch {
            let message = GoatCoreError.userFacingMessage(for: error)
            sendErrorMessage = message
            sessionActionAlert = ComposerAlert(
                title: GoatL10n.sourceText("Could not cancel queued message"),
                message: message
            )
            return false
        }
    }

    /// The thread ID every action sends. A deep link opens a thread by its plain ID and names the machine beside it. The live
    /// client sends a plain ID to the machine on screen, so the ID has to carry its own. The preview client stores threads by
    /// their plain ID.
    var actionThreadID: String {
        guard HostScopedThreadID.environmentID(from: threadID) == nil, servesSeveralMachines else { return threadID }
        var machine = machineID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if machine.isEmpty, case .loaded(let detail) = loadState { machine = detail.summary.machineID }
        // A relayed ID already names its machine, and the client finds the way there by it.
        if ComposerRemoteThreadIDParser.parse(threadID).remoteNodeID == machine { return threadID }
        return Self.scopedThreadIDForSessionAction(threadID: threadID, machineID: machine)
    }

    private var servesSeveralMachines: Bool {
        if Self.readyLiveClient(client) != nil { return true }
        return (client as? any GoatCoreClientForwarding).map { $0.readyForwardingTarget == nil } ?? false
    }

    static func scopedThreadIDForSessionAction(threadID: String, machineID: String?) -> String {
        if HostScopedThreadID.environmentID(from: threadID) != nil {
            return threadID
        }
        if let env = machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !env.isEmpty {
            return HostScopedThreadID.format(environmentID: env, threadID: threadID)
        }
        return threadID
    }

    /// Pulls a local pending/failed outbox entry (text + attachments) back into the composer and
    /// cancels the outbox entry atomically, rolling back the draft if cancellation fails (S2-P2-1,
    /// parity with Android `ThreadViewModel.editPending`).
    @discardableResult
    public func editPendingOutboxEntry(id: String) async -> Bool {
        guard editingQueuedEntry == nil,
              id.hasPrefix("outbox-"),
              !id.hasPrefix("new-thread-"),
              !inFlightOutboxIDs.contains(id),
              let entry = outboxEntries.first(where: { $0.id == id }),
              entry.status != .sending else {
            return false
        }
        // An uploaded file is only named in the message and may be gone from the phone. The text is edited in place.
        if entry.attachments.contains(where: { $0.localURI.trimmingCharacters(in: .whitespaces).isEmpty }) {
            beginEditingQueuedMessage(entry)
            return true
        }
        inFlightOutboxIDs.insert(id)
        defer { inFlightOutboxIDs.remove(id) }
        sendErrorMessage = nil
        let live = Self.readyLiveClient(client)
        var attempts = 0
        do {
            let scopedID = Self.scopedThreadIDForSessionAction(threadID: threadID, machineID: machineID)
            attempts = try await live?.confirmEditable(threadID: scopedID, entryID: id, environmentID: nil) ?? 0
        } catch {
            sendErrorMessage = GoatCoreError.userFacingMessage(for: error)
            return false
        }
        guard editingQueuedEntry == nil, outboxEntries.contains(where: { $0.id == id }) else { return false }
        let isKo = GoatL10n.isKoreanLocale(GoatL10n.activeLocale)
        let previousQuote = composerQuote, returnedQuote = entry.quotedText.composerQuote
        // The message box holds one quote, and it must not go with the words of a message that has none.
        guard previousQuote == nil || previousQuote == returnedQuote else {
            sendErrorMessage = GoatQuoteL10n.composerHasQuote(GoatL10n.activeLocale)
            return false
        }
        let mergedText = Self.mergedPendingEditDraftText(currentDraft: draftText, pendingText: ThreadUserMessageText.draft(entry.quotedText.body))
        let uniqueIncoming = entry.attachments.filter { incoming in
            !stagedAttachments.contains(where: { $0.id == incoming.id })
        }
        if stagedAttachments.count + uniqueIncoming.count > Self.maxAttachmentsPerMessage {
            sendErrorMessage = GoatL10n.sourceText("Remove attachments from the composer before editing this message.")
            return false
        }
        let combinedAttachments = stagedAttachments + uniqueIncoming
        let totalImageBytes = Self.totalImageAttachmentBytes(for: combinedAttachments)
        if totalImageBytes > Self.maxTotalImageAttachmentBytes {
            sendErrorMessage = Self.totalImageLimitErrorMessage(isKorean: isKo)
            return false
        }

        let previousDraft = draftText
        let previousAttachments = stagedAttachments
        pinDraftAttachments(entry.attachments)
        defer { unpinDraftAttachments(entry.attachments) }

        isRestoringDraft = true
        draftText = mergedText
        composerQuote = returnedQuote
        stagedAttachments = combinedAttachments
        isRestoringDraft = false
        persistDraft()

        do {
            if let live {
                try await live.takeBackForEdit(entryID: id, environmentID: nil, attempts: attempts)
            } else {
                try await client.cancelOutboxMessage(entryID: id)
            }
            silentRefreshGeneration &+= 1
            locallyQueuedOutboxEntries.removeAll { $0.entry.id == id }
            outboxEntries.removeAll { $0.id == id }
            reopenPlan(answeredBy: id)
            requestComposerFocus()
            return true
        } catch {
            // Roll back draft only if the person has not edited it while awaiting cancellation.
            if draftText == mergedText && stagedAttachments == combinedAttachments {
                isRestoringDraft = true
                draftText = previousDraft
                composerQuote = previousQuote
                stagedAttachments = previousAttachments
                isRestoringDraft = false
                persistDraft()
            }
            sendErrorMessage = GoatCoreError.userFacingMessage(for: error)
            return false
        }
    }

    static func mergedPendingEditDraftText(currentDraft: String, pendingText: String) -> String {
        if pendingText.isEmpty { return currentDraft }
        if currentDraft.isEmpty { return pendingText }
        if currentDraft == pendingText || currentDraft.hasSuffix("\n\n\(pendingText)") {
            return currentDraft
        }
        return "\(currentDraft)\n\n\(pendingText)"
    }

    /// Queues an app-proposed message on this conversation without touching the composer's draft, through the same client call
    /// the composer's queued send uses (RN `enqueueThreadOutboxMessage` with `dispatchMode: "queue"`, `McpAppWebView.tsx:542-565`).
    /// The conversation must still be the one the app was shown in.
    func queueMcpAppMessage(_ text: String, in scope: String? = nil) async throws {
        guard await agreesToAIData(in: scope ?? aiDataFeedScope) else {
            throw ThreadMcpAppHostRefusal(message: "The message was not sent. The person did not agree to the AI provider.")
        }
        guard case .loaded(let detail) = loadState,
              machineID == nil || detail.summary.machineID == machineID else {
            throw ThreadMcpAppHostRefusal(message: GoatL10n.sourceText("The conversation changed. Try again."))
        }
        let entry = try await client.queueOutboxMessage(threadID: actionThreadID, text: text, attachments: [])
        locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: entry, queuedAfter: snapshotRequestCounter))
        outboxEntries.append(entry)
    }
}

/// Localized EN/KO blocker classification for `clear_session` (`reset_preflight_blocker` in
/// `crates/goat2-host-core/src/core/actor/clear_session.rs:14-38`, S1-P1-6).
public enum ClearSessionBlockerKind: Sendable, Equatable {
    case forking
    case resendHold
    case steerInFlight
    case offline
    case remoteUnsupported
    case unavailable
    case generic
}

public enum ClearSessionBlockerPresentation {
    public struct ClassifiedBlocker: Sendable, Equatable {
        public let kind: ClearSessionBlockerKind
        public let alert: ComposerAlert
    }

    public static func classify(
        error: any Error,
        locale: Locale = GoatL10n.activeLocale
    ) -> ClassifiedBlocker {
        if case GoatCoreError.environmentOffline = error {
            return ClassifiedBlocker(kind: .offline, alert: offlineAlert(locale: locale))
        }
        let raw = GoatCoreError.userFacingMessage(for: error)
        let lower = raw.lowercased()
        if lower.contains("being forked") || lower.contains("fork is made") {
            return ClassifiedBlocker(
                kind: .forking,
                alert: ComposerAlert(
                    title: GoatL10n.sourceText("Cannot clear session yet", locale: locale),
                    message: GoatL10n.sourceText("This thread is being forked. Wait for the fork to finish, then try clearing the session again.", locale: locale)
                )
            )
        }
        if lower.contains("unconfirmed message") || (lower.contains("resend") && lower.contains("drop")) {
            return ClassifiedBlocker(
                kind: .resendHold,
                alert: ComposerAlert(
                    title: GoatL10n.sourceText("Resolve unconfirmed message first", locale: locale),
                    message: GoatL10n.sourceText("Resend or drop the unconfirmed message before clearing the session.", locale: locale)
                )
            )
        }
        if lower.contains("steer") && (lower.contains("in flight") || lower.contains("settles")) {
            return ClassifiedBlocker(
                kind: .steerInFlight,
                alert: ComposerAlert(
                    title: GoatL10n.sourceText("Cannot clear session yet", locale: locale),
                    message: GoatL10n.sourceText("A steering message is still in flight. Wait for it to settle, then try clearing the session again.", locale: locale)
                )
            )
        }
        if lower.contains("only supported on the local paired host") {
            return ClassifiedBlocker(kind: .remoteUnsupported, alert: remoteUnsupportedAlert(locale: locale))
        }
        return ClassifiedBlocker(
            kind: .generic,
            alert: ComposerAlert(
                title: GoatL10n.sourceText("Could not clear the session", locale: locale),
                message: raw
            )
        )
    }

    public static func unavailableAlert(locale: Locale = GoatL10n.activeLocale) -> ComposerAlert {
        ComposerAlert(
            title: GoatL10n.sourceText("Could not clear the session", locale: locale),
            message: GoatL10n.sourceText("Clearing the session is unavailable on this host.", locale: locale)
        )
    }

    public static func offlineAlert(locale: Locale = GoatL10n.activeLocale) -> ComposerAlert {
        ComposerAlert(
            title: GoatL10n.sourceText("Could not clear the session", locale: locale),
            message: GoatL10n.sourceText("Connect to this environment to clear the session.", locale: locale)
        )
    }

    public static func remoteUnsupportedAlert(locale: Locale = GoatL10n.activeLocale) -> ComposerAlert {
        ComposerAlert(
            title: GoatL10n.sourceText("Could not clear the session", locale: locale),
            message: GoatL10n.sourceText("Clearing a session is only supported on the local paired host.", locale: locale)
        )
    }
}
