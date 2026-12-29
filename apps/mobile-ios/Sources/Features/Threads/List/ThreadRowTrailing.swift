import Foundation

/// What a row shows at the trailing edge of its title line (RN `thread-list-v2-items.tsx:1095-1191` for a card,
/// `:1340-1362` for a slim row).
enum ThreadRowTrailing: Equatable {
    /// A snoozed row's wake label.
    case wake(String)
    /// The Woke label; `dismissible` when the row can mark the wake read.
    case woke(dismissible: Bool)
    case status(ThreadRowStatusPresentation)
    /// The relative time.
    case time
    case none

    /// Single consistent effective row status reconciling live `ThreadListLifecycle` (`needsInput` / `isWorking`)
    /// strictly when `row.thread.status == .ready` (never overriding a seen `.failed` row) so visual badge,
    /// recession emphasis, unread weight, Woke dismiss, and VoiceOver label stay 100% in sync.
    static func effectiveStatus(_ row: ThreadListRowModel) -> ThreadListStatus {
        let base = ThreadRowVoiceOver.status(row)
        if row.thread.status == .ready, base == .ready {
            if row.lifecycle.needsInput { return .input }
            if row.lifecycle.isWorking { return .working }
        }
        return base
    }

    static func isUnread(_ row: ThreadListRowModel) -> Bool {
        effectiveStatus(row) == .ready && (row.thread.unreadCount > 0 || row.lifecycle.isMarkedUnread || row.lift == .unseen)
    }

    static func showsWoke(_ row: ThreadListRowModel) -> Bool {
        effectiveStatus(row) == .ready && row.lifecycle.isWoke
    }

    static func showsRelativeTime(_ row: ThreadListRowModel) -> Bool {
        row.variant == .slim || (effectiveStatus(row) == .ready && !isUnread(row) && !showsWoke(row))
    }

    static func accessibilityLabel(
        _ row: ThreadListRowModel,
        timeLabel: String,
        snoozeWakeLabel: String? = nil,
        machineReachability: ThreadRowMachineReachability = .online,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        let resolved = effectiveStatus(row)
        if resolved == .working, machineReachability == .offline {
            let offlineWord = ThreadRowStatusPresentation.offlinePresentation(locale: locale).label
            let base = ThreadRowVoiceOver.label(row, timeLabel: timeLabel, snoozeWakeLabel: snoozeWakeLabel, locale: locale)
            let workingWord = ThreadRowStatusPresentation.presentation(for: .working, locale: locale)?.label ?? "Working"
            if base.contains(workingWord) {
                return base.replacingOccurrences(of: workingWord, with: offlineWord)
            }
            return "\(base), \(offlineWord)"
        }
        guard resolved != ThreadRowVoiceOver.status(row) else {
            return ThreadRowVoiceOver.label(row, timeLabel: timeLabel, snoozeWakeLabel: snoozeWakeLabel, locale: locale)
        }
        let t = row.thread
        let alignedThread = ThreadSummary(
            id: t.id, title: t.title, projectName: t.projectName, machineName: t.machineName,
            previewText: t.previewText, runState: resolved.runState, unreadCount: t.unreadCount,
            isPinned: t.isPinned, isArchived: t.isArchived, isOwnedAgent: t.isOwnedAgent,
            machineID: t.machineID, status: resolved, projectID: t.projectID, projectTitle: t.projectTitle,
            projectWorkspaceRoot: t.projectWorkspaceRoot, updatedAt: t.updatedAt, lastPromptAt: t.lastPromptAt,
            providerID: t.providerID, botSession: t.botSession, botID: t.botID, botWorkKind: t.botWorkKind,
            launchedBy: t.launchedBy, launchedByVia: t.launchedByVia,
            launchedByEnvironmentID: t.launchedByEnvironmentID, lineageParentThreadID: t.lineageParentThreadID,
            lineageRelationship: t.lineageRelationship, sideChatOfThreadID: t.sideChatOfThreadID,
            parentThreadID: t.parentThreadID, launchOrigin: t.launchOrigin,
            organizedParent: t.organizedParent, childCounts: t.childCounts
        )
        let alignedRow = ThreadListRowModel(
            thread: alignedThread, lifecycle: row.lifecycle, variant: row.variant,
            snoozed: row.snoozed, pinned: row.pinned, canMoveUp: row.canMoveUp,
            canMoveDown: row.canMoveDown, depth: row.depth, lift: row.lift,
            hasLaunchGroup: row.hasLaunchGroup
        )
        return ThreadRowVoiceOver.label(alignedRow, timeLabel: timeLabel, snoozeWakeLabel: snoozeWakeLabel, locale: locale)
    }

    static func resolve(
        _ row: ThreadListRowModel,
        snoozeWakeLabel: String?,
        canDismissWoke: Bool,
        machineReachability: ThreadRowMachineReachability = .online,
        locale: Locale = GoatL10n.activeLocale
    ) -> ThreadRowTrailing {
        if row.snoozed, let snoozeWakeLabel { return .wake(snoozeWakeLabel) }
        let status = effectiveStatus(row)
        // RN: `showsWoke ? Woke : statusLabel ? status : timeLabel` on a card (`thread-list-v2-items.tsx:1106-1191`).
        if row.variant != .slim, showsWoke(row) {
            return .woke(dismissible: canDismissWoke)
        }
        if row.variant != .slim, status == .working, machineReachability == .offline {
            return .status(ThreadRowStatusPresentation.offlinePresentation(locale: locale))
        }
        if row.variant != .slim, let presentation = ThreadRowStatusPresentation.presentation(for: status, locale: locale) {
            return .status(presentation)
        }
        if showsRelativeTime(row) { return .time }
        return .none
    }

    /// RN `hasQueuedMessages` (`thread-list-v2-items.tsx:1097,1347`, `threadListV2ListItems.ts:325-326`).
    static func showsQueuedIcon(_ row: ThreadListRowModel) -> Bool {
        row.lifecycle.hasQueuedSend
    }
}
