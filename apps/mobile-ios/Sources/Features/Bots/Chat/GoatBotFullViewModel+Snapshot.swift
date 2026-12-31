import Foundation

/// Takes a page of the chat into the state on screen.
extension GoatBotFullViewModel {
    func apply(snapshot: GoatBotChatSnapshot, startedModelSwitchSeq: UInt64? = nil) {
        if let order = snapshot.readOrder {
            // A later read was faster. This one would take its messages off the screen.
            guard order >= shownReadOrder else { return }
            // A page without readable lines leaves the messages as they are.
            if !snapshot.hasNoLines { shownReadOrder = order }
        }
        let mergedRows = snapshot.isWindow ? windowRows(after: snapshot, isOlder: false) : Self.reconcileSnapshotRows(
            existing: rows,
            incoming: snapshot.rows,
            hasMoreHistory: snapshot.hasMoreHistory,
            turnRunning: snapshot.turnRunning,
            hasLoadedOlderPages: hasLoadedOlderPages,
            baselineCounts: optimisticBaselineUserCountByKey
        )
        if snapshot.isWindow { take(window: snapshot, rows: mergedRows) } else { replaceRows(mergedRows) }
        if let snapModel = snapshot.modelState,
           !shouldIgnoreSnapshotModelState(snapModel, startedModelSwitchSeq: startedModelSwitchSeq),
           activeModelState != snapModel {
            activeModelState = snapModel
            recordAcceptedSnapshotModelState()
        }
        let incomingIDs = Set(snapshot.rows.map(\.id))
        let preservedEarlierRows = mergedRows.contains { row in
            row.id != "streaming-tail"
                && !(row.kind == .user && row.id.hasPrefix("local-"))
                && !incomingIDs.contains(row.id)
        }
        if snapshot.isWindow {
            // `take(window:rows:)` noted where it starts.
        } else if (hasLoadedOlderPages || preservedEarlierRows), !snapshot.rows.isEmpty {
            if let currentOldest = oldestSeq, let snapOldest = snapshot.oldestSeq {
                let nextOldest = min(currentOldest, snapOldest)
                if oldestSeq != nextOldest { oldestSeq = nextOldest }
            } else if oldestSeq == nil && hasMoreHistory && oldestSeq != snapshot.oldestSeq {
                oldestSeq = snapshot.oldestSeq
            }
        } else if !(mergedRows.count > 0 && snapshot.rows.isEmpty && (snapshot.hasMoreHistory || snapshot.turnRunning)) {
            if hasMoreHistory != snapshot.hasMoreHistory { hasMoreHistory = snapshot.hasMoreHistory }
            if oldestSeq != snapshot.oldestSeq { oldestSeq = snapshot.oldestSeq }
        }
        if olderHistoryError != nil { olderHistoryError = nil }
        if approvals != snapshot.approvals { approvals = snapshot.approvals }
        let nextInFlight = approvalsInFlight.filter { id in snapshot.approvals.contains { $0.requestID == id } }
        if approvalsInFlight != nextInFlight { approvalsInFlight = nextInFlight }
        let nextClosed = closedApprovalIDs.filter { id in snapshot.approvals.contains { $0.requestID == id } }
        if closedApprovalIDs != nextClosed { closedApprovalIDs = nextClosed }
        let nextErrors = approvalErrors.filter { id, _ in snapshot.approvals.contains { $0.requestID == id } }
        if approvalErrors != nextErrors { approvalErrors = nextErrors }
        requestState.apply(snapshot.personRequests)
        applyQuestions(snapshot.questions)
        if canResolveProposals != snapshot.canResolveProposals {
            canResolveProposals = snapshot.canResolveProposals
        }
        applyProposals(snapshot.proposals)
        if activityPlacement != snapshot.activityPlacement {
            activityPlacement = snapshot.activityPlacement
        }
        if liveStatus != snapshot.liveStatus { liveStatus = snapshot.liveStatus }
        if turnRunning != snapshot.turnRunning { turnRunning = snapshot.turnRunning }
        if lastRunEnd != snapshot.lastRunEnd { lastRunEnd = snapshot.lastRunEnd }
        syncRunningProviderState(turnRunning: snapshot.turnRunning, snapshotProviderInstanceID: snapshot.activeTurnProviderInstanceID)
        if !snapshot.turnRunning, stopPending { stopPending = false }
        if snapshotActiveWork != snapshot.activeWork { snapshotActiveWork = snapshot.activeWork }
        showBriefing((bot?.isMain == true && chatID == chats.first?.id) ? snapshot.briefing ?? openedBriefing : nil)
        if loadPhase == .loaded {
            syncUnreadStateAfterRowChange(
                snapshotLastVisitedAt: snapshot.lastVisitedAt,
                snapshotHasUnread: snapshot.hasUnreadAtOpen
            )
        }
    }
}

/// A reply that was written here can come back from the computer under another ID.
extension GoatBotFullViewModel {
    /// The new IDs of the replies that `next` has under another one.
    static func savedReplies(from previous: [GoatBotChatRow], to next: [GoatBotChatRow]) -> [String: String] {
        let ids = Set(next.map(\.id)), old = Set(previous.map(\.id))
        let gone = previous.suffix(8).filter { $0.kind == .bot && !$0.text.isEmpty && !ids.contains($0.id) }
        guard !gone.isEmpty else { return [:] }
        var arrived = next.filter { $0.kind == .bot && !$0.isStreaming && !old.contains($0.id) }
        var saved: [String: String] = [:]
        for row in gone {
            let words = row.text.trimmingCharacters(in: .whitespacesAndNewlines)
            // The last pieces of a reply that is still written can come only with its saved form.
            guard let index = arrived.firstIndex(where: {
                let text = $0.text.trimmingCharacters(in: .whitespacesAndNewlines)
                return row.isStreaming ? text.hasPrefix(words) : text == words
            }) else { continue }
            saved[row.id] = arrived.remove(at: index).id
        }
        return saved
    }

    /// What the reader opened stays open under the new ID.
    func noteSavedReplies(from previous: [GoatBotChatRow], to next: [GoatBotChatRow]) {
        savedReplyIDs = Self.savedReplies(from: previous, to: next)
        for (old, new) in savedReplyIDs where openedDetailIDs.contains(old) {
            openedDetailIDs.insert(new)
            openedDetailIDs.remove(old)
        }
    }
}
