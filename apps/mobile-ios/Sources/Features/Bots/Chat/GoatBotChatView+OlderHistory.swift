import SwiftUI

/// Asks for older messages when the reader gets to the top, and leaves the message they read where it is.
extension GoatBotChatView {
    /// Where the reader is says it, as in a thread. The row at the top is built once and says nothing about a later scroll.
    func loadOlderHistoryIfAtTop(isDrag: Bool = false) {
        guard !staticLayout, viewModel.hasOlderHistory, viewModel.olderHistoryError == nil, scrollTracker.older.task == nil,
              scrollTracker.wantsOlderHistory(isDrag: isDrag, isLoading: viewModel.isLoadingOlderHistory, isEmpty: viewModel.rows.isEmpty, now: Date()) else { return }
        loadOlderHistoryKeepingPlace()
    }

    /// The tap on the row at the top, and a scroll to it. The rows come in above, and the keeper leaves the one that is read where it is.
    func loadOlderHistoryKeepingPlace() {
        guard scrollTracker.older.task == nil else { return }
        scrollTracker.older.task = Task { @MainActor in
            await viewModel.loadOlderHistoryUntilRowsShow()
            // Another chat has its own load.
            guard !Task.isCancelled else { return }
            scrollTracker.older.endedAt = Date()
            scrollTracker.older.task = nil
            // A page can show nothing new, or less than a screen. The reader is still at the top then.
            scrollTracker.older.next = Task { @MainActor in
                try? await Task.sleep(for: .seconds(GoatBotOlderHistoryTrigger.cooldownSeconds + 0.1))
                if !Task.isCancelled { loadOlderHistoryIfAtTop() }
            }
        }
    }

    /// Pulling down at the top. The drag can have started a load, and then this is the same one.
    func pullForOlderHistory() async {
        loadOlderHistoryKeepingPlace()
        await scrollTracker.older.task?.value
    }

    func olderHistoryHeader() -> some View {
        GoatBotOlderHistoryHeaderView(viewModel: viewModel, onLoadOlder: { loadOlderHistoryKeepingPlace() })
    }
}

struct GoatBotOlderHistoryTrigger {
    static let cooldownSeconds: TimeInterval = 0.35
    var task: Task<Void, Never>?
    /// Looks again after a load whether the reader is still at the top.
    var next: Task<Void, Never>?
    var endedAt: Date?
    /// The top of the chat is on screen or close to it.
    var isNearTop = false
}

extension GoatBotFeedScrollTracker {
    func cancelOlderHistory() {
        older.task?.cancel()
        older.next?.cancel()
        older = GoatBotOlderHistoryTrigger()
    }

    /// The reader is at the top and wants to go on: scrolled there, or touches the chat there. A chat that hardly scrolls is at its end
    /// all the time, so there only the touch says it.
    func wantsOlderHistory(isDrag: Bool, isLoading: Bool, isEmpty: Bool = false, now: Date) -> Bool {
        guard older.isNearTop || contentFits || isEmpty, !isLoading, !anchor.isProgrammaticJumpSettling, !anchor.isDisclosureSettling else { return false }
        if let ended = older.endedAt, now.timeIntervalSince(ended) < GoatBotOlderHistoryTrigger.cooldownSeconds { return false }
        return isDrag || isEmpty || (!contentFits && !anchor.isFollowingBottom)
    }
}
