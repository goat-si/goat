import Foundation

/// Scrolls to a reply opened from Find or a history search. Zen hides interim replies, so the feed is told to show it first.
@MainActor
enum ThreadFeedSearchReveal {
    /// Returns the pending scroll when the row still has to join the feed; a row already there is scrolled to at once.
    @discardableResult
    static func show(
        _ rowID: String, in feedState: ThreadFeedState, rows: [ThreadFeedRow], scroll: @escaping @MainActor () -> Void
    ) -> Task<Void, Never>? {
        let isShown = rows.contains { $0.id == rowID }
        if feedState.revealedMessageID != rowID { feedState.revealedMessageID = rowID }
        guard !isShown else {
            scroll()
            return nil
        }
        return Task { @MainActor in
            // One frame for the lazy stack to lay out the new row, as after loading older history.
            try? await Task.sleep(for: .milliseconds(16))
            guard !Task.isCancelled else { return }
            scroll()
        }
    }
}
