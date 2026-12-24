import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The only one that moves a bot chat without the reader, as `ThreadFeedOffsetKeeper` is for a thread. Each time rows were laid out or the
/// visible area changed its size, and before anything is drawn, it does one of two things. A chat that follows its end is put at the
/// end. For everybody else the row at the top of the screen stays where it is. Nothing is corrected later, so nothing jumps and comes back.
@MainActor
@Observable
final class GoatBotFeedOffsetKeeper {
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
    /// The replies that came with the last change of the chat.
    @ObservationIgnored private var arrived: Set<String> = []
    @ObservationIgnored private var headers: Set<String> = []
    /// Replies that were written here. One can get another ID when it is saved.
    @ObservationIgnored private var written: Set<String> = []
    /// Whether the chat is to stay at its end.
    @ObservationIgnored var follows: @MainActor () -> Bool = { true }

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
    @ObservationIgnored private weak var scroll: UIScrollView?
    @ObservationIgnored private weak var sizeProbe: GoatBotFeedSizeProbeView?
    @ObservationIgnored private var observations: [NSKeyValueObservation] = []
    @ObservationIgnored private weak var places: ThreadFeedRowPlaces?
    /// Where the rows were in the chat when they were last laid out, from top to bottom.
    @ObservationIgnored private var frames: [ThreadFeedRowFrame] = []
    @ObservationIgnored private var target: (rowID: String, edge: Edge)?
    /// The reader moved the chat up since it was last at its end. Growth moves the end away and is no such move.
    @ObservationIgnored private(set) var readerWentUp = false
    /// The reader then came back to the end, also by a way that has no phases, such as VoiceOver going to a message.
    @ObservationIgnored private(set) var readerCameBack = false
    @ObservationIgnored private var lastOffset: CGFloat = 0
    /// The content height that belongs to `lastOffset`. SwiftUI cuts the offset by itself when the content gets shorter, before the rows are
    /// laid out. That is no move of the reader, and where they were counts.
    @ObservationIgnored private var lastHeight: CGFloat = 0
    /// The lowest place the chat was at, without what a pull goes past the end.
    @ObservationIgnored private var lowest: CGFloat = 0
    /// The end of the chat when it was last looked at, and the content height it belongs to.
    @ObservationIgnored private var lastEnd: (offset: CGFloat, height: CGFloat)?
    /// What the reader was in the middle of when its row went away. The saved reply brings it back within a refresh or two.
    @ObservationIgnored private var lost: (place: ThreadFeedRowFrame.LostPlace, until: ContinuousClock.Instant)?
    @ObservationIgnored private var isMoving = false
    @ObservationIgnored private var isLayingOut = false
    @ObservationIgnored private var coversLater = false
    @ObservationIgnored private var movedAt: ContinuousClock.Instant?
    @ObservationIgnored private var steppedAt: ContinuousClock.Instant?
    /// Frames in which the rows asked for were still not there.
    @ObservationIgnored private var waited = 0
    @ObservationIgnored private lazy var clock = GoatBotFeedFrameClock { [weak self] in self?.cover() ?? false }

    private var viewport: CGFloat {
        // Before the first layout the screen is not known. Too few rows would leave a gap in the first frame.
        guard let scroll else { return UIDevice.current.userInterfaceIdiom == .pad ? 1_366 : 852 }
        return max(320, scroll.bounds.height - scroll.adjustedContentInset.top - scroll.adjustedContentInset.bottom)
    }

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

    var isAttached: Bool { scroll != nil }

    /// Also past the end, as in a bounce.
    var isAtEnd: Bool { scroll.map { $0.contentOffset.y >= end - ChatFeedEnd.tolerance } ?? true }

    /// The row at the top of the screen.
    var topRow: String? {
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

    fileprivate func attach(_ scroll: UIScrollView, places: ThreadFeedRowPlaces) {
        self.places = places
        guard scroll !== self.scroll else { return }
        self.scroll = scroll
        frames = []
        lastEnd = nil
        lastOffset = scroll.contentOffset.y
        lastHeight = scroll.contentSize.height
        observations = [
            scroll.observe(\.contentOffset) { [weak self] _, _ in MainActor.assumeIsolated { self?.scrolled() } },
            scroll.observe(\.contentInset) { [weak self] _, _ in MainActor.assumeIsolated { self?.settle() } },
        ]
        sizeProbe?.removeFromSuperview()
        let probe = GoatBotFeedSizeProbeView(frame: CGRect(x: 0, y: 0, width: 1, height: scroll.bounds.height))
        probe.onResize = { [weak self] in self?.settle() }
        scroll.addSubview(probe)
        sizeProbe = probe
    }

    /// A row was laid out. The first one of a layout pass has all of them measured, the others find that done.
    fileprivate func laidOut(_ row: ThreadFeedRowFrame) {
        if frames.first(where: { $0.rowID == row.rowID }) != row { laidOut() }
    }

    /// Rows were laid out, and nothing is drawn yet.
    fileprivate func laidOut() {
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
        } else if !scroll.isScrollAnimating {
            // A page of VoiceOver or a scroll to the top ends where it is when anybody else sets the offset.
            noteFit()
            if follows() { settle() } else { holdRow(from: old) }
        }
        lastOffset = scroll.contentOffset.y
        lastHeight = scroll.contentSize.height
        lastEnd = (end, lastHeight)
        cover()
    }

