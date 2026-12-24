import SwiftUI

/// Asks for older messages when the reader gets to the top, and leaves the message they read where it is.
extension GoatBotChatView {
    /// Where the reader is says it, as in a thread. The row at the top is built once and says nothing about a later scroll.
    func loadOlderHistoryIfAtTop(isDrag: Bool = false, proxy: ScrollViewProxy) {
        guard !staticLayout, viewModel.hasOlderHistory, viewModel.olderHistoryError == nil, scrollTracker.older.task == nil,
              scrollTracker.wantsOlderHistory(isDrag: isDrag, isLoading: viewModel.isLoadingOlderHistory, now: Date()) else { return }
        loadOlderHistoryKeepingPlace(proxy: proxy)
    }

    /// The tap on the row at the top, and a scroll to it.
    func loadOlderHistoryKeepingPlace(proxy: ScrollViewProxy) {
        guard scrollTracker.older.task == nil else { return }
        scrollTracker.older.task = Task { @MainActor in
            await loadOlderHistoryAndKeepPlace(proxy: proxy)
            // Another chat has its own load.
            guard !Task.isCancelled else { return }
            scrollTracker.older.task = nil
            // A page can show nothing new, or less than a screen. The reader is still at the top then.
            scrollTracker.older.next = Task { @MainActor in
                try? await Task.sleep(for: .seconds(GoatBotOlderHistoryTrigger.cooldownSeconds + 0.1))
                if !Task.isCancelled { loadOlderHistoryIfAtTop(proxy: proxy) }
            }
        }
    }

    /// Pulling down at the top. The drag can have started a load, and then this is the same one.
    func pullForOlderHistory(proxy: ScrollViewProxy) async {
        loadOlderHistoryKeepingPlace(proxy: proxy)
        await scrollTracker.older.task?.value
    }

    private func loadOlderHistoryAndKeepPlace(proxy: ScrollViewProxy) async {
        scrollTracker.placeKeeper.beginInsert()
        await viewModel.loadOlderHistoryUntilRowsShow()
        let keeper = scrollTracker.placeKeeper
        if !Task.isCancelled { keeper.pin(among: Set(viewModel.chatListItems.map(\.id))) }
        scrollTracker.older.endedAt = Date()
        // The rows are laid out in the next frames.
        for _ in 0..<10 {
            try? await Task.sleep(for: .milliseconds(16))
            guard !Task.isCancelled else { return }
            keeper.settlePin()
        }
        if let place = keeper.lostPin {
            withTransaction(Transaction(animation: nil)) { proxy.scrollTo(place.rowID, anchor: UnitPoint(x: 0, y: place.anchor)) }
        }
        keeper.endInsert()
    }

    func olderHistoryHeader(proxy: ScrollViewProxy) -> some View {
        GoatBotOlderHistoryHeaderView(viewModel: viewModel, onLoadOlder: { loadOlderHistoryKeepingPlace(proxy: proxy) })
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
        placeKeeper.endInsert()
    }

    /// The reader is at the top and wants to go on: scrolled there, or touches the chat there. A chat that hardly scrolls is at its end
    /// all the time, so there only the touch says it.
    func wantsOlderHistory(isDrag: Bool, isLoading: Bool, now: Date) -> Bool {
        guard older.isNearTop || contentFits, !isLoading, !anchor.isProgrammaticJumpSettling, !anchor.isDisclosureSettling else { return false }
        if let ended = older.endedAt, now.timeIntervalSince(ended) < GoatBotOlderHistoryTrigger.cooldownSeconds { return false }
        return isDrag || (!contentFits && !anchor.isFollowingBottom)
    }
}
