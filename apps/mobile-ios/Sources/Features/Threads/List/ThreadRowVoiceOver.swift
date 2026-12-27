import Foundation

/// The row's spoken label, status and title weight (RN `ThreadListV2Row`), kept apart from the view so tests can
/// read them.
enum ThreadRowVoiceOver {
    /// RN `resolveThreadListRowStatus` + `liftedThreadListV2Status` (`threadListPriority.ts:86-94`,
    /// `threadListV2LaunchFold.ts:215-222`): the host status (or Waiting while runtime is idle/blocked),
    /// lifted to Approval/Input when a folded descendant asks for the person. A failed run the person has seen
    /// reads as ready; unread stands in for RN's unseen failure.
    static func status(_ row: ThreadListRowModel) -> ThreadListStatus {
        let base: ThreadListStatus
        switch row.thread.status {
        case .ready where row.lifecycle.isWaiting: base = .waiting
        case .failed where row.thread.unreadCount == 0: base = .ready
        case let status: base = status
        }
        if base == .approval || base == .input {
            return base
        }
        switch row.lift {
        case .approval: return .approval
        case .input: return .input
        case .working, .unseen, nil: return base
        }
    }

    /// RN `isUnread` (`thread-list-v2-items.tsx:481-482`): an unseen completion on a ready row (or lifted from a folded child).
    static func isUnread(_ row: ThreadListRowModel) -> Bool {
        status(row) == .ready && (row.thread.unreadCount > 0 || row.lifecycle.isMarkedUnread || row.lift == .unseen)
    }

    /// RN `showsWoke` (`thread-list-v2-items.tsx:486`).
    static func showsWoke(_ row: ThreadListRowModel) -> Bool {
        status(row) == .ready && row.lifecycle.isWoke
    }

    /// RN `resolveThreadListV2ItemTimeLabel` (`threadListV2ListItems.ts:234-249`): a card row carries its relative time
    /// only while ready, read and not woke; a slim row always. A snoozed row's wake label replaces it.
    static func showsRelativeTime(_ row: ThreadListRowModel) -> Bool {
        row.variant == .slim || (status(row) == .ready && !isUnread(row) && !showsWoke(row))
    }

    /// RN `threadListV2RowAccessibilityLabel` (`thread-list-v2-label.ts:6-21`) with the status word chosen at
    /// `thread-list-v2-items.tsx:538-555`. `timeLabel` is the relative time; a snoozed row with a wake label speaks
    /// that instead.
    /// RN's provider name (only an unofficial ACP registry instance, `modelOptions.ts:23-34`), title regeneration and
    /// worktree parts need fields `ThreadSummary` does not carry.
    static func label(
        _ row: ThreadListRowModel,
        timeLabel: String,
        snoozeWakeLabel: String? = nil,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        let word: String?
        if showsWoke(row) {
            word = ThreadRowCopy.woke(locale)
        } else if let presentation = ThreadRowStatusPresentation.presentation(for: status(row), locale: locale) {
            word = presentation.label
        } else {
            word = isUnread(row) ? GoatL10n.string(forKey: "threads_unread", defaultValue: "Unread", locale: locale) : nil
        }
        var label = GoatThreadTitle.display(row.thread.title)
        if let childKind = ThreadChildKind.classify(row.thread) {
            label += ", \(childKind.localizedLabel(locale: locale))"
        }
        if let word { label += ", \(word)" }
        let relative = showsRelativeTime(row) ? timeLabel : ""
        let time = row.snoozed ? (snoozeWakeLabel ?? relative) : relative
        if !time.isEmpty { label += ", \(time)" }
        if row.lifecycle.hasQueuedSend { label += ", " + GoatL10n.sourceText("messages queued to send", locale: locale) }
        return label
    }
}
