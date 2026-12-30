import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

@MainActor
@Observable
final class GoatBotFeedOffsetKeeper: FeedOffsetKeeper, FeedLayoutObserver {
    enum Edge: Equatable {
        /// The row's top edge at the top of the visible area.
        case top
        /// The middle of the row in the middle of the visible area. A row that is higher shows its beginning.
        case center
    }

    @ObservationIgnored private(set) var window = GoatBotFeedWindow()
    /// Changes when other rows are to be laid out. Only `GoatBotFeedRowStack` reads it.
    private var windowRevision = 0
    @ObservationIgnored private var chatID: String?
    @ObservationIgnored private var rows: [GoatBotChatListItem] = []
    @ObservationIgnored private var rowIDs: Set<String> = []
    /// Replies that were written here. One can get another ID when it is saved.
    @ObservationIgnored private var written: Set<String> = []

    /// The rows to lay out, and the height of what is above and below them.
    func layout(_ rows: [GoatBotChatListItem], chatID: String) -> (range: Range<Int>, above: CGFloat, below: CGFloat) {
        _ = windowRevision
        // Two chats can have rows of the same ID, such as the New divider.
        if chatID != self.chatID { begin(chatID) }
        let ids = Set(rows.map(\.id))
        if ids != rowIDs {
            arrived = rowIDs.isEmpty ? [] : Set(rows.lazy.filter(\.isReply).map(\.id)).subtracting(rowIDs)
            written.formIntersection(rowIDs)
            rowIDs = ids
            headers = Set(rows.lazy.filter(\.isHeader).map(\.id))
        }
        if let reply = rows.last(where: \.isStreamingReply) { written.insert(reply.id) }
        self.rows = rows
        #if canImport(UIKit)
        var range = window.resolve(rows, following: follows(), viewport: viewport, reading: topRow)
        if let wanted = target {
            if let index = rows.firstIndex(where: { $0.id == wanted.rowID }) {
                if !range.contains(index) {
                    window.show(index, in: rows, viewport: viewport)
                    range = window.resolve(rows, following: false, viewport: viewport)
                }
            } else {
                // The chat has no such row. Waiting for it would hold back the rows the reader gets to.
                target = nil
            }
        }
        return (range, window.height(of: rows[..<range.lowerBound]), window.height(of: rows[range.upperBound...]))
        #else
        return (0..<rows.count, 0, 0)
        #endif
    }

    private func begin(_ chatID: String) {
        self.chatID = chatID
        window = GoatBotFeedWindow()
        (rows, rowIDs, arrived, headers, written) = ([], [], [], [], [])
        #if canImport(UIKit)
        (frames, target, lost, lastEnd, readerWentUp, readerCameBack) = ([], nil, nil, nil, false, false)
        #endif
    }

    #if canImport(UIKit)
    @ObservationIgnored private var target: (rowID: String, edge: Edge)?
    /// The reader then came back to the end, also by a way that has no phases, such as VoiceOver going to a message.
    @ObservationIgnored private(set) var readerCameBack = false
    @ObservationIgnored private var coversLater = false
    @ObservationIgnored private var movedAt: ContinuousClock.Instant?
    @ObservationIgnored private var steppedAt: ContinuousClock.Instant?
    /// Frames in which the rows asked for were still not there.
    @ObservationIgnored private var waited = 0
    @ObservationIgnored private lazy var clock = GoatBotFeedFrameClock { [weak self] in self?.cover() ?? false }

    override var initialViewport: CGFloat { UIDevice.current.userInterfaceIdiom == .pad ? 1_366 : 852 }

    #if DEBUG
    /// UIKit says these only of a real finger.
    enum Hand { case finger, fling }
    @ObservationIgnored var handForTesting: Hand?
    private var isTracking: Bool { handForTesting == .finger || scroll?.isTracking ?? false }
    private var isDecelerating: Bool { handForTesting == .fling || scroll?.isDecelerating ?? false }
    #else
    private var isTracking: Bool { scroll?.isTracking ?? false }
    private var isDecelerating: Bool { scroll?.isDecelerating ?? false }
    #endif

    /// A finger, a fling or a bounce owns the offset.
    private var readerMoves: Bool { isTracking || isDecelerating || scroll?.isDragging ?? false }

    /// The same, or the chat moved a moment ago by something else that is not the keeper, such as a page of VoiceOver.
    private var isInMotion: Bool { readerMoves || movedAt.map { $0.duration(to: .now) < .milliseconds(200) } ?? false }

    /// Also past the end, as in a bounce.
    var isAtEnd: Bool { scroll.map { $0.contentOffset.y >= end - ChatFeedEnd.tolerance } ?? true }

    func resetAttachment() { lastEnd = nil }

    func laidOut() {
        guard let scroll, let places, scroll.window != nil, !isLayingOut else { return }
        isLayingOut = true
        defer { isLayingOut = false }
        let old = frames
        window.note(width: scroll.bounds.width)
        frames = places.frames(in: scroll)
        for frame in frames { window.note(height: frame.height, of: frame.rowID) }
        if let target, let frame = frames.first(where: { $0.rowID == target.rowID }) {
            self.target = nil
            move(to: offset(for: frame, target.edge))
        } else {
            noteFit()
            if follows() { settle() } else { holdRow(from: old) }
        }
        lastOffset = scroll.contentOffset.y
        lastHeight = scroll.contentSize.height
        lastEnd = (end, lastHeight)
        cover()
    }

    private func holdRow(from old: [ThreadFeedRowFrame]) {
        // A streaming reply can receive a new ID when saved.
        let before = old.map { frame in
            written.contains(frame.rowID) && !rowIDs.contains(frame.rowID)
                ? ThreadFeedRowFrame(rowID: ThreadFeedRowFrame.streamedRowID, minY: frame.minY, maxY: frame.maxY) : frame
        }
        preserveRow(before: before, offset: lastOffset, readerMoves: readerMoves)
    }

