import Foundation

/// How the window changes while the feed is on screen: a few rows in each display frame, so that no frame has to lay out or take
/// away many at once.
extension ThreadFeedWindow {
    /// Rows that come in one frame when nothing is urgent. A step costs something for each row that is laid out already, so a fast
    /// fling takes fewer steps with more rows in them.
    static let rowsPerFrame = 1
    static let rowsPerFastFrame = 3
    /// From this speed on, in points per frame.
    static let fast: CGFloat = 48
    /// Display frames without a step after each step.
    static let framesBetween = 1
    /// Taking rows away costs about the same for a few as for one, so more go together.
    static let trimmedPerFrame = 6
    /// Steps begin when fewer visible heights than this are laid out beyond the screen, and end at the second number. The first has to
    /// be more than what is urgent in a fast fling, or everything would come at once again.
    static let growsAt: CGFloat = 2
    static let growsTo: CGFloat = 2.6
    /// Nor are there more rows than this beyond the screen on one side, except when they are urgent. Tool rows are so low that two
    /// screens of them are fifty, and each of them makes every step slower.
    static let mostAhead = 30
    /// Rows this many visible heights beyond the screen come at once, however many they are.
    static let urgent: CGFloat = 0.5
    /// While the reader moves the feed, rows further away than this go when there are more than so many of them, or they are so high.
    /// With three times as many they go in frames that bring rows too, so that a fling without end keeps a limit.
    static let keepMoving: CGFloat = 3
    static let mostSpare = 16
    static let mostSpareHeight: CGFloat = 12

    /// What the window still wants to do in the next frames.
    struct Work: Equatable {
        var growsUp = false
        var growsDown = false
        var trimsAbove = false
        var trimsBelow = false

        var isDone: Bool { self == Work() }
        var grows: Bool { growsUp || growsDown }
    }

    /// What the reader sees, and how they move.
    struct Look {
        /// The visible part of the feed.
        let top: CGFloat
        let bottom: CGFloat
        /// Where the laid out rows begin and end in it.
        var edges: ClosedRange<CGFloat>
        /// How far the feed goes in one frame. Negative towards older rows.
        var speed: CGFloat = 0
        var isMoving = false

        var screen: CGFloat { bottom - top }

        /// How far beyond the screen rows have to be there now. Four frames of the movement come on top, at most one screen.
        var urgentAbove: CGFloat { screen * ThreadFeedWindow.urgent + min(screen, max(0, -speed) * 4) }
        var urgentBelow: CGFloat { screen * ThreadFeedWindow.urgent + min(screen, max(0, speed) * 4) }
    }

    /// Whether a row is missing that could show in the next frames.
    func isUrgent(_ look: Look) -> Bool {
        (hasRowsAbove && look.edges.lowerBound > look.top - look.urgentAbove) || (!reachesEnd && look.edges.upperBound < look.bottom + look.urgentBelow)
    }

    /// The next step for what the reader sees now. Returns whether other rows are to be laid out.
    mutating func advance(_ look: Look, in rows: [ThreadFeedRow]) -> Bool {
        guard let range = known(in: rows), !range.isEmpty, look.screen > 0 else { return false }
        // None of the laid out rows is on screen: somebody jumped. What is there now is of no use, so all of it changes at once.
        if look.edges.upperBound <= look.top || look.edges.lowerBound >= look.bottom {
            work = Work()
            return cover(top: look.top, bottom: look.bottom, edges: look.edges, in: rows)
        }
        let (next, edges) = grown(range, look, in: rows)
        var wider = look
        wider.edges = edges
        let result = trimmed(next, wider, added: next.count - range.count, in: rows)
        guard result != range else { return false }
        hold(result, in: rows)
        return true
    }

    private mutating func grown(_ range: Range<Int>, _ look: Look, in rows: [ThreadFeedRow]) -> (range: Range<Int>, edges: ClosedRange<CGFloat>) {
        var lower = range.lowerBound, upper = range.upperBound, start = look.edges.lowerBound, end = look.edges.upperBound
        var left = abs(look.speed) >= Self.fast ? Self.rowsPerFastFrame : Self.rowsPerFrame
        if start > look.top - look.screen * Self.growsAt { work.growsUp = true }
        if end < look.bottom + look.screen * Self.growsAt { work.growsDown = true }
        func up() { lower -= 1; start -= height(of: rows[lower]); left -= 1 }
        func down() { end += height(of: rows[upper]); upper += 1; left -= 1 }
        while lower > 0, start > look.top - look.urgentAbove { up() }
        while upper < rows.count, end < look.bottom + look.urgentBelow { down() }
        if isFull(range, look, in: rows, above: true) { work.growsUp = false }
        if isFull(range, look, in: rows, above: false) { work.growsDown = false }
        while work.growsUp, left > 0, lower > 0, start > look.top - look.screen * Self.growsTo { up() }
        while work.growsDown, left > 0, upper < rows.count, end < look.bottom + look.screen * Self.growsTo { down() }
        if lower == 0 || start <= look.top - look.screen * Self.growsTo { work.growsUp = false }
        if upper == rows.count || end >= look.bottom + look.screen * Self.growsTo { work.growsDown = false }
        return (lower..<upper, start...max(start, end))
    }

    /// Whether `mostAhead` rows are laid out beyond the screen on this side.
    private func isFull(_ range: Range<Int>, _ look: Look, in rows: [ThreadFeedRow], above: Bool) -> Bool {
        guard range.count > Self.mostAhead else { return false }
        let ahead = above ? range.prefix(Self.mostAhead) : range.suffix(Self.mostAhead)
        let height = ahead.reduce(0) { $0 + self.height(of: rows[$1]) }
        return above ? look.edges.lowerBound + height <= look.top : look.edges.upperBound - height >= look.bottom
    }

