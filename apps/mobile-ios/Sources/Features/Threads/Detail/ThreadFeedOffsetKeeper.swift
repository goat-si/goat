import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The only one that moves the feed without the reader. Each time rows were laid out or the visible area changed its size, and
/// before anything is drawn, it does one of two things. A feed that follows its end is put at the end. For everybody else the
/// row at the top of the screen stays where it is. Nothing is corrected later, so nothing jumps and comes back.
@MainActor
@Observable
final class ThreadFeedOffsetKeeper {
    enum Edge: Equatable {
        /// The row's top edge this far below the top of the visible area.
        case top(CGFloat)
        case bottom
        /// The line of a match of Find in the row.
        case match(ThreadFeedMatchTarget)
    }

    @ObservationIgnored private(set) var window = ThreadFeedWindow()
    /// Changes when other rows are to be laid out.
    private var windowRevision = 0
    @ObservationIgnored private var rows: [ThreadFeedRow] = []
    @ObservationIgnored private var rowIDs: Set<String> = []
    /// The replies that came with the last change of the feed.
    @ObservationIgnored private var arrived: Set<String> = []
    /// Headers of a turn that is open. They stand above the first loaded row of the turn, so an older page takes them away from the
    /// rows below. A turn that is opened or folded now is not one of them: its header is what the reader touched.
    @ObservationIgnored private var headers: Set<String> = []
    @ObservationIgnored private var openTurns: Set<String> = []
    /// The open turns when the feed was last laid out.
    @ObservationIgnored private var laidOutOpenTurns: Set<String> = []
    /// Whether the feed is to stay at its end.
    @ObservationIgnored var follows: @MainActor () -> Bool = { true }

    /// Rows changed, also when none of them is laid out.
    @ObservationIgnored var onRows: (@MainActor () -> Void)?

    /// The rows to lay out, and the height of what is above and below them.
    func layout(_ rows: [ThreadFeedRow], all: Bool) -> (range: Range<Int>, above: CGFloat, below: CGFloat) {
        _ = windowRevision
        let ids = Set(rows.map(\.id))
        if ids != rowIDs {
            arrived = rowIDs.isEmpty ? [] : Set(rows.lazy.filter(\.isReply).map(\.id)).subtracting(rowIDs)
            rowIDs = ids
        }
        openTurns = Set(rows.lazy.filter(\.isOpenTurnHeader).map(\.id))
        headers = openTurns.intersection(laidOutOpenTurns).union(rows.lazy.filter(\.isWorkingHeader).map(\.id))
        self.rows = rows
        onRows?()
        #if canImport(UIKit)
        guard !all else { return (0..<rows.count, 0, 0) }
        var range = window.resolve(rows, following: follows(), viewport: viewport, reading: topRow)
        if let wanted = target {
            if let index = rows.firstIndex(where: { $0.id == wanted.rowID }) {
                if !range.contains(index) {
                    window.show(index, in: rows, viewport: viewport)
                    range = window.resolve(rows, following: false, viewport: viewport)
                }
            } else {
                // The feed has no such row. Waiting for it would hold back the rows the reader gets to.
                target = nil
            }
        }
        return (range, window.height(of: rows[..<range.lowerBound]), window.height(of: rows[range.upperBound...]))
        #else
        return (0..<rows.count, 0, 0)
        #endif
    }

    #if canImport(UIKit)
    @ObservationIgnored private weak var scroll: UIScrollView?
    @ObservationIgnored private weak var sizeProbe: ThreadFeedSizeProbeView?
    @ObservationIgnored private var observations: [NSKeyValueObservation] = []
    @ObservationIgnored private weak var places: ThreadFeedRowPlaces?
    /// Where the rows were in the feed when they were last laid out, from top to bottom.
    @ObservationIgnored private var frames: [ThreadFeedRowFrame] = []
    @ObservationIgnored private var target: (rowID: String, edge: Edge)?
    /// The match Find just brought to the screen, how far below the top edge its line stands, and the height its row had then. Pictures
    /// in the row can still change that. For a few seconds the line stays where it is, unless the reader or anything else moves the feed.
    @ObservationIgnored private var held: (rowID: String, match: ThreadFeedMatchTarget, y: CGFloat, height: CGFloat, until: ContinuousClock.Instant)?
    /// The reader moved the feed up since it was last at its end. Growth moves the end away and is no such move.
    @ObservationIgnored private(set) var readerWentUp = false
    @ObservationIgnored private var lastOffset: CGFloat = 0
    /// The content height that belongs to `lastOffset`. SwiftUI cuts the offset by itself when the content gets shorter, before
    /// the rows are laid out. That is no move of the reader, and where they were counts.
    @ObservationIgnored private var lastHeight: CGFloat = 0
    /// The lowest place the feed was at, without what a pull goes past the end.
    @ObservationIgnored private var lowest: CGFloat = 0
    /// The end of the feed when it was last looked at, and the content height it belongs to.
    @ObservationIgnored private var lastEnd: (offset: CGFloat, height: CGFloat)?
    /// What the reader was in the middle of when its row went away. The saved reply brings it back within a refresh or two.
    @ObservationIgnored private var lost: (place: ThreadFeedRowFrame.LostPlace, until: ContinuousClock.Instant)?
    @ObservationIgnored private var isMoving = false
    @ObservationIgnored private var isLayingOut = false
    @ObservationIgnored private var coverLater = false

