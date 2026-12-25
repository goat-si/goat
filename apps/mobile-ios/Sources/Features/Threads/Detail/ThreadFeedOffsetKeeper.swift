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
    @ObservationIgnored private var workingTurns: Set<String> = []
    /// The open turns when the feed was last laid out.
    @ObservationIgnored private var laidOutOpenTurns: Set<String> = []
    /// Whether the feed is to stay at its end.
    @ObservationIgnored var follows: @MainActor () -> Bool = { true }

    /// Rows changed, also when none of them is laid out.
    @ObservationIgnored var onRows: (@MainActor () -> Void)?
    /// Gets the rows ready that come next.
    @ObservationIgnored private(set) lazy var preparer = ThreadFeedPreparer()

    /// The rows to lay out, and the height of what is above and below them.
    func layout(_ rows: [ThreadFeedRow], all: Bool) -> (range: Range<Int>, above: CGFloat, below: CGFloat) {
        _ = windowRevision
        // The window changes many times during a fling, and the rows do not.
        let areSame = Self.areSame(rows, self.rows)
        if !areSame {
            let ids = Set(rows.map(\.id))
            if ids != rowIDs {
                arrived = rowIDs.isEmpty ? [] : Set(rows.lazy.filter(\.isReply).map(\.id)).subtracting(rowIDs)
                rowIDs = ids
            }
            openTurns = Set(rows.lazy.filter(\.isOpenTurnHeader).map(\.id))
            workingTurns = Set(rows.lazy.filter(\.isWorkingHeader).map(\.id))
            self.rows = rows
        }
        // The turns that were laid out open change without any change of the rows.
        headers = openTurns.intersection(laidOutOpenTurns).union(workingTurns)
        if !areSame || !isStep { onRows?() }
        isStep = false
        #if canImport(UIKit)
        guard !all else { return (0..<rows.count, 0, 0) }
        calm = nil
        var range = window.resolve(rows, following: follows(), viewport: viewport, reading: topRow, areSame: areSame)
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
        // A reply that left the feed is not waited for.
        if !areSame, !builds.isEmpty {
            let shown = Set(window.ids)
            builds = builds.filter { shown.contains($0.key) }
        }
        preparer.prepare(rows, around: range, screen: viewport, goesDown: speed > 0, height: window.height(of:))
        return (range, window.height(of: rows[..<range.lowerBound]), window.height(of: rows[range.upperBound...]))
        #else
        return (0..<rows.count, 0, 0)
        #endif
    }

    /// Whether both are one array, which is so while the feed does not change. Arrays with the same rows in another place count as
    /// different, and are only looked at again.
    private static func areSame(_ rows: [ThreadFeedRow], _ others: [ThreadFeedRow]) -> Bool {
        rows.count == others.count && rows.withUnsafeBufferPointer { a in others.withUnsafeBufferPointer { b in a.baseAddress == b.baseAddress } }
    }

    /// The window took one of its small steps, and nothing else changed.
    @ObservationIgnored private var isStep = false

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
    /// The offsets between which enough rows are laid out. Nil when that has to be found out again.
    @ObservationIgnored private var calm: ClosedRange<CGFloat>?
    /// How far the last scroll went.
    @ObservationIgnored private var speed: CGFloat = 0
    /// The offset in the display frame before.
    @ObservationIgnored private var tickOffset: CGFloat = 0
    /// Long replies that are laid out in parts, by row.
    @ObservationIgnored private var builds: [String: ThreadFeedRowBuild] = [:]
    /// What was asked of the layout can move the rows on screen: something above them gets a height nobody knows yet.
    @ObservationIgnored private var shifts = false
    /// Display frames until the next step.
    @ObservationIgnored private var pause = 0
    /// Frames in which rows that were asked for had not been laid out.
    @ObservationIgnored private var waits = 0
    /// Lays out and takes away rows, a few in each display frame.
    @ObservationIgnored private lazy var ticker: ThreadFeedTicker = {
        let ticker = ThreadFeedTicker()
        ticker.onTick = { [weak self] in self?.tick() }
        return ticker
    }()
    #if DEBUG
    /// Tests cannot put a finger on the screen.
    @ObservationIgnored var readerMovesForTesting: Bool?
    @ObservationIgnored private(set) var coverCount = 0
    var isStepping: Bool { ticker.isRunning }
    var unfinishedRows: Set<String> { Set(builds.filter { !$1.isComplete }.keys) }
    /// A reply is on screen that has some of its parts only.
    var showsUnfinishedRow: Bool { look().map { look in distances(of: builds.filter { !$1.isComplete }, look).contains { $0.distance < 0 } } ?? false }
    #endif

    private var viewport: CGFloat {
        guard let scroll else { return 852 }
        return max(320, scroll.bounds.height - scroll.adjustedContentInset.top - scroll.adjustedContentInset.bottom)
    }

    /// A finger, a fling or a bounce owns the offset.
    private var readerMoves: Bool {
        #if DEBUG
        if let readerMovesForTesting { return readerMovesForTesting }
        #endif
        return scroll.map { $0.isTracking || $0.isDragging || $0.isDecelerating } ?? false
    }

    var isAttached: Bool { scroll != nil }

    /// How a row is laid out in parts, when it is.
    func build(of rowID: String) -> ThreadFeedRowBuild? { builds[rowID] }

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
        calm = nil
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
        // A row with some of its parts only takes the space it is likely to need.
        for frame in frames where builds[frame.rowID]?.isComplete != false { window.note(height: frame.maxY - frame.minY, of: frame.rowID) }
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
        calm = nil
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
        guard let scroll, scroll.window != nil else { return }
        calm = nil
        guard !readerMoves else { return }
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
        // Rows that are no longer needed go now that nothing moves. This can be inside a layout pass, so not at once.
        if isAttached { ticker.start() }
    }

    /// The feed is covered or closed.
    func rest() {
        ticker.stop()
        preparer.cancel()
    }

    /// Latest, a send, or the thread that opens.
    func showEnd() {
        target = nil
        held = nil
        stopFling()
        lost = nil
        readerWentUp = false
        finishBuilds()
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
        let isInParts = builds[rowID] != nil
        finishBuilds()
        if let frame = frames.first(where: { $0.rowID == rowID }), window.ids.contains(rowID) {
            target = nil
            stand(at: frame, edge)
            if isInParts, held != nil { standAgain(at: rowID, edge) }
            return
        }
        target = (rowID, edge)
        windowRevision += 1
    }

    /// The reply had only some of its parts, and the match can be in one that was not there. All of them are now laid out in the space the
    /// reply had already, and no change of its height tells of it.
    private func standAgain(at rowID: String, _ edge: Edge) {
        DispatchQueue.main.async { [weak self] in
            guard let self, held?.rowID == rowID else { return }
            layOutNow()
            guard held?.rowID == rowID, let scroll, let frame = places?.frames(in: scroll).first(where: { $0.rowID == rowID }) else { return }
            stand(at: frame, edge)
        }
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
        speed = offset - lastOffset
        lastOffset = offset
        if scroll.isTracking { target = nil }
        // Nearly every frame of a scroll ends here. The second look is at where the feed is in four frames.
        if let calm, calm.contains(offset), calm.contains(offset + speed * 4) { return }
        cover()
    }

    /// One display frame while rows are to come or go.
    private func tick() {
        guard let scroll, scroll.window != nil else { return ticker.stop() }
        if scroll.contentOffset.y == tickOffset { speed = 0 }
        tickOffset = scroll.contentOffset.y
        shifts = false
        cover(isTick: true)
        if shifts { layOutNow() }
    }

    /// Lays out what this display frame changed above the reader, and puts the reader's row back in the same call. Left alone,
    /// SwiftUI places the rows at a moment of its own, and the feed stands with new rows and the old offset until the layout pass
    /// after that.
    private func layOutNow() {
        guard let scroll, !isLayingOut else { return }
        let host = sequence(first: scroll as UIView, next: \.superview).first { $0.next is UIViewController } ?? scroll
        host.setNeedsLayout()
        host.layoutIfNeeded()
    }

    private var framesAreCurrent: Bool { frames.first?.rowID == window.ids.first && frames.last?.rowID == window.ids.last }

    /// What the reader sees and which rows are there for it. Nil while rows that were asked for are still to be laid out. Their
    /// layout asks again.
    private func look() -> ThreadFeedWindow.Look? {
        guard let scroll, let places else { return nil }
        // Rows that only went away leave the others where they were, and no layout tells of it.
        if !framesAreCurrent { frames = places.frames(in: scroll) }
        guard framesAreCurrent, let first = frames.first, let last = frames.last else { return nil }
        let top = scroll.contentOffset.y + scroll.adjustedContentInset.top
        return .init(top: top, bottom: top + viewport, edges: first.minY...max(first.minY, last.maxY), speed: speed, isMoving: readerMoves)
    }

    /// Asks for more rows before the reader gets to the end of those laid out, and lets go of those far away. What can show in the
    /// next frames comes at once. Everything else waits for the display frames, and each of them does one thing.
    private func cover(isTick: Bool = false) {
        guard target == nil else { return ticker.stop() }
        #if DEBUG
        coverCount += 1
        #endif
        guard let look = look() else {
            waits += 1
            if waits > 8 { ticker.stop() }
            return
        }
        waits = 0
        let unfinished = builds.filter { !$1.isComplete }
        let waiting = distances(of: unfinished, look)
        let due = waiting.filter { $0.distance <= abs(speed) * 2 }
        if window.isUrgent(look) || !due.isEmpty {
            // A view cannot be asked for a new layout inside a layout pass.
            guard !isLayingOut else { return coverAfterLayout() }
            shifts = shifts || !due.isEmpty
            due.forEach { $0.build.finish() }
            if window.isUrgent(look) { step(look) }
            return ticker.start()
        }
        if isTick, let next = waiting.min(by: { $0.distance < $1.distance }) {
            shifts = next.isAbove
            return next.build.addParts(within: abs(speed) > 0 ? next.distance / abs(speed) - 2 : .infinity)
        }
        var next = window
        let isWanted = next.advance(look, in: rows)
        if isTick, isWanted, pause == 0 {
            pause = ThreadFeedWindow.framesBetween
            return step(look)
        }
        if isTick { pause = max(0, pause - 1) }
        window.work = next.work
        let inset = look.top - (scroll?.contentOffset.y ?? 0)
        calm = unfinished.isEmpty ? window.calmTops(look).map { $0.lowerBound - inset...$0.upperBound - inset } : nil
        if isWanted || !unfinished.isEmpty { ticker.start() } else { ticker.stop() }
    }

    /// How far from the screen the replies are that have some of their parts only.
    private func distances(of builds: [String: ThreadFeedRowBuild], _ look: ThreadFeedWindow.Look) -> [(build: ThreadFeedRowBuild, distance: CGFloat, isAbove: Bool)] {
        guard !builds.isEmpty else { return [] }
        return frames.compactMap { frame in builds[frame.rowID].map { ($0, max(look.top - frame.maxY, frame.minY - look.bottom), frame.maxY <= look.top) } }
    }

    private func coverAfterLayout() {
        guard !coverLater else { return }
        coverLater = true
        DispatchQueue.main.async { [weak self] in
            self?.coverLater = false
            self?.cover()
        }
    }

    private func step(_ look: ThreadFeedWindow.Look) {
        let old = window.ids, isJump = look.edges.upperBound <= look.top || look.edges.lowerBound >= look.bottom
        window.learnLines(in: rows)
        guard window.advance(look, in: rows) else { return }
        let mounted = Set(window.ids)
        shifts = builds.contains { !$1.isComplete && !mounted.contains($0) }
        builds = builds.filter { mounted.contains($0.key) }
        if isJump { finishBuilds() } else { beginBuilds(besides: Set(old), look) }
        calm = nil
        isStep = true
        let first = old.first
        shifts = shifts || rows[window.known(in: rows) ?? 0..<0].prefix { $0.id != first }.contains { !window.isKnown($0) }
        windowRevision += 1
    }

    /// Long replies that came just now and cannot show yet are laid out in parts.
    private func beginBuilds(besides old: Set<String>, _ look: ThreadFeedWindow.Look) {
        let shown = rows.isEmpty ? 0..<0 : window.known(in: rows) ?? 0..<0
        var bottom = look.edges.lowerBound, top = look.edges.upperBound
        func begin(_ row: ThreadFeedRow, isFar: Bool) {
            if isFar, row.isLongReply { builds[row.id] = ThreadFeedRowBuild(height: window.height(of: row)) }
        }
        for row in rows[shown].prefix(while: { !old.contains($0.id) }).reversed() {
            begin(row, isFar: bottom < look.top - look.screen * ThreadFeedWindow.urgent)
            bottom -= window.height(of: row)
        }
        for row in rows[shown].reversed().prefix(while: { !old.contains($0.id) }).reversed() {
            begin(row, isFar: top > look.bottom + look.screen * ThreadFeedWindow.urgent)
            top += window.height(of: row)
        }
    }

    private func finishBuilds() { builds.values.forEach { $0.finish() } }
    #else
    let isAttached = false
    let readerWentUp = false
    func rest() {}
    func build(of rowID: String) -> ThreadFeedRowBuild? { nil }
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
