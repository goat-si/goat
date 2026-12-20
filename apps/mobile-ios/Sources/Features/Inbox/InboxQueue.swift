import Foundation

/// The order the Inbox lists requests in: those routed to the person first, then the oldest, then by id (RN
/// orderDecisionQueue, packages/client-runtime/src/state/decisionInbox.ts:416-438). A request with no time sorts
/// as the oldest, as RN's empty string does.
public func inboxOrderedQueue(_ items: [InboxDecisionItem]) -> [InboxDecisionItem] {
    items.sorted { left, right in
        if left.routedToParent != right.routedToParent { return !left.routedToParent }
        let leftAt = left.createdAt ?? .distantPast
        let rightAt = right.createdAt ?? .distantPast
        if leftAt != rightAt { return leftAt < rightAt }
        return left.id < right.id
    }
}

/// The thread a request belongs to, as its row names it: the workspace's thread on that machine, then the title the
/// request carried, then "GOAT" (RN InboxThreadLabel, InboxTabScreen.tsx:112-115).
public func inboxThreadLabel(for item: InboxDecisionItem, threads: [ThreadSummary]) -> String {
    let onMachine = threads.first { $0.id == item.threadID && $0.machineID == item.machineID }
    let thread = onMachine ?? threads.first { $0.id == item.threadID && $0.machineID.isEmpty }
    return thread?.title ?? item.threadTitle ?? "GOAT"
}

/// Whether a question card's options, custom answer and Submit answers are off: paused, this connection cannot
/// answer, or the answer is being sent (RN `disabled={!canOperateThread || paused}` with `respondingUserInputId`,
/// InboxTabScreen.tsx:1161-1168,1185-1191,1510-1539; PendingUserInputBody.tsx:110-114).
public func inboxQuestionControlsDisabled(item: InboxDecisionItem, inFlight: Bool) -> Bool {
    !item.canOperate || item.isPaused || inFlight
}

/// The name the Inbox machine pill shows for the machine filter: the machine's name, or its id when it has left the
/// list (RN resolveMachineLabel, InboxTabScreen.tsx:601-608,781-785,906-913), as the Bots pill does.
public func inboxMachinePillName(filter: String?, machines: [MachineSummary]) -> String? {
    MachinePillSelection.name(selectedID: filter, machines: machines)
}
