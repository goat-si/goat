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
    }

    @ObservationIgnored private(set) var window = ThreadFeedWindow()
    /// Changes when other rows are to be laid out.
    private var windowRevision = 0
    @ObservationIgnored private var rows: [ThreadFeedRow] = []
    /// Whether the feed is to stay at its end.
    @ObservationIgnored var follows: @MainActor () -> Bool = { true }

    /// Rows changed, also when none of them is laid out.
    @ObservationIgnored var onRows: (@MainActor () -> Void)?

    /// The rows to lay out, and the height of what is above and below them.
    func layout(_ rows: [ThreadFeedRow], all: Bool) -> (range: Range<Int>, above: CGFloat, below: CGFloat) {
        _ = windowRevision
        self.rows = rows
        onRows?()
        #if canImport(UIKit)
        guard !all else { return (0..<rows.count, 0, 0) }
        var range = window.resolve(rows, following: follows(), viewport: viewport)
        if let target, let index = rows.firstIndex(where: { $0.id == target.rowID }), !range.contains(index) {
            window.show(index, in: rows, viewport: viewport)
            range = window.resolve(rows, following: false, viewport: viewport)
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
    @ObservationIgnored private var frames: [ThreadFeedRowPlaces.Frame] = []
    @ObservationIgnored private var target: (rowID: String, edge: Edge)?
    @ObservationIgnored private var isMoving = false
    @ObservationIgnored private var isLayingOut = false
    @ObservationIgnored private var coverLater = false

    private var viewport: CGFloat {
        guard let scroll else { return 852 }
        return max(320, scroll.bounds.height - scroll.adjustedContentInset.top - scroll.adjustedContentInset.bottom)
    }

    /// A finger, a fling or a bounce owns the offset.
    private var readerMoves: Bool { scroll.map { $0.isTracking || $0.isDragging || $0.isDecelerating } ?? false }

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

    /// Rows were laid out, and nothing is drawn yet.
    func laidOut() {
        guard let scroll, let places, scroll.window != nil, !isLayingOut else { return }
        isLayingOut = true
        defer { isLayingOut = false }
        let old = frames
        window.note(width: scroll.bounds.width)
        frames = places.frames(in: scroll)
        for frame in frames { window.note(height: frame.maxY - frame.minY, of: frame.rowID) }
        if let target, let frame = frames.first(where: { $0.rowID == target.rowID }) {
            self.target = nil
            move(to: offset(for: frame, target.edge))
        } else if follows() {
            settle()
        } else {
            holdRow(from: old)
        }
        cover()
    }

    private func holdRow(from old: [ThreadFeedRowPlaces.Frame]) {
        guard let scroll else { return }
        let top = scroll.contentOffset.y + scroll.adjustedContentInset.top
        let now = Dictionary(frames.map { ($0.rowID, $0.minY) }) { first, _ in first }
        // The topmost row on screen that is still there, else the nearest one above.
        let held = old.first { $0.maxY > top && now[$0.rowID] != nil } ?? old.last { now[$0.rowID] != nil }
        let shift = held.flatMap { row in now[row.rowID].map { $0 - row.minY } } ?? 0
        let offset = scroll.contentOffset.y + shift
        // Only a reader's own bounce may stand past the end.
        move(to: readerMoves ? offset : min(offset, end))
    }

    /// Puts a feed that follows at its end, and one that stands past its end back on it. A finger or a fling is left alone.
    func settle() {
        guard let scroll, scroll.window != nil, !readerMoves else { return }
        let end = end
        if follows() || scroll.contentOffset.y > end { move(to: end) }
    }

    /// Latest, a send, or the thread that opens.
    func showEnd() {
        target = nil
        if let scroll, readerMoves { scroll.setContentOffset(scroll.contentOffset, animated: false) }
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

    /// Brings a row to the screen, laying it out first if need be.
    func show(_ rowID: String, at edge: Edge) {
        if let frame = frames.first(where: { $0.rowID == rowID }), window.ids.contains(rowID) {
            target = nil
            move(to: offset(for: frame, edge))
            return
        }
        target = (rowID, edge)
        windowRevision += 1
    }

    private func offset(for frame: ThreadFeedRowPlaces.Frame, _ edge: Edge) -> CGFloat {
        guard let scroll else { return 0 }
        let insets = scroll.adjustedContentInset
        let wanted = switch edge {
        case .top(let distance): frame.minY - distance - insets.top
        case .bottom: frame.maxY - scroll.bounds.height + insets.bottom
        }
        return min(end, max(-insets.top, wanted))
    }

    private func move(to offset: CGFloat) {
        guard let scroll, abs(scroll.contentOffset.y - offset) > 0.1 else { return }
        isMoving = true
        scroll.contentOffset.y = offset
        isMoving = false
    }

    private func scrolled() {
        guard !isMoving else { return }
        if readerMoves { target = nil }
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
    fileprivate weak var keeper: ThreadFeedOffsetKeeper?
    fileprivate weak var places: ThreadFeedRowPlaces?

    private var enclosingScrollView: UIScrollView? {
        sequence(first: superview, next: { $0?.superview }).lazy.compactMap { $0 as? UIScrollView }.first
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window != nil, let places, let scroll = enclosingScrollView else { return }
        keeper?.attach(scroll, places: places)
        places.onLayout = { [weak keeper] in keeper?.laidOut() }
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
