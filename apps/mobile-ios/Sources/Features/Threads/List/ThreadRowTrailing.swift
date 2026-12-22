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

    /// Reconciles live `ThreadListLifecycle` status onto `ThreadRowVoiceOver.status(row)` so a live
    /// working or input-requesting thread never renders a stale `14m` timestamp or blank pin icon.
    static func effectiveStatus(_ row: ThreadListRowModel) -> ThreadListStatus {
        let base = ThreadRowVoiceOver.status(row)
        if base == .ready {
            if row.lifecycle.needsInput { return .input }
            if row.lifecycle.isWorking { return .working }
        }
        return base
    }

    static func resolve(_ row: ThreadListRowModel, snoozeWakeLabel: String?, canDismissWoke: Bool) -> ThreadRowTrailing {
        if row.snoozed, let snoozeWakeLabel { return .wake(snoozeWakeLabel) }
        let status = effectiveStatus(row)
        // RN: `showsWoke ? Woke : statusLabel ? status : timeLabel` on a card (`thread-list-v2-items.tsx:1106-1191`).
        if row.variant != .slim, status == .ready, ThreadRowVoiceOver.showsWoke(row) {
            return .woke(dismissible: canDismissWoke)
        }
        if row.variant != .slim, let presentation = ThreadRowStatusPresentation.presentation(for: status) {
            return .status(presentation)
        }
        if ThreadRowVoiceOver.showsRelativeTime(row) { return .time }
        return .none
    }

    /// RN `hasQueuedMessages` (`thread-list-v2-items.tsx:1097,1347`, `threadListV2ListItems.ts:325-326`).
    static func showsQueuedIcon(_ row: ThreadListRowModel) -> Bool {
        row.lifecycle.hasQueuedSend
    }
}