    private var viewport: CGFloat {
        guard let scroll else { return 852 }
        return max(320, scroll.bounds.height - scroll.adjustedContentInset.top - scroll.adjustedContentInset.bottom)
    }

    /// A finger, a fling or a bounce owns the offset.
    private var readerMoves: Bool { scroll.map { $0.isTracking || $0.isDragging || $0.isDecelerating } ?? false }

    var isAttached: Bool { scroll != nil }

    /// The row at the top of the screen.
    private var topRow: String? {
        guard let scroll else { return nil }
        let top = scroll.contentOffset.y + scroll.adjustedContentInset.top
        let below = frames.lazy.filter { $0.maxY > top }
        return (below.first { !headers.contains($0.rowID) } ?? below.first)?.rowID
    }

    private var end: CGFloat {
        guard let scroll else { return 0 }
        let insets = scroll.adjustedContentInset
        return ChatFeedEnd.restingOffset(
            contentHeight: scroll.contentSize.height, containerHeight: scroll.bounds.height, insetTop: insets.top, insetBottom: insets.bottom
        )
    }

    func attach(_ scroll: UIScrollView, places: ThreadFeedRowPlaces) {
        self.places = places
        guard scroll !== self.scroll else { return }
        self.scroll = scroll
        frames = []
        lastOffset = scroll.contentOffset.y
        lastHeight = scroll.contentSize.height
        observations = [
            scroll.observe(\.contentOffset) { [weak self] _, _ in MainActor.assumeIsolated { self?.scrolled() } },
            scroll.observe(\.contentInset) { [weak self] _, _ in MainActor.assumeIsolated { self?.settle() } },
        ]
        sizeProbe?.removeFromSuperview()
        let probe = ThreadFeedSizeProbeView(frame: CGRect(x: 0, y: 0, width: 1, height: scroll.bounds.height))
        probe.onResize = { [weak self] in self?.settle() }
        scroll.addSubview(probe)
        sizeProbe = probe
    }

    /// A row was laid out. The first one of a layout pass has all of them measured, the others find that done.
    func laidOut(_ row: ThreadFeedRowFrame) {
        if frames.first(where: { $0.rowID == row.rowID }) != row { laidOut() }
    }

    /// Rows were laid out, and nothing is drawn yet.
    func laidOut() {
        guard let scroll, let places, scroll.window != nil, !isLayingOut else { return }
        isLayingOut = true
        defer { isLayingOut = false }
        let old = frames
        window.note(width: scroll.bounds.width)
        frames = places.frames(in: scroll)
        for frame in frames { window.note(height: frame.maxY - frame.minY, of: frame.rowID) }
        if readerMoves { held = nil }
        if let target, let frame = frames.first(where: { $0.rowID == target.rowID }) {
            self.target = nil
            stand(at: frame, target.edge)
        } else if follows() {
            settle()
        } else if let held, holdsMatch, let frame = frames.first(where: { $0.rowID == held.rowID }) {
            if abs(frame.maxY - frame.minY - held.height) > 0.5 {
                self.held?.height = frame.maxY - frame.minY
                move(to: max(-scroll.adjustedContentInset.top, min(end, line(of: held.match, in: frame, of: scroll) - held.y)))
            } else {
                holdRow(from: old)
            }
        } else {
            holdRow(from: old)
        }
        lastOffset = scroll.contentOffset.y
        lastHeight = scroll.contentSize.height
        lastEnd = (end, lastHeight)
        laidOutOpenTurns = openTurns
        cover()
    }

