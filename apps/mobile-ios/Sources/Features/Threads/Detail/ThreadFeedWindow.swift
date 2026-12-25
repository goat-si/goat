import Foundation

/// Which rows of the feed are laid out. The rest stand as two empty spaces, one above and one below, of the height those rows
/// had, or are likely to have.
///
/// A LazyVStack gives all rows it has not laid out the average height of those it has. One long reply then moved the
/// end of the feed by many screens, under the reader's finger too. Here an unknown height is a guess about that one row, and
/// ThreadFeedOffsetKeeper takes up the difference in the layout pass that learns the real one.
struct ThreadFeedWindow {
    /// Laid out this many visible heights beyond the screen, once less than near is left.
    static let reach: CGFloat = 2
    static let near: CGFloat = 1
    /// Rows further away than this can go. They go together, once there are `spare` of them or they are `spareHeight` high.
    static let keep: CGFloat = 3.5
    static let spare = 48
    static let spareHeight: CGFloat = 8
    /// New rows next to laid out ones join them up to this number. More come in as the reader gets near.
    static let mostJoined = 64
    static let atLeast = 4

    private(set) var ids: [String] = []
    /// The row above the first one.
    private var before: String?
    /// Where they were in the rows of the last call. A hint: rows come and go between two calls.
    private var place = 0..<0
    private(set) var reachesEnd = true
    var hasRowsAbove: Bool { before != nil }
    /// See ThreadFeedWindow+Steps.
    var work = Work()
    private(set) var heights: [String: CGFloat] = [:]
    /// What rows that were never laid out are likely to measure.
    private var guesses: [String: CGFloat] = [:]
    private var width: CGFloat = 0
    /// How high a message of one line is.
    var lines: [ThreadFeedRow.Line: CGFloat] = [:]

    var isEmpty: Bool { ids.isEmpty }

    mutating func note(height: CGFloat, of rowID: String) { heights[rowID] = height }

    /// Heights count for one width only.
    mutating func note(width: CGFloat) {
        guard abs(width - self.width) > 0.5 else { return }
        if self.width > 0 { heights = [:] }
        lines = [:]
        self.width = width
    }

    func height(of row: ThreadFeedRow) -> CGFloat {
        if let height = heights[row.id] { return height }
        if !lines.isEmpty, let line = row.line, let height = lines[line] { return height }
        return guesses[row.id] ?? row.likelyHeight
    }

    func height(of rows: ArraySlice<ThreadFeedRow>) -> CGFloat { rows.reduce(0) { $0 + height(of: $1) } }

    /// The rows to lay out now. Rows come, go and change their ID between two calls. `reading` is the row at the top of the
    /// screen, which stays laid out however many rows arrive around it.
    /// `areSame` says that these are the rows of the last call.
    mutating func resolve(
        _ rows: [ThreadFeedRow], following: Bool, viewport: CGFloat, reading: String? = nil, areSame: Bool = false
    ) -> Range<Int> {
        guard !rows.isEmpty else {
            ids = []
            before = nil
            place = 0..<0
            reachesEnd = true
            return 0..<0
        }
        if !areSame { for row in rows where heights[row.id] == nil && guesses[row.id] == nil { guesses[row.id] = row.likelyHeight } }
        var range = known(in: rows) ?? tail(of: rows, viewport: viewport)
        let most = max(Self.mostJoined, ids.count)
        if range.count > most {
            let read = following ? nil : reading.flatMap { id in rows[range].firstIndex { $0.id == id } }
            let wanted = read.map { $0 - most / 2 } ?? (following && reachesEnd ? range.upperBound - most : range.lowerBound)
            let lower = min(max(wanted, range.lowerBound), range.upperBound - most)
            range = lower..<lower + most
        }
        hold(range, in: rows)
        return range
    }