    private func holdRow(from old: [ThreadFeedRowFrame]) {
        guard let scroll else { return }
        let insets = scroll.adjustedContentInset, now = ContinuousClock.now
        if let lost, lost.until < now { self.lost = nil }
        // The rules of a thread know the reply that is written by one ID. Here it has its own, and counts as gone only when it is.
        let before = old.map { frame in
            written.contains(frame.rowID) && !rowIDs.contains(frame.rowID)
                ? ThreadFeedRowFrame(rowID: ThreadFeedRowFrame.streamedRowID, minY: frame.minY, maxY: frame.maxY) : frame
        }
        let next = ThreadFeedRowFrame.place(
            keeping: lastOffset + insets.top, viewport: viewport, before: before, after: frames, arrived: arrived, lost: lost?.place, headers: headers
        )
        if let place = next.lost {
            if place != lost?.place { lost = (place, now.advanced(by: .seconds(5))) }
        } else {
            lost = nil
        }
        let offset = next.top - insets.top
        move(to: readerMoves ? offset : max(-insets.top, min(offset, end)))
    }

    /// Puts a chat that follows at its end, and one that stands past its end back on it. A finger or a fling is left alone.
    ///
    /// A reader who stopped a little before the end reads the newest message too. When the composer or the keyboard takes room, that message
    /// goes up with it, as far as the room it takes.
    func settle() {
        noteFit()
        guard let scroll, scroll.window != nil, !readerMoves, !scroll.isScrollAnimating else { return }
        let end = end, height = scroll.contentSize.height, offset = scroll.contentOffset.y
        defer { lastEnd = (end, height) }
        if follows() {
            move(to: end)
        } else if target == nil, let lastEnd, abs(lastEnd.height - height) < 0.5, abs(lastEnd.offset - end) > 0.5,
                  (0...ChatFeedTailPlacement.slack).contains(lastEnd.offset - offset) {
            move(to: max(-scroll.adjustedContentInset.top, offset + end - lastEnd.offset))
        } else if offset > end {
            move(to: end)
        }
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

    private func move(to offset: CGFloat) {
        guard let scroll, abs(scroll.contentOffset.y - offset) > 0.1 else { return }
        isMoving = true
        scroll.contentOffset.y = offset
        isMoving = false
        lastOffset = scroll.contentOffset.y
    }

    private func scrolled() {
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
    let isAttached = false
    let isAtEnd = true
    let topRow: String? = nil
    let readerWentUp = false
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

/// UIKit resizes this together with the scroll view, in the same call. Key-value observing does not report that change.
private final class GoatBotFeedSizeProbeView: UIView {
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

private struct GoatBotFeedLayoutProbeRepresentable: UIViewRepresentable {
    let keeper: GoatBotFeedOffsetKeeper
    let places: ThreadFeedRowPlaces

    func makeUIView(context: Context) -> GoatBotFeedLayoutProbeView {
        let view = GoatBotFeedLayoutProbeView()
        view.isUserInteractionEnabled = false
        view.keeper = keeper
        view.places = places
        return view
    }

    func updateUIView(_ view: GoatBotFeedLayoutProbeView, context: Context) {}
}

final class GoatBotFeedLayoutProbeView: UIView {
    fileprivate(set) weak var keeper: GoatBotFeedOffsetKeeper?
    fileprivate weak var places: ThreadFeedRowPlaces?

    override func didMoveToWindow() {
        super.didMoveToWindow()
        let scroll = sequence(first: superview, next: { $0?.superview }).lazy.compactMap { $0 as? UIScrollView }.first
        guard window != nil, let places, let scroll else { return }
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

/// Tells the keeper that the chat was laid out. Lies behind the whole content, so it is as high as that.
struct GoatBotFeedLayoutProbe: ViewModifier {
    let keeper: GoatBotFeedOffsetKeeper
    let places: ThreadFeedRowPlaces

    func body(content: Content) -> some View {
        #if canImport(UIKit)
        content.background(GoatBotFeedLayoutProbeRepresentable(keeper: keeper, places: places).accessibilityHidden(true))
        #else
        content
        #endif
    }
}
