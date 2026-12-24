import Foundation

/// Which rows at the end of the feed are laid out for good, outside the lazy stack.
///
/// A `LazyVStack` gives every row it has not laid out the average height of those it has. A long reply is many screens high,
/// so each piece of it changed the assumed height of all rows above, the end of the feed moved by thousands of points, and the
/// stack had no row where the reader was: a blank feed. The reply and the rows around it therefore stand below the stack, where
/// their real height counts and no estimate depends on them.
struct ThreadFeedEagerRows {
    /// The last rows of a feed that was just opened.
    static let atLeast = 4
    /// With more than this, the rows down to `kept` are handed to the lazy stack. Only while nobody looks at them: a row that
    /// changes stacks is made anew, and its height counts as an estimate until it is laid out. When the last `kept` rows are too
    /// short to fill the screen, those that are out of sight go, at least `batch` at once. So what stays is bounded by the
    /// height of the screen and not by the length of the turn.
    static let atMost = 24
    static let kept = 12
    static let batch = atMost - kept

    private var ids: [String] = []
    private var lastLazyID: String?

    /// The index of the first such row. `mayLeave` tells whether a row can be handed over now.
    mutating func start(in rows: [ThreadFeedRow], mayLeave: (String) -> Bool) -> Int {
        start(in: rows, isReply: \.isStreamingReply, mayLeave: mayLeave)
    }

    /// The same for any feed. `isReply` tells a reply that is being written.
    mutating func start<Row: Identifiable>(in rows: [Row], isReply: (Row) -> Bool, mayLeave: (String) -> Bool) -> Int where Row.ID == String {
        let start = nextStart(in: rows, isReply: isReply, mayLeave: mayLeave)
        ids = rows[start...].map(\.id)
        lastLazyID = start > 0 ? rows[start - 1].id : nil
        return start
    }

    private func nextStart<Row: Identifiable>(in rows: [Row], isReply: (Row) -> Bool, mayLeave: (String) -> Bool) -> Int where Row.ID == String {
        // A reply that is being written is never handed over, however many messages wait below it.
        let reply = rows.lastIndex(where: isReply) ?? rows.count
        let opened = min(reply, max(0, rows.count - Self.atLeast))
        guard let known = knownStart(in: rows) else { return opened }
        let start = min(known, opened), limit = min(reply, max(0, rows.count - Self.kept))
        guard rows.count - start > Self.atMost, limit > start else { return start }
        let leaving = rows[start..<limit].prefix { mayLeave($0.id) }.count
        return leaving >= Self.batch || start + leaving == limit ? start + leaving : start
    }

    /// Where these rows start now. A fold or a new ID can take the first one away; then the rows next to it tell.
    private func knownStart<Row: Identifiable>(in rows: [Row]) -> Int? where Row.ID == String {
        guard let first = ids.first else { return nil }
        if let index = rows.lastIndex(where: { $0.id == first }) { return index }
        if let lastLazyID, let index = rows.lastIndex(where: { $0.id == lastLazyID }) { return index + 1 }
        let left = Set(ids)
        return rows.firstIndex { left.contains($0.id) }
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
        let start = eagerRows.start(in: rows) { [self] rowID in
            endFollow.isFollowing && !userScrolling && !foldSettling && blankRescue == nil && places.isFarAbove(rowID)
        }
        return (rows[..<start], rows[start...])
    }
}
