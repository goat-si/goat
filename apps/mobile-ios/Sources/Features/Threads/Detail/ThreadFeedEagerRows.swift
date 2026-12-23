import Foundation

/// Which rows at the end of the feed are laid out for good, outside the lazy stack.
///
/// A `LazyVStack` gives every row it has not laid out the average height of those it has. A long reply is many screens high,
/// so each piece of it changed the assumed height of all rows above, the end of the feed moved by thousands of points, and the
/// stack had no row where the reader was: a blank feed. The reply and the rows around it therefore stand below the stack, where
/// their real height counts and no estimate depends on them.
enum ThreadFeedEagerRows {
    /// The last rows of a feed that was just opened.
    static let atLeast = 4
    /// More than this are handed to the lazy stack, all at once and down to `kept`, so that they are long off the screen.
    static let atMost = 24
    static let kept = 12

    /// The index of the first such row. `current` is the row it was, which stays the first while it can.
    static func start(in rows: [ThreadFeedRow], current: String?) -> Int {
        // A reply that is being written is never handed over, however many messages wait below it.
        let reply = rows.lastIndex(where: \.isStreamingReply) ?? rows.count
        let opened = min(reply, max(0, rows.count - atLeast))
        guard let current, let index = rows.lastIndex(where: { $0.id == current }), index <= opened else { return opened }
        return rows.count - index <= atMost ? index : min(reply, max(0, rows.count - kept))
    }
}

extension ThreadFeedRow {
    var isStreamingReply: Bool {
        if case .message(let row) = self { return row.message.item.isStreaming }
        return false
    }
}

extension ThreadFeedScrollTracker {
    /// The rows in the lazy stack and the ones below it.
    func split(_ rows: [ThreadFeedRow]) -> (lazy: ArraySlice<ThreadFeedRow>, eager: ArraySlice<ThreadFeedRow>) {
        let start = ThreadFeedEagerRows.start(in: rows, current: firstEagerRowID)
        firstEagerRowID = start < rows.count ? rows[start].id : nil
        return (rows[..<start], rows[start...])
    }
}