    func known(in rows: [ThreadFeedRow]) -> Range<Int>? {
        guard !ids.isEmpty else { return nil }
        if isPlace(in: rows) { return place }
        let mine = Set(ids)
        let above = before.flatMap { id in rows.lastIndex { $0.id == id } }
        guard let first = rows.firstIndex(where: { mine.contains($0.id) }), let last = rows.lastIndex(where: { mine.contains($0.id) }) else {
            // All of them are gone, or have new IDs. What stands below the row above takes their place.
            guard let above, above + 1 < rows.count else { return nil }
            return above + 1..<(reachesEnd ? rows.count : min(rows.count, above + 1 + max(Self.atLeast, ids.count)))
        }
        let lower = above.map { $0 < first ? $0 + 1 : first } ?? first
        return lower..<(reachesEnd ? rows.count : last + 1)
    }

    /// Whether the rows still stand where they stood, which costs four looks.
    private func isPlace(in rows: [ThreadFeedRow]) -> Bool {
        place.count == ids.count && place.upperBound <= rows.count && rows[place.lowerBound].id == ids.first && rows[place.upperBound - 1].id == ids.last
            && before == (place.lowerBound > 0 ? rows[place.lowerBound - 1].id : nil) && reachesEnd == (place.upperBound == rows.count)
    }

    private func tail(of rows: [ThreadFeedRow], viewport: CGFloat) -> Range<Int> {
        var start = rows.count, height: CGFloat = 0
        while start > 0, height < viewport * (1 + Self.reach) || rows.count - start < Self.atLeast {
            start -= 1
            height += self.height(of: rows[start])
        }
        return start..<rows.count
    }

    mutating func hold(_ range: Range<Int>, in rows: [ThreadFeedRow]) {
        place = range
        ids = rows[range].map(\.id)
        before = range.lowerBound > 0 ? rows[range.lowerBound - 1].id : nil
        reachesEnd = range.upperBound == rows.count
    }

    /// Lays out the end of the feed next. Returns whether that changes anything.
    mutating func showEnd(of rows: [ThreadFeedRow], viewport: CGFloat) -> Bool {
        guard !reachesEnd else { return false }
        hold(tail(of: rows, viewport: viewport), in: rows)
        return true
    }

    /// Lays out the rows around this one next.
    mutating func show(_ index: Int, in rows: [ThreadFeedRow], viewport: CGFloat) {
        var lower = index, upper = index + 1, height: CGFloat = 0
        while lower > 0, height < viewport * Self.reach { lower -= 1; height += self.height(of: rows[lower]) }
        height = 0
        while upper < rows.count, height < viewport * Self.reach { height += self.height(of: rows[upper]); upper += 1 }
        hold(lower..<upper, in: rows)
    }

    /// The reader sees the part of the feed between top and bottom. `edges` is where the laid out rows begin and end in it.
    /// Returns whether other rows are to be laid out.
    mutating func cover(top: CGFloat, bottom: CGFloat, edges: ClosedRange<CGFloat>, in rows: [ThreadFeedRow]) -> Bool {
        guard let range = known(in: rows), !range.isEmpty, bottom > top else { return false }
        let screen = bottom - top
        var lower = range.lowerBound, upper = range.upperBound, start = edges.lowerBound, end = edges.upperBound
        if start > top - screen * Self.near {
            while lower > 0, start > top - screen * Self.reach { lower -= 1; start -= height(of: rows[lower]) }
        }
        if end < bottom + screen * Self.near {
            while upper < rows.count, end < bottom + screen * Self.reach { end += height(of: rows[upper]); upper += 1 }
        }
        var first = lower, last = upper, above: CGFloat = 0, below: CGFloat = 0
        while first < upper - 1, start + above + height(of: rows[first]) < top - screen * Self.keep { above += height(of: rows[first]); first += 1 }
        if first - lower >= Self.spare || above >= screen * Self.spareHeight { lower = first }
        while last > lower + 1, end - below - height(of: rows[last - 1]) > bottom + screen * Self.keep { last -= 1; below += height(of: rows[last]) }
        if upper - last >= Self.spare || below >= screen * Self.spareHeight { upper = last }
        guard lower..<upper != range else { return false }
        hold(lower..<upper, in: rows)
        return true
    }
}

extension ThreadFeedRow {
    /// Only an answer can be the saved form of a streamed row.
    var isReply: Bool {
        guard case .message(let row) = self else { return false }
        return row.message.item.role == .assistant
    }

    /// The header of the turn that runs. It opens and folds nothing.
    var isWorkingHeader: Bool { if case .runFold(let fold) = self { fold.isWorking } else { false } }

