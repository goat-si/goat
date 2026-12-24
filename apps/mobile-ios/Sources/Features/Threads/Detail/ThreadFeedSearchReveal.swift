import Foundation

/// Scrolls to a reply opened from Find or a history search. Zen and a folded turn hide interim replies, so the feed is told to
/// show it first.
@MainActor
enum ThreadFeedSearchReveal {
    /// The row that shows a message. A message sent from this screen has a row ID of its own; other targets are rows already.
    static func rowID(of targetID: String, in rows: [ThreadFeedRow]) -> String {
        if rows.contains(where: { $0.id == targetID }) { return targetID }
        return rows.lazy.compactMap { row -> String? in
            guard case .message(let message) = row, message.message.id == targetID else { return nil }
            return message.id
        }.first ?? targetID
    }

    /// Returns the pending scroll when the row still has to join the feed; a row already there is scrolled to at once.
    @discardableResult
    static func show(
        _ messageID: String, in feedState: ThreadFeedState, rows: [ThreadFeedRow], scroll: @escaping @MainActor () -> Void
    ) -> Task<Void, Never>? {
        let target = rowID(of: messageID, in: rows)
        let isShown = rows.contains { $0.id == target }
        feedState.reveal(messageID)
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