    private func holdRow(from old: [ThreadFeedRowFrame]) {
        guard let scroll else { return }
        let insets = scroll.adjustedContentInset
        let clock = ContinuousClock.now
        if let lost, lost.until < clock { self.lost = nil }
        let next = ThreadFeedRowFrame.place(
            keeping: (readerMoves ? scroll.contentOffset.y : lastOffset) + insets.top, viewport: viewport, before: old, after: frames, arrived: arrived, lost: lost?.place,
            headers: headers
        )
        if next.lost != lost?.place { lost = next.lost.map { ($0, clock.advanced(by: .seconds(5))) } }
        let offset = next.top - insets.top
        // Only a reader's own bounce may stand outside of the content.
        move(to: readerMoves ? offset : max(-insets.top, min(offset, end)))
    }

    /// Puts a feed that follows at its end, and one that stands past its end back on it. A finger or a fling is left alone.
    ///
    /// A reader who stopped a little before the end reads the newest message too, and no Latest shows there. When the composer or the
    /// keyboard takes room, that message goes up with it, as far as the room it takes.
    func settle() {
        guard let scroll, scroll.window != nil, !readerMoves else { return }
        let end = end, height = scroll.contentSize.height, offset = scroll.contentOffset.y
        defer { lastEnd = (end, height) }
        if follows() {
            move(to: end)
        } else if target == nil, let lastEnd, abs(lastEnd.height - height) < 0.5, abs(lastEnd.offset - end) > 0.5,
                  (0...ChatFeedTailPlacement.slack).contains(lastEnd.offset - offset) {
            move(to: max(-scroll.adjustedContentInset.top, offset + end - lastEnd.offset))
            // A match Find just showed goes along.
            held?.y -= scroll.contentOffset.y - offset
        } else if offset > end {
            move(to: end)
        }
    }

    /// Latest, a send, or the thread that opens.
    func showEnd() {
        target = nil
        held = nil
        stopFling()
        lost = nil
        readerWentUp = false
        if window.showEnd(of: rows, viewport: viewport) {
            windowRevision += 1
        } else {
            settleNow()
        }
    }

    private func settleNow() {
        guard let scroll, scroll.window != nil else { return }
        if follows() { move(to: end) }
        scroll.layoutIfNeeded()
    }

    private func stopFling() {
        if let scroll, readerMoves { scroll.setContentOffset(scroll.contentOffset, animated: false) }
    }

    /// Brings a row to the screen, laying it out first if need be.
    func show(_ rowID: String, at edge: Edge) {
        stopFling()
        lost = nil
        held = nil
        if let frame = frames.first(where: { $0.rowID == rowID }), window.ids.contains(rowID) {
            target = nil
            stand(at: frame, edge)
            return
        }
        target = (rowID, edge)
        windowRevision += 1
    }

    private var holdsMatch: Bool { held.map { $0.until > .now } ?? false }

    private func stand(at frame: ThreadFeedRowFrame, _ edge: Edge) {
        move(to: offset(for: frame, edge))
        if case .match(let match) = edge, let scroll {
            held = (frame.rowID, match, line(of: match, in: frame, of: scroll) - scroll.contentOffset.y, frame.maxY - frame.minY, .now.advanced(by: .seconds(5)))
        }
    }

    /// The middle of the match's line.
    private func line(of target: ThreadFeedMatchTarget, in frame: ThreadFeedRowFrame, of scroll: UIScrollView) -> CGFloat {
        let line = ThreadFeedMatchPlace.line(of: target.match, markdown: target.markdown, in: frame, of: scroll)
        return (line.lowerBound + line.upperBound) / 2
    }

    private func offset(for frame: ThreadFeedRowFrame, _ edge: Edge) -> CGFloat {
        guard let scroll else { return 0 }
        let insets = scroll.adjustedContentInset
        let atBottom = frame.maxY - scroll.bounds.height + insets.bottom
        let wanted = switch edge {
        case .top(let distance): frame.minY - distance - insets.top
        case .bottom: atBottom
        case .match(let target): ThreadFeedMatchOffset.offset(
            line: ThreadFeedMatchPlace.line(of: target.match, markdown: target.markdown, in: frame, of: scroll), atBottom: min(end, atBottom),
            viewport: scroll.bounds.height - insets.top - insets.bottom, insetTop: insets.top, cover: target.cover
        )
        }
        return min(end, max(-insets.top, wanted))
    }

    private func move(to offset: CGFloat) {
        guard let scroll, abs(scroll.contentOffset.y - offset) > 0.1 else { return }
        isMoving = true
        scroll.contentOffset.y = offset
        isMoving = false
        lastOffset = scroll.contentOffset.y
    }

