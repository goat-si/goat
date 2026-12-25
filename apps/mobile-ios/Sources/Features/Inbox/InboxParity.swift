import Foundation

/// RN kind chip (`InboxTabScreen.tsx` kindChips, around the filter strip).
public struct InboxKindChip: Sendable, Equatable, Identifiable {
    public let id: String
    public let label: String
    public let count: Int

    public init(id: String, label: String, count: Int) {
        self.id = id
        self.label = label
        self.count = count
    }
}

public struct InboxMachineGroup: Sendable, Equatable, Identifiable {
    public let id: String
    public let label: String
    public let items: [InboxDecisionItem]

    public init(id: String, label: String, items: [InboxDecisionItem]) {
        self.id = id
        self.label = label
        self.items = items
    }
}

/// Empty copy from `InboxTabScreen.tsx` centered empty state.
public enum InboxEmptyCopy {
    public static var title: String { GoatL10n.sourceText("Nothing needs you") }
    static var offlineTitle: String { GoatL10n.sourceText("Your machines are offline") }
    static var offlineDetail: String { GoatL10n.sourceText("Requests appear once a machine is connected.") }
    public static var detail: String { GoatL10n.sourceText("Approvals, questions and sign-in codes from every machine land here.") }
}

private let inboxChipOrder: [(id: String, label: String, kind: InboxDecisionKind?)] = [
    ("all", "All", nil),
    ("approval", "Approvals", .approval),
    ("userInput", "Questions", .userInput),
    ("decision", "Decisions", .decision),
    ("handoff", "Handoffs", .handoff),
    ("secret", "Secrets", .secret),
]

public func inboxKindChips(in items: [InboxDecisionItem]) -> [InboxKindChip] {
    inboxChipOrder.compactMap { spec in
        let count = spec.kind.map { kind in items.filter { $0.kind == kind }.count } ?? items.count
        if spec.kind != nil && count == 0 { return nil }
        return InboxKindChip(id: spec.id, label: spec.label, count: count)
    }
}

/// Shown only for a non-empty queue when there is more than one item or more than one machine.
public func inboxFilterStripVisible(queueCount: Int, machineCount: Int) -> Bool {
    queueCount > 0 && (queueCount > 1 || machineCount > 1)
}

/// The machine a request is grouped and filtered under: its machine id, named from the workspace's machines, or the
/// id itself when the machine is unknown (RN resolveMachineLabel, InboxTabScreen.tsx:601-608).
public func inboxMachineKey(
    for item: InboxDecisionItem,
    machines: [MachineSummary]
) -> (id: String, label: String) {
    let name = machines.first { $0.id == item.machineID }?.name
    return (item.machineID, name.flatMap { $0.isEmpty ? nil : $0 } ?? item.machineID)
}

/// True when a known machine is offline or disconnected (`.offline`, `.connecting`, `.authExpired`),
/// matching RN's connected-host `needsYou` rule (`S3-02`) so offline hosts never leak stale items
/// or permanently stick counts in the Inbox.
public func inboxMachineIsOffline(_ status: MachineConnectionStatus) -> Bool {
    switch status {
    case .online, .degraded:
        return false
    case .offline, .connecting, .authExpired:
        return true
    }
}

/// Excludes stale inbox items belonging to known offline/disconnected machines, preserving
/// items from connected (`.online` / `.degraded`) machines or uncataloged relayed machine IDs.
public func inboxLiveItems(
    _ items: [InboxDecisionItem],
    machines: [MachineSummary]
) -> [InboxDecisionItem] {
    guard !machines.isEmpty else { return items }
    var statusByID: [String: MachineConnectionStatus] = [:]
    statusByID.reserveCapacity(machines.count)
    for machine in machines {
        if statusByID[machine.id] == nil {
            statusByID[machine.id] = machine.status
        }
    }
    return items.filter { item in
        guard let status = statusByID[item.machineID] else { return true }
        return !inboxMachineIsOffline(status)
    }
}

/// Authoritative connected-host Inbox badge count (`S3-02`): excludes offline/disconnected machines
/// and parent-routed items, plus any clamped/unlisted approvals.
public func inboxNeedsYouCount(
    items: [InboxDecisionItem],
    machines: [MachineSummary],
    unlistedApprovals: Int = 0
) -> Int {
    inboxQueueWaitingCount(
        items: inboxLiveItems(items, machines: machines),
        unlistedApprovals: unlistedApprovals
    )
}

