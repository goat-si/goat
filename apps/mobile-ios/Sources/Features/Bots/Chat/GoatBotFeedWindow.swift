import CoreGraphics
import Foundation

/// Which rows of a bot chat are laid out. The rest stand as two empty spaces, one above and one below, of the height those rows had, or
/// are likely to have. The rules are those of a thread (`ThreadFeedWindow`). In addition rows come in a few in each frame, and go only
/// while nobody moves the chat.
struct GoatBotFeedWindow {
    /// Rows come in once less than `near` visible heights are left beyond the screen, and go on to until it is `reach`.
    static let reach: CGFloat = 2
    static let near: CGFloat = 1.25
    /// Rows this close to the screen are laid out at once, however many they are.
    static let urgent: CGFloat = 0.5
    /// The most that comes in one frame otherwise: this many rows, or rows of this height.
    static let stepRows = 3
    static let stepHeight: CGFloat = 0.5
    /// Rows further away than this can go, once there are `spare` of them or they are `spareHeight` high. They go `trimRows` at a time.
    static let keep: CGFloat = 3.5
    static let spare = 24
    static let spareHeight: CGFloat = 4
    static let trimRows = 12
    /// With more rows than this the far ones go while the chat moves, too. One fling after the other never comes to rest.
    static let most = 160
    /// New rows between laid out ones join them up to this number.
    static let mostJoined = 40
    static let atLeast = 4

    private(set) var ids: [String] = []
    /// Where `ids` stand in the rows of the last `resolve`.
    private(set) var range = 0..<0
    /// The row above the first one.
    private var before: String?
    private(set) var reachesEnd = true
    private var heights: [String: CGFloat] = [:]
    /// What rows that were never laid out are likely to measure.
    private var guesses: [String: CGFloat] = [:]
    private var width: CGFloat = 0
    private var fillsAbove = false
    private var fillsBelow = false
    private var trimsAbove = false
    private var trimsBelow = false

    mutating func note(height: CGFloat, of rowID: String) { heights[rowID] = height }

    /// Heights count for one width only.
    mutating func note(width: CGFloat) {
        guard abs(width - self.width) > 0.5 else { return }
        if self.width > 0 { heights = [:] }
        self.width = width
    }

    func height(of row: GoatBotChatListItem) -> CGFloat { heights[row.id] ?? guesses[row.id] ?? row.likelyHeight }

    func height(of rows: ArraySlice<GoatBotChatListItem>) -> CGFloat { rows.reduce(0) { $0 + height(of: $1) } }

    /// The rows to lay out now. Rows come, go and change their ID between two calls. `reading` is the row at the top of the screen,
    /// which stays laid out however many rows arrive around it.
    mutating func resolve(_ rows: [GoatBotChatListItem], following: Bool, viewport: CGFloat, reading: String? = nil) -> Range<Int> {
        guard !rows.isEmpty else {
            hold(0..<0, in: rows)
            return range
        }
        for row in rows where heights[row.id] == nil && guesses[row.id] == nil { guesses[row.id] = row.likelyHeight }
        // A chat that goes back to following its end while other rows are laid out needs the last ones at once.
        var next = (following && !reachesEnd ? nil : known(in: rows, following: following)) ?? tail(of: rows, viewport: viewport)
        let most = max(Self.mostJoined, ids.count)
        if next.count > most {
            let read = following ? nil : reading.flatMap { id in rows[next].firstIndex { $0.id == id } }
            let wanted = read.map { $0 - most / 2 } ?? (following ? next.upperBound - most : next.lowerBound)
            let lower = min(max(wanted, next.lowerBound), next.upperBound - most)
            next = lower..<lower + most
        }
        hold(next, in: rows)
        return range
    }