    /// Takes away rows that are far from the screen. It begins where `cover` does and goes on until none is left there. A frame
    /// that added rows takes none away, unless there are far too many.
    private mutating func trimmed(_ range: Range<Int>, _ look: Look, added: Int, in rows: [ThreadFeedRow]) -> Range<Int> {
        var first = range.lowerBound, last = range.upperBound, above: CGFloat = 0, below: CGFloat = 0
        let start = look.edges.lowerBound, end = look.edges.upperBound, keep = look.isMoving ? Self.keepMoving : Self.keep
        while first < range.upperBound - 1, start + above + height(of: rows[first]) < look.top - look.screen * keep {
            above += height(of: rows[first])
            first += 1
        }
        while last > first + 1, end - below - height(of: rows[last - 1]) > look.bottom + look.screen * keep {
            last -= 1
            below += height(of: rows[last])
        }
        let spareAbove = first - range.lowerBound, spareBelow = range.upperBound - last
        let isTooMuch = spareAbove + spareBelow > Self.mostSpare || above + below > look.screen * Self.mostSpareHeight
        let isLate = isTooMuch && look.isMoving
        if spareAbove >= Self.spare || above >= look.screen * Self.spareHeight || isLate { work.trimsAbove = true }
        if spareBelow >= Self.spare || below >= look.screen * Self.spareHeight || isLate { work.trimsBelow = true }
        if spareAbove == 0 { work.trimsAbove = false }
        if spareBelow == 0 { work.trimsBelow = false }
        let isFarTooMuch = spareAbove + spareBelow > 3 * Self.mostSpare || above + below > 3 * look.screen * Self.mostSpareHeight
        guard isFarTooMuch || (added == 0 && (isTooMuch || !look.isMoving)) else { return range }
        // As many go as came, or a fling that brings more than that in each frame would never get rid of them.
        let most = isFarTooMuch ? max(Self.trimmedPerFrame, added) : Self.trimmedPerFrame
        let fromAbove = work.trimsAbove ? min(spareAbove, most) : 0
        let fromBelow = work.trimsBelow ? min(spareBelow, most - fromAbove) : 0
        if fromAbove == spareAbove { work.trimsAbove = false }
        if fromBelow == spareBelow { work.trimsBelow = false }
        return range.lowerBound + fromAbove..<range.upperBound - fromBelow
    }

    /// The tops at which nothing is urgent for a feed that rests.
    private func urgentTops(_ look: Look) -> ClosedRange<CGFloat>? {
        let room = look.screen * Self.urgent
        let from = hasRowsAbove ? look.edges.lowerBound + room : -.greatestFiniteMagnitude
        let to = reachesEnd ? .greatestFiniteMagnitude : look.edges.upperBound - room - look.screen
        return from <= to ? from...to : nil
    }

    /// The tops of the visible area at which nothing has to be done: enough rows are there on both sides. While rows still come,
    /// only an urgent one counts, because the others come with the display frames.
    func calmTops(_ look: Look) -> ClosedRange<CGFloat>? {
        guard !work.grows else { return urgentTops(look) }
        // Where the number of rows is what limits them, the next look is after a quarter of a screen.
        let room = look.screen * Self.growsAt, turn = look.screen / 4, urgent = look.screen * Self.urgent
        let from = hasRowsAbove ? max(look.edges.lowerBound + urgent, min(look.edges.lowerBound + room, look.top - turn)) : -.greatestFiniteMagnitude
        let to = reachesEnd ? .greatestFiniteMagnitude : min(look.edges.upperBound - urgent - look.screen, max(look.edges.upperBound - room - look.screen, look.top + turn))
        return from <= to ? from...to : nil
    }

    // MARK: Heights that need no guess

    /// Whether the space of the row is as high as the row will be.
    func isKnown(_ row: ThreadFeedRow) -> Bool { heights[row.id] != nil || row.line.map { lines[$0] != nil } ?? false }

    /// Notes how high a message of one line is, from the first one that was laid out. When a row comes that is as high as the space
    /// it had, the rows below it stay where they are, and the step takes half as long.
    mutating func learnLines(in rows: [ThreadFeedRow]) {
        guard lines.count < ThreadFeedRow.Line.allCases.count, let range = known(in: rows) else { return }
        for row in rows[range] {
            guard let line = row.line, lines[line] == nil, let height = heights[row.id] else { continue }
            lines[line] = height
        }
    }
}

extension ThreadFeedRow {
    /// The messages that are all of one height while they have one line.
    enum Line: CaseIterable { case question, answer, lastAnswer }

    var line: Line? {
        guard case .message(let row) = self, row.checkpoint == nil, row.artifacts.isEmpty, row.turnThreadCards.isEmpty else { return nil }
        let message = row.message.item, text = message.body
        // About two thirds of a line on the narrowest phone. Markdown can make one line higher, and a link can become a card.
        guard !text.isEmpty, text.utf8.count + text.utf16.count <= 48,
              !text.utf8.contains(where: { $0 < 0x20 || "#|`$!>:[<-+*=~".utf8.contains($0) }), text.first?.isNumber != true || !text.contains(". "),
              message.localTime == nil, message.inputAttribution == nil, message.scheduledTaskId == nil, message.steer == nil, message.attachments.isEmpty,
              message.askRequest == nil, message.inlineApproval == nil, message.secretRequest == nil, message.proposedPlan == nil, !message.isStreaming
        else { return nil }
        return switch message.role {
        case .user: .question
        case .assistant: row.showsAssistantMeta ? .lastAnswer : .answer
        default: nil
        }
    }
}