public func inboxMachineGroups(
    items: [InboxDecisionItem],
    machines: [MachineSummary]
) -> [InboxMachineGroup] {
    let liveItems = inboxLiveItems(items, machines: machines)
    var order: [String] = []
    var grouped: [String: (label: String, items: [InboxDecisionItem])] = [:]
    for item in liveItems {
        let key = inboxMachineKey(for: item, machines: machines)
        if grouped[key.id] == nil {
            order.append(key.id)
            grouped[key.id] = (key.label, [item])
        } else {
            grouped[key.id]?.items.append(item)
        }
    }
    return order.compactMap { id in
        guard let group = grouped[id] else { return nil }
        return InboxMachineGroup(id: id, label: group.label, items: group.items)
    }
}

public func inboxMachineScopedQueue(
    items: [InboxDecisionItem],
    machines: [MachineSummary],
    machineID: String?
) -> [InboxDecisionItem] {
    let liveItems = inboxLiveItems(items, machines: machines)
    guard let machineID, !machineID.isEmpty else { return liveItems }
    return liveItems.filter { inboxMachineKey(for: $0, machines: machines).id == machineID }
}

public struct InboxNoMatchRecovery: Sendable, Equatable {
    public let title: String
    public let detail: String
    public let buttonTitle: String
    public let clearsMachineFilter: Bool

    public init(title: String, detail: String, buttonTitle: String, clearsMachineFilter: Bool) {
        self.title = title
        self.detail = detail
        self.buttonTitle = buttonTitle
        self.clearsMachineFilter = clearsMachineFilter
    }
}

public func inboxNoMatchRecoveryAction(
    machineFilter: String?,
    machineScopedCount: Int,
    kindFilter: InboxKindFilter,
    locale: Locale = GoatL10n.activeLocale
) -> InboxNoMatchRecovery {
    let clearsMachine = (machineFilter != nil && !machineFilter!.isEmpty && machineScopedCount == 0)
    let hasKindFilter = (kindFilter != .all)
    func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: locale) }
    return InboxNoMatchRecovery(
        title: localized("No matching requests"),
        detail: clearsMachine
            ? localized("There are no pending requests on the selected machine.")
            : (hasKindFilter
                ? localized("There are no pending requests matching this type filter.")
                : localized("Clear the machine or type filter to see all pending requests.")),
        buttonTitle: clearsMachine ? localized("Show all machines") : localized("Reset filter"),
        clearsMachineFilter: clearsMachine
    )
}

public func inboxFilteredQueue(
    items: [InboxDecisionItem],
    machines: [MachineSummary],
    machineID: String?,
    kindID: String
) -> [InboxDecisionItem] {
    let scoped = inboxMachineScopedQueue(items: items, machines: machines, machineID: machineID)
    if kindID == "all" || kindID.isEmpty { return scoped }
    return scoped.filter { inboxKindID($0.kind) == kindID }
}

public func inboxKindID(_ kind: InboxDecisionKind) -> String {
    switch kind {
    case .approval: return "approval"
    case .userInput: return "userInput"
    case .decision: return "decision"
    case .handoff: return "handoff"
    case .secret: return "secret"
    }
}

/// Waiting count for Priority Inbox badges (RN `inboxQueueWaitingCount`, `inboxBadge.ts:22-31`):
/// counts person-routed items (`!routedToParent`) plus any clamped/unlisted approvals.
public func inboxQueueWaitingCount(items: [InboxDecisionItem], unlistedApprovals: Int = 0) -> Int {
    let personRouted = items.reduce(into: 0) { count, item in
        if !item.routedToParent { count += 1 }
    }
    return personRouted + max(0, unlistedApprovals)
}