    /// The header of a turn whose rows show below it.
    var isOpenTurnHeader: Bool { if case .runFold(let fold) = self { fold.isWorking || fold.isExpanded } else { false } }

    /// A guess, for a row that was never laid out. It only decides how long the scroll bar is.
    var likelyHeight: CGFloat {
        guard case .message(let row) = self else { return 32 }
        let text = row.message.item.body
        // A Hangul letter has three bytes and one UTF-16 unit, and is as wide as two Latin ones. 45 of those fill a line.
        let width = CGFloat(text.utf8.count + text.utf16.count) / 2
        return (row.message.item.role == .user ? 78 : 56) + width / 45 * 22 + CGFloat(text.utf8.count { $0 == 0x0A }) * 14.6
    }
}

/// A row's edges in the content of the feed.
struct ThreadFeedRowFrame: Equatable {
    let rowID: String
    let minY: CGFloat
    let maxY: CGFloat

    var height: CGFloat { maxY - minY }

    /// The row of a reply that is being written. No other row gets a new ID while it is read.
    static let streamedRowID = "streaming-tail"

    /// The reader was this far inside a row of this height, and the row is gone.
    struct LostPlace: Equatable {
        let into: CGFloat
        let height: CGFloat

        /// The same text under another ID is as high as it was, give or take what stands below it.
        func isIn(_ row: ThreadFeedRowFrame) -> Bool { row.height > into && abs(row.height - height) <= 60 + height / 10 }
    }

    static func top(keeping top: CGFloat, viewport: CGFloat, before: [Self], after: [Self]) -> CGFloat {
        place(keeping: top, viewport: viewport, before: before, after: after, arrived: [], lost: nil).top
    }

    /// Where the top of the screen has to be after a new layout, so that the reader still sees what they saw. Both lists go from
    /// top to bottom. `arrived` are the replies the feed did not have before. A streamed reply is one when it is saved, because it gets
    /// its own ID then. When the next reply takes the streamed row first, the place is `lost` until the saved one comes.
    static func place(
        keeping top: CGFloat, viewport: CGFloat, before: [Self], after: [Self], arrived: Set<String>, lost: LostPlace?, headers: Set<String> = []
    ) -> (top: CGFloat, lost: LostPlace?) {
        let new = arrived.isEmpty ? [] : after.filter { arrived.contains($0.rowID) }
        if let lost, let row = new.first(where: lost.isIn) { return (row.minY + lost.into, nil) }
        let now = Dictionary(after.map { ($0.rowID, $0) }) { first, _ in first }
        let bottom = top + viewport
        let shown = before.filter { $0.maxY > top && $0.minY < bottom }
        guard let first = shown.first else { return (top, lost) }
        // The end of a row, with half a screen for what follows it.
        func end(of row: Self) -> CGFloat { max(row.minY, row.maxY - viewport / 2) }
        // A header moves up with an older page. It says where the reader is only when no other row does.
        if let old = shown.first(where: { now[$0.rowID] != nil && !headers.contains($0.rowID) }) ?? shown.first(where: { now[$0.rowID] != nil }),
           let row = now[old.rowID] {
            let moved = top + row.minY - old.minY
            if row.maxY > moved { return (moved, lost) }
        }
        // The row under the reader folded up or is gone.
        let place = first.rowID == streamedRowID && first.minY < top ? LostPlace(into: top - first.minY, height: first.height) : nil
        if let place, let row = new.first(where: place.isIn) { return (row.minY + place.into, nil) }
        if let row = now[first.rowID] { return (end(of: row), place ?? lost) }
        // All that was on screen is gone, as when a turn folds up. What stood above it shows where that was, with the fold below
        // it. A row further down says nothing about the place.
        if let above = before.last(where: { $0.maxY <= top && now[$0.rowID] != nil }), let row = now[above.rowID] { return (end(of: row), place ?? lost) }
        if let below = before.first(where: { $0.minY >= bottom && now[$0.rowID] != nil }), let row = now[below.rowID] {
            return (row.minY - viewport / 2, place ?? lost)
        }
        return (top, place ?? lost)
    }
}