    private func known(in rows: [GoatBotChatListItem], following: Bool) -> Range<Int>? {
        guard !ids.isEmpty else { return nil }
        let mine = Set(ids)
        let above = before.flatMap { id in rows.lastIndex { $0.id == id } }
        // A chat that follows its end lays out what is new there. For a reader further up a few rows are enough.
        func end(after last: Int) -> Int {
            guard reachesEnd else { return min(rows.count, last + 1) }
            return following ? rows.count : min(rows.count, last + 1 + Self.stepRows)
        }
        guard let first = rows.firstIndex(where: { mine.contains($0.id) }), let last = rows.lastIndex(where: { mine.contains($0.id) }) else {
            // All of them are gone, or have new IDs. What stands below the row above takes their place.
            guard let above, above + 1 < rows.count else { return nil }
            return above + 1..<(reachesEnd ? rows.count : min(rows.count, above + 1 + max(Self.atLeast, ids.count)))
        }
        return (above.map { $0 < first ? $0 + 1 : first } ?? first)..<end(after: last)
    }

    /// The end of the chat: the screen and a little more. The rows above follow in the next frames.
    private func tail(of rows: [GoatBotChatListItem], viewport: CGFloat) -> Range<Int> {
        var start = rows.count, height: CGFloat = 0
        while start > 0, height < viewport * 1.5 || rows.count - start < Self.atLeast {
            start -= 1
            height += self.height(of: rows[start])
        }
        return start..<rows.count
    }

    private mutating func hold(_ next: Range<Int>, in rows: [GoatBotChatListItem]) {
        ids = rows[next].map(\.id)
        range = next
        before = next.lowerBound > 0 ? rows[next.lowerBound - 1].id : nil
        reachesEnd = next.upperBound == rows.count
    }

    private mutating func forgetSteps() { (fillsAbove, fillsBelow, trimsAbove, trimsBelow) = (false, false, false, false) }

    /// Lays out the end of the chat next. Returns whether that changes anything.
    mutating func showEnd(of rows: [GoatBotChatListItem], viewport: CGFloat) -> Bool {
        guard !reachesEnd else { return false }
        forgetSteps()
        hold(tail(of: rows, viewport: viewport), in: rows)
        return true
    }

    /// Lays out the rows around this one next, a screen to each side.
    mutating func show(_ index: Int, in rows: [GoatBotChatListItem], viewport: CGFloat) {
        var lower = index, upper = index + 1, height: CGFloat = 0
        while lower > 0, height < viewport { lower -= 1; height += self.height(of: rows[lower]) }
        height = 0
        while upper < rows.count, height < viewport { height += self.height(of: rows[upper]); upper += 1 }
        forgetSteps()
        hold(lower..<upper, in: rows)
    }