    private func scrolled() {
        guard !isMoving, let scroll, readerMoves || abs(scroll.contentSize.height - lastHeight) < 0.5 else { return }
        let offset = scroll.contentOffset.y
        let end = end
        lost = nil
        held = nil
        if offset >= end - ChatFeedEnd.tolerance {
            readerWentUp = false
            lowest = end
        } else if offset < lastOffset, !scroll.isDecelerating || offset < lowest - 48 {
            // Without a finger the feed also comes back from a bounce, but never far above the end it had.
            readerWentUp = true
        }
        lowest = max(lowest, min(offset, end))
        lastOffset = offset
        if scroll.isTracking { target = nil }
        cover()
    }

    private var framesAreCurrent: Bool { frames.first?.rowID == window.ids.first && frames.last?.rowID == window.ids.last }

    /// Asks for more rows before the reader gets to the end of those laid out.
    private func cover() {
        guard let scroll, let places, target == nil else { return }
        // Rows that only went away leave the others where they were, and no layout tells of it.
        if !framesAreCurrent { frames = places.frames(in: scroll) }
        // The rows asked for last are still to be laid out. Their layout asks again.
        guard framesAreCurrent, let first = frames.first, let last = frames.last else { return }
        let top = scroll.contentOffset.y + scroll.adjustedContentInset.top
        var next = window
        guard next.cover(top: top, bottom: top + viewport, edges: first.minY...max(first.minY, last.maxY), in: rows) else { return }
        // A view cannot be asked for a new layout inside a layout pass.
        guard !isLayingOut else {
            guard !coverLater else { return }
            coverLater = true
            DispatchQueue.main.async { [weak self] in
                self?.coverLater = false
                self?.cover()
            }
            return
        }
        window = next
        windowRevision += 1
    }
    #else
    let isAttached = false
    let readerWentUp = false
    func settle() {}
    func showEnd() {}
    func show(_ rowID: String, at edge: Edge) {}
    #endif
}

/// The rows near the screen, between the space of those above and the space of those below.
struct ThreadFeedRowStack<Row: View>: View {
    let rows: [ThreadFeedRow]
    let keeper: ThreadFeedOffsetKeeper
    /// A picture of the feed has no screen to be near to.
    let laysOutAll: Bool
    @ViewBuilder let row: (ThreadFeedRow) -> Row

    var body: some View {
        let layout = keeper.layout(rows, all: laysOutAll)
        VStack(alignment: .leading, spacing: 0) {
            Color.clear.frame(height: layout.above).accessibilityHidden(true)
            ForEach(rows[layout.range]) { row($0) }
            Color.clear.frame(height: layout.below).accessibilityHidden(true)
        }
    }
}

/// Tells the keeper that the feed was laid out. Lies behind the whole content, so it is as high as that.
struct ThreadFeedLayoutProbe: ViewModifier {
    let keeper: ThreadFeedOffsetKeeper
    let places: ThreadFeedRowPlaces

    func body(content: Content) -> some View {
        #if canImport(UIKit)
        content.background(ThreadFeedLayoutProbeRepresentable(keeper: keeper, places: places).accessibilityHidden(true))
        #else
        content
        #endif
    }
}

#if canImport(UIKit)
private struct ThreadFeedLayoutProbeRepresentable: UIViewRepresentable {
    let keeper: ThreadFeedOffsetKeeper
    let places: ThreadFeedRowPlaces

    func makeUIView(context: Context) -> ThreadFeedLayoutProbeView {
        let view = ThreadFeedLayoutProbeView()
        view.isUserInteractionEnabled = false
        view.keeper = keeper
        view.places = places
        return view
    }

    func updateUIView(_ view: ThreadFeedLayoutProbeView, context: Context) {}
}

/// UIKit resizes this together with the scroll view, in the same call. Key-value observing does not report that change.
private final class ThreadFeedSizeProbeView: UIView {
    var onResize: (@MainActor () -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        autoresizingMask = .flexibleHeight
        isHidden = true
        isUserInteractionEnabled = false
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override var frame: CGRect {
        didSet { if frame.height != oldValue.height { onResize?() } }
    }
}

final class ThreadFeedLayoutProbeView: UIView {
    fileprivate(set) weak var keeper: ThreadFeedOffsetKeeper?
    fileprivate weak var places: ThreadFeedRowPlaces?

    private var enclosingScrollView: UIScrollView? {
        sequence(first: superview, next: { $0?.superview }).lazy.compactMap { $0 as? UIScrollView }.first
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window != nil, let places, let scroll = enclosingScrollView else { return }
        keeper?.attach(scroll, places: places)
        places.onLayout = { [weak keeper] row in keeper?.laidOut(row) }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        keeper?.laidOut()
    }

    override func safeAreaInsetsDidChange() {
        super.safeAreaInsetsDidChange()
        keeper?.settle()
    }
}
#endif
