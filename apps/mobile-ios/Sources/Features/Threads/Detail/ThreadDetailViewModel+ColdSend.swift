import Foundation

/// Sending to a thread whose messages are not on this phone yet: it was never opened here, or its first page did not arrive.
extension ThreadDetailViewModel {
    /// The thread's card shows nothing that waits for an answer, so a message cannot skip a question nobody sees here.
    var sendsBeforeLoading: Bool {
        !isDetailLoaded && opensForSending && opening.failure?.kind != .deleted && cardWaitsForAnswer == false
    }

    /// Without a connection a thread that was never opened here loads as an empty one. Its card can still say that it waits.
    var hidesOpenRequest: Bool {
        isDetailLoaded && opening.client != nil && !opening.isFromHost && messages.isEmpty && cardWaitsForAnswer == true
    }

    private var cardWaitsForAnswer: Bool? { Self.readyLiveClient(client)?.cardWaitsForAnswer(threadID: threadID, machineID: machineID) }

    /// The message goes through the phone's queue: at once while the computer is connected, and when it is back otherwise. The
    /// computer runs it with the thread's own model, which is not known here yet.
    func sendBeforeLoading() async -> Bool {
        let rawDraft = draftText, attachments = stagedAttachments
        guard let trimmed = preparedSecretText(rawDraft) else { return false }
        guard !trimmed.isEmpty || !attachments.isEmpty else { return false }
        if let limitError = validateStagedAttachmentsForSend(attachments) {
            sendErrorMessage = limitError
            return false
        }
        // These need the thread itself.
        guard ComposerSideChatCommand.parse(rawDraft) == nil,
              resolveTypedSlashIntercept(text: rawDraft, attachmentCount: attachments.count) == nil else {
            sendErrorMessage = GoatL10n.sourceText("Cannot send while thread is not loaded.")
            return false
        }
        guard isComputerConnected || !keepsSecretsOutOfOutbox(outgoingSecretIDs) else {
            sendErrorMessage = Self.keyNeedsConnection
            return false
        }
        return await enqueueSnapshotToOutbox(rawDraft: rawDraft, trimmed: trimmed, attachments: attachments)
    }

    /// Why this phone's messages still wait. The queue strip says it, so nothing else in the thread repeats it.
    func queuedOfflineNote(locale: Locale) -> String? {
        // A failed or unconfirmed message has its own words.
        guard outboxEntries.contains(where: { $0.status == .queued && ($0.waitReason == nil || $0.waitReason == .offline) }) else { return nil }
        // The link state is observed, so the note goes away with the connection it is about.
        let link = linkState
        // The header waits a few seconds before it calls a dropped connection offline. A message that waits already does not.
        let hasDropped = !isComputerConnected && (opening.client != nil || !isDetailLoaded)
        let isAway = link == .offline || hasDropped || isMachineOffline || connection.phase == .offline
        return isAway ? ThreadDetailCopy.queuedOffline(openMachineName, locale) : nil
    }

    private var isComputerConnected: Bool {
        if case .up? = opening.client?.threadSocketStatus(threadID: threadID, machineID: machineID) { return true }
        return false
    }
}

extension LiveGoatCoreClient {
    /// The card's own requests, and those of the threads it started.
    func cardWaitsForPerson(threadID: String, machineID: String?) -> Bool {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID),
              let card = frames.threadList.lifecycleRecord(forScopedID: target.cacheScopedID) else { return false }
        return card.openAsks > 0 || card.needsInput || card.hasOpenApprovalOrOtherRequest || card.hasChildAttention
    }

    /// Nil without a card: then nothing says whether the thread waits for an answer.
    func cardWaitsForAnswer(threadID: String, machineID: String?) -> Bool? {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return nil }
        if let card = frames.threadList.lifecycleRecord(forScopedID: target.cacheScopedID) {
            return card.openAsks > 0 || card.needsInput || card.hasOpenApprovalOrOtherRequest
        }
        // After a start without a connection only the saved cards are here.
        let saved = try? bridge.queryShellCards(environmentID: target.logicalEnvironmentID, limit: 200)
        return saved?.first { $0.threadID == target.wireThreadID }?.needsYou
    }
}