    /// The reader sees the part of the chat between top and bottom. `edges` is where the laid out rows begin and end in it.
    /// `isMoving` tells whether a finger or a fling moves it, `mayStep` whether this frame can still take rows that have time.
    /// Returns whether other rows are to be laid out, and whether more is to be done in the next frame.
    mutating func cover(
        top: CGFloat, bottom: CGFloat, edges: ClosedRange<CGFloat>, in rows: [GoatBotChatListItem], isMoving: Bool, mayStep: Bool = true
    ) -> (changed: Bool, more: Bool) {
        guard !range.isEmpty, range.upperBound <= rows.count, bottom > top else { return (false, false) }
        let screen = bottom - top, old = range
        var lower = range.lowerBound, upper = range.upperBound, start = edges.lowerBound, end = edges.upperBound
        // The chat went somewhere else at once, as with a tap on the status bar. What stood on screen before is of no use there.
        if start > bottom, lower > 0 {
            while lower > 0, start > top { lower -= 1; start -= height(of: rows[lower]) }
            (upper, end) = (lower + 1, start + height(of: rows[lower]))
        } else if end < top, upper < rows.count {
            while upper < rows.count, end < bottom { end += height(of: rows[upper]); upper += 1 }
            (lower, start) = (upper - 1, end - height(of: rows[upper - 1]))
        }
        if start > top - screen * Self.near { fillsAbove = true }
        if end < bottom + screen * Self.near { fillsBelow = true }
        // Both sides share what one frame may take.
        var added = mayStep ? 0 : Self.stepRows, height: CGFloat = 0
        func takesMore() -> Bool { added < Self.stepRows && height < screen * Self.stepHeight }
        if fillsAbove {
            while lower > 0, start > top - screen * Self.reach, start > top - screen * Self.urgent || takesMore() {
                lower -= 1
                let row = self.height(of: rows[lower])
                start -= row; height += row; added += 1
            }
            fillsAbove = lower > 0 && start > top - screen * Self.reach
        }
        if fillsBelow {
            while upper < rows.count, end < bottom + screen * Self.reach, end < bottom + screen * Self.urgent || takesMore() {
                let row = self.height(of: rows[upper])
                upper += 1
                end += row; height += row; added += 1
            }
            fillsBelow = upper < rows.count && end < bottom + screen * Self.reach
        }
        // How many rows are far away, and how high they are.
        var above = 0, aboveHeight: CGFloat = 0, below = 0, belowHeight: CGFloat = 0
        while lower + above < upper - 1, start + aboveHeight + self.height(of: rows[lower + above]) < top - screen * Self.keep {
            aboveHeight += self.height(of: rows[lower + above]); above += 1
        }
        while upper - below > lower + above + 1, end - belowHeight - self.height(of: rows[upper - below - 1]) > bottom + screen * Self.keep {
            belowHeight += self.height(of: rows[upper - below - 1]); below += 1
        }
        trimsAbove = above > 0 && (trimsAbove || above >= Self.spare || aboveHeight >= screen * Self.spareHeight)
        trimsBelow = below > 0 && (trimsBelow || below >= Self.spare || belowHeight >= screen * Self.spareHeight)
        if !isMoving || upper - lower > Self.most, mayStep {
            if trimsAbove { let gone = min(above, Self.trimRows); lower += gone; trimsAbove = gone < above }
            if trimsBelow { let gone = min(below, Self.trimRows); upper -= gone; trimsBelow = gone < below }
        }
        let more = fillsAbove || fillsBelow || trimsAbove || trimsBelow
        guard lower..<upper != old else { return (false, more) }
        hold(lower..<upper, in: rows)
        return (true, more)
    }
}

extension GoatBotChatListItem {
    /// Only an answer can be the saved form of a reply that was written here.
    var isReply: Bool {
        if case .row(let row, _) = self { return row.kind == .bot }
        return false
    }

    /// Stands above the first message of a day or of a visit, and goes elsewhere when older messages come. It says where the reader is only
    /// when no message does.
    var isHeader: Bool {
        switch self {
        case .dayStamp, .unreadDivider: true
        case .row, .workResults: false
        }
    }

    /// A guess, for a row that was never laid out. It only decides how long the scroll bar is.
    var likelyHeight: CGFloat {
        switch self {
        case .dayStamp: return 50
        case .unreadDivider: return 40
        case .workResults(_, let position): return 44 + position.rowGap
        case .row(let row, let position):
            let caption: CGFloat = row.gap(at: position) + (position.showsTime ? 20 : 0)
            // Near enough to `GoatBotBubbleCollapseRules`, which reads the whole text several times.
            if row.kind == .bot, !row.isStreaming, row.text.utf8.count > GoatBotBubbleCollapseRules.maxChars {
                return caption + 20 + GoatBotBubbleCollapseRules.maxCollapsedHeight + 48
            }
            // A Hangul letter has three bytes and one UTF-16 unit, and is as wide as two Latin ones. 40 of those fill a line.
            let width = CGFloat(row.text.utf8.count + row.text.utf16.count) / 2
            let text = (width / 40).rounded(.up) * 22 + CGFloat(row.text.utf8.count { $0 == 0x0A }) * 12
            switch row.kind {
            case .user: return caption + 20 + max(22, text) + (row.attachments.isEmpty ? 0 : 160)
            case .bot: return caption + (row.showsText ? 20 + max(22, text) : 0) + CGFloat(row.attachments.count) * 80
            case .proposal: return caption + 220
            case .htmlRender: return caption + 300
            case .artifact: return caption + 72
            default: return caption + 44
            }
        }
    }
}