/// Count line from `InboxTabScreen.tsx`: partial queue, then person-routed waiting (plus unlisted approvals), then parent-routed agents.
public func inboxCountLine(
    isPartial: Bool,
    queueCount: Int,
    waitingCount: Int,
    unlistedApprovals: Int = 0,
    locale: Locale = GoatL10n.activeLocale
) -> String? {
    let totalWaiting = max(0, waitingCount) + max(0, unlistedApprovals)
    if isPartial && queueCount > 0 {
        return MobileFeatureL10n.format(.inboxLoadedCount, locale: locale, queueCount)
    }
    if totalWaiting > 0 {
        return MobileFeatureL10n.format(.inboxNeedYouCount, locale: locale, totalWaiting)
    }
    if queueCount > 0 {
        return MobileFeatureL10n.format(.inboxWithAgentsCount, locale: locale, queueCount)
    }
    return nil
}

public func inboxShowsModeSwitch(queueCount: Int) -> Bool {
    queueCount > 0
}

public func inboxActionLabels(for item: InboxDecisionItem) -> [String] {
    switch item.kind {
    case .approval:
        let options = item.approval?.options ?? []
        let labels = options.map(\.label)
        return labels.isEmpty ? InboxApprovalRequest.defaultOptions.map(\.label) : labels
    case .userInput:
        return [GoatL10n.sourceText("Submit answers")]
    case .decision:
        return [GoatL10n.sourceText("Submit decision")]
    case .secret:
        return [GoatL10n.sourceText("Open in thread"), GoatL10n.sourceText("Decline")]
    case .handoff:
        var labels = [GoatL10n.sourceText("Review request"), GoatL10n.sourceText("Decline")]
        if item.handoff?.canCancel == true {
            labels.append(GoatL10n.sourceText("Cancel request"))
        }
        return labels
    }
}

/// Row title (`InboxTabScreen.tsx` itemTitleOf).
public func inboxItemTitle(_ item: InboxDecisionItem, locale: Locale = GoatL10n.activeLocale) -> String {
    switch item.kind {
    case .approval:
        return item.approval?.appName ?? item.approval?.detail ?? GoatL10n.string(.inboxApprovalNeeded, locale: locale)
    case .userInput:
        return item.questions.first?.question ?? GoatL10n.sourceText("Question waiting", locale: locale)
    case .decision:
        return item.decision?.title ?? item.title
    case .secret:
        return item.secret?.label ?? item.title
    case .handoff:
        return item.handoff?.title ?? item.title
    }
}

/// Subtitle kind (`InboxTabScreen.tsx` itemKindLabelOf).
public func inboxKindLabel(for item: InboxDecisionItem, locale: Locale = GoatL10n.activeLocale) -> String {
    switch item.kind {
    case .approval: return GoatL10n.sourceText("Approval", locale: locale)
    case .userInput: return GoatL10n.sourceText("Question", locale: locale)
    case .decision: return GoatL10n.sourceText("Decision", locale: locale)
    case .secret: return GoatL10n.sourceText("Secret", locale: locale)
    case .handoff:
        return item.handoff?.target == .desktop ? GoatL10n.sourceText("Desktop handoff", locale: locale) : GoatL10n.sourceText("Handoff", locale: locale)
    }
}

/// Focus position (`InboxTabScreen.tsx`: position > 0 shows "{position} of {total}", else "Checking…").
public func inboxFocusStatusLabel(position: Int, total: Int, locale: Locale = GoatL10n.activeLocale) -> String {
    position > 0
        ? GoatL10n.sourceText("\(position) of \(total)", locale: locale) : GoatL10n.sourceText("Checking…", locale: locale)
}

public func inboxFocusShowsNext(position: Int, queueCount: Int) -> Bool {
    queueCount > 1 || (position == 0 && queueCount > 0)
}

/// RN `inboxVisible`: the Inbox tab is active and nothing is pushed or presented over it on a phone
/// (InboxTabScreen.tsx:337). In columns a pushed route fills the detail column and the inbox stays visible.
public func inboxIsOnScreen(
    activeSlotIsInbox: Bool,
    pushedRouteCount: Int,
    presentationCount: Int,
    usesColumns: Bool
) -> Bool {
    guard activeSlotIsInbox, presentationCount == 0 else { return false }
    return usesColumns || pushedRouteCount == 0
}

@MainActor
public final class InboxAccordion {
    public private(set) var expandedID: String?

    public init() {}

    public func toggle(_ id: String) {
        expandedID = expandedID == id ? nil : id
    }
}