    func settle() {
        noteFit()
        guard let scroll, scroll.window != nil, !readerMoves else { return }
        settleOffset(in: scroll, hasTarget: target != nil)
        if !isLayingOut { coverLater() }
    }

    /// A chat that shows all it has is at its end, wherever the reader went before it was that short.
    private func noteFit() {
        if let scroll, scroll.window != nil, end <= 0.5 - scroll.adjustedContentInset.top { readerWentUp = false }
    }

    /// The newest message, for a chat that opens, a send, and the way back to the end.
    func showEnd() {
        target = nil
        stopFling()
        lost = nil
        readerWentUp = false
        if window.showEnd(of: rows, viewport: viewport) {
            windowRevision += 1
        } else if let scroll, scroll.window != nil {
            if follows() { move(to: end) }
            scroll.layoutIfNeeded()
        }
    }

    /// Ends a fling, which would go on over any other move. Nothing else may call this: it takes the speed of a fling away.
    func stopFling() {
        if let scroll, readerMoves { scroll.setContentOffset(scroll.contentOffset, animated: false) }
    }

    /// Brings a row to the screen, laying it out first if need be.
    func show(_ rowID: String, at edge: Edge) {
        stopFling()
        lost = nil
        readerCameBack = false
        if let frame = frames.first(where: { $0.rowID == rowID }), window.ids.contains(rowID) {
            target = nil
            move(to: offset(for: frame, edge))
            cover()
            return
        }
        target = (rowID, edge)
        windowRevision += 1
    }

    private func offset(for frame: ThreadFeedRowFrame, _ edge: Edge) -> CGFloat {
        guard let scroll else { return 0 }
        let top = scroll.adjustedContentInset.top
        let wanted = switch edge {
        case .top: frame.minY - top
        case .center: frame.minY - top - max(0, (viewport - frame.height) / 2)
        }
        return min(end, max(-top, wanted))
    }

    func scrolled() {
        guard !isMoving, let scroll, readerMoves || abs(scroll.contentSize.height - lastHeight) < 0.5 else { return }
        let offset = scroll.contentOffset.y, end = end
        lost = nil
        movedAt = .now
        if offset >= end - ChatFeedEnd.tolerance {
            if readerWentUp { readerCameBack = true }
            readerWentUp = false
            lowest = end
        } else if offset < lastOffset, !isDecelerating || offset < lowest - 48 {
            // Without a finger the chat also comes back from a bounce, but never far above the end it had.
            readerWentUp = true
            readerCameBack = false
        }
        lowest = max(lowest, min(offset, end))
        lastOffset = offset
        if isTracking { target = nil }
        cover()
    }

    private var framesAreCurrent: Bool { frames.first?.rowID == window.ids.first && frames.last?.rowID == window.ids.last }

    /// Asks for more rows before the reader gets to the end of those laid out, a few in each frame, and lets the far ones go once the chat
    /// rests. Returns whether the next frame has more to do.
    @discardableResult
    private func cover() -> Bool {
        guard let scroll, let places, scroll.window != nil, target == nil else { return false }
        // Rows that only went away leave the others where they were, and no layout tells of it.
        if !framesAreCurrent { frames = places.frames(in: scroll) }
        // The rows asked for last are still to be laid out. Their layout asks again.
        guard framesAreCurrent, let first = frames.first, let last = frames.last else {
            waited += 1
            return waited < 30
        }
        waited = 0
        let top = scroll.contentOffset.y + scroll.adjustedContentInset.top, now = ContinuousClock.now
        // One step for each frame, also at 120 frames a second.
        let mayStep = steppedAt.map { $0.duration(to: now) > .milliseconds(6) } ?? true
        var next = window
        let step = next.cover(
            top: top, bottom: top + viewport, edges: first.minY...max(first.minY, last.maxY), in: rows, isMoving: isInMotion, mayStep: mayStep
        )
        guard step.changed else {
            window = next
            if step.more { clock.start() }
            return step.more
        }
        // A view cannot be asked for a new layout inside a layout pass. The rows still come before the next frame.
        guard !isLayingOut else {
            coverLater()
            return true
        }
        window = next
        steppedAt = now
        windowRevision += 1
        if step.more { clock.start() }
        return step.more
    }

    private func coverLater() {
        guard !coversLater else { return }
        coversLater = true
        DispatchQueue.main.async { [weak self] in
            self?.coversLater = false
            self?.cover()
        }
    }
    #else
    let isAtEnd = true
    let topRow: String? = nil
    let readerCameBack = false
    func settle() {}
    func showEnd() {}
    func stopFling() {}
    func show(_ rowID: String, at edge: Edge) {}
    #endif
}

#if canImport(UIKit)
/// Runs once for each frame of the display while there is something left to do.
@MainActor
private final class GoatBotFeedFrameClock: NSObject {
    private var link: CADisplayLink?
    /// Returns whether to go on.
    private let work: @MainActor () -> Bool

    init(_ work: @escaping @MainActor () -> Bool) {
        self.work = work
        super.init()
    }

    func start() {
        guard link == nil else { return }
        let link = CADisplayLink(target: self, selector: #selector(tick))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    @objc private func tick() {
        guard !work() else { return }
        // The link holds this object until it is ended.
        link?.invalidate()
        link = nil
    }
}
#endif

typealias GoatBotFeedLayoutProbe = FeedLayoutProbe<GoatBotFeedOffsetKeeper>
#if canImport(UIKit)
typealias GoatBotFeedLayoutProbeView = FeedLayoutProbeView<GoatBotFeedOffsetKeeper>
#endif