@MainActor
public protocol InboxUndoScheduling: AnyObject {
    func schedule(token: UUID, fire: @escaping @MainActor () async -> Void)
    func cancel(token: UUID)
}

/// Test scheduler. `fire` still runs a cancelled closure so a stale timer cannot commit twice.
@MainActor
public final class ManualInboxUndoScheduler: InboxUndoScheduling {
    private var pending: [UUID: @MainActor () async -> Void] = [:]

    public init() {}

    public func schedule(token: UUID, fire: @escaping @MainActor () async -> Void) {
        pending[token] = fire
    }

    public func cancel(token: UUID) {
        _ = token
    }

    public func fire(token: UUID) async {
        if let fire = pending.removeValue(forKey: token) {
            await fire()
        }
    }

    public func fireAll() async {
        let fires = Array(pending.values)
        pending.removeAll()
        for fire in fires {
            await fire()
        }
    }
}

/// Production undo window. `INLINE_APPROVAL_UNDO_MS` is 3_500 (`InboxTabScreen.tsx`).
@MainActor
public final class TaskInboxUndoScheduler: InboxUndoScheduling {
    private var tasks: [UUID: Task<Void, Never>] = [:]
    private let delay: Duration

    public init(delay: Duration = .milliseconds(3_500)) {
        self.delay = delay
    }

    public func schedule(token: UUID, fire: @escaping @MainActor () async -> Void) {
        tasks[token]?.cancel()
        tasks[token] = Task { @MainActor in
            do {
                try await Task.sleep(for: delay)
            } catch {
                return
            }
            guard !Task.isCancelled else { return }
            await fire()
        }
    }

    public func cancel(token: UUID) {
        tasks[token]?.cancel()
        tasks[token] = nil
    }
}

@MainActor
public final class InboxStagedApprovals {
    public private(set) var expandedID: String?
    public private(set) var undoLabels: [String: String] = [:]

    private let scheduler: any InboxUndoScheduling
    private var entries: [String: Entry] = [:]
    private var order: [String] = []

    private struct Entry {
        let token: UUID
        let itemID: String
        let action: InboxDecisionAction
        let resolve: @MainActor (String, InboxDecisionAction) async -> Void
    }

    public init(scheduler: any InboxUndoScheduling) {
        self.scheduler = scheduler
    }

    public func stage(
        item: InboxDecisionItem,
        action: InboxDecisionAction,
        queue: [InboxDecisionItem],
        resolve: @escaping @MainActor (String, InboxDecisionAction) async -> Void
    ) {
        if let existing = entries.removeValue(forKey: item.id) {
            scheduler.cancel(token: existing.token)
        }
        let token = UUID()
        entries[item.id] = Entry(token: token, itemID: item.id, action: action, resolve: resolve)
        if !order.contains(item.id) {
            order.append(item.id)
        }
        undoLabels[item.id] = action == .deny ? GoatL10n.sourceText("Declined · Undo") : GoatL10n.sourceText("Approved · Undo")
        if let index = queue.firstIndex(where: { $0.id == item.id }) {
            let next = queue.dropFirst(index + 1).first { entries[$0.id] == nil }
            expandedID = next?.id
        } else {
            expandedID = nil
        }
        let itemID = item.id
        scheduler.schedule(token: token) { [weak self] in
            await self?.commitIfCurrent(itemID: itemID, token: token)
        }
    }

    public func undo(itemID: String) {
        guard let entry = entries.removeValue(forKey: itemID) else { return }
        order.removeAll { $0 == itemID }
        scheduler.cancel(token: entry.token)
        undoLabels[itemID] = nil
        expandedID = itemID
    }

    public func flush() async {
        let pending = order.compactMap { entries[$0] }
        entries.removeAll()
        order.removeAll()
        undoLabels.removeAll()
        for entry in pending {
            scheduler.cancel(token: entry.token)
            await entry.resolve(entry.itemID, entry.action)
        }
    }

    private func commitIfCurrent(itemID: String, token: UUID) async {
        guard let entry = entries[itemID], entry.token == token else { return }
        entries[itemID] = nil
        order.removeAll { $0 == itemID }
        undoLabels[itemID] = nil
        await entry.resolve(itemID, entry.action)
    }
}
