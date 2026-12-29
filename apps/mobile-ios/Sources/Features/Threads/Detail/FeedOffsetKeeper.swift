import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

@MainActor
class FeedOffsetKeeper {
    var follows: @MainActor () -> Bool = { true }
    var arrived: Set<String> = []
    var headers: Set<String> = []

    #if canImport(UIKit)
    fileprivate(set) weak var scroll: UIScrollView?
    fileprivate weak var sizeProbe: FeedSizeProbeView?
    fileprivate var observations: [NSKeyValueObservation] = []
    fileprivate(set) weak var places: ThreadFeedRowPlaces?
    var frames: [ThreadFeedRowFrame] = []
    var readerWentUp = false
    var lastOffset: CGFloat = 0
    // SwiftUI can clamp the offset as content shrinks, before the next layout.
    var lastHeight: CGFloat = 0
    var lowest: CGFloat = 0
    var lastEnd: (offset: CGFloat, height: CGFloat)?
    var lost: (place: ThreadFeedRowFrame.LostPlace, until: ContinuousClock.Instant)?
    private(set) var isMoving = false
    var isLayingOut = false

    var isAttached: Bool { scroll != nil }

    var initialViewport: CGFloat { 852 }

    var viewport: CGFloat {
        guard let scroll else { return initialViewport }
        return max(320, scroll.bounds.height - scroll.adjustedContentInset.top - scroll.adjustedContentInset.bottom)
    }

    var topRow: String? {
        guard let scroll else { return nil }
        let top = scroll.contentOffset.y + scroll.adjustedContentInset.top
        let below = frames.lazy.filter { $0.maxY > top }
        return (below.first { !headers.contains($0.rowID) } ?? below.first)?.rowID
    }

    var end: CGFloat {
        guard let scroll else { return 0 }
        let insets = scroll.adjustedContentInset
        return ChatFeedEnd.restingOffset(
            contentHeight: scroll.contentSize.height, containerHeight: scroll.bounds.height, insetTop: insets.top, insetBottom: insets.bottom
        )
    }

    func move(to offset: CGFloat) {
        guard let scroll, abs(scroll.contentOffset.y - offset) > 0.1 else { return }
        isMoving = true
        scroll.contentOffset.y = offset
        isMoving = false
        lastOffset = scroll.contentOffset.y
    }

    func preserveRow(before: [ThreadFeedRowFrame], offset: CGFloat, readerMoves: Bool) {
        guard let scroll else { return }
        let top = scroll.adjustedContentInset.top
        let now = ContinuousClock.now
        if let lost, lost.until < now { self.lost = nil }
        let next = ThreadFeedRowFrame.place(
            keeping: offset + top, viewport: viewport, before: before, after: frames,
            arrived: arrived, lost: lost?.place, headers: headers
        )
        if next.lost != lost?.place { lost = next.lost.map { ($0, now.advanced(by: .seconds(5))) } }
        // Only a reader's own bounce may stand outside the content.
        let wanted = next.top - top
        move(to: readerMoves ? wanted : max(-top, min(wanted, end)))
    }

    // When the keyboard changes the viewport, keep the newest message visible for readers near the end.
    func settleOffset(in scroll: UIScrollView, hasTarget: Bool, onShift: (CGFloat) -> Void = { _ in }) {
        let end = end, height = scroll.contentSize.height, offset = scroll.contentOffset.y
        defer { lastEnd = (end, height) }
        if follows() {
            move(to: end)
        } else if !hasTarget, let lastEnd, abs(lastEnd.height - height) < 0.5, abs(lastEnd.offset - end) > 0.5,
                  (0...ChatFeedTailPlacement.slack).contains(lastEnd.offset - offset) {
            move(to: max(-scroll.adjustedContentInset.top, offset + end - lastEnd.offset))
            onShift(scroll.contentOffset.y - offset)
        } else if offset > end {
            move(to: end)
        }
    }
    #else
    let isAttached = false
    let readerWentUp = false
    #endif
}

@MainActor
protocol FeedLayoutObserver: AnyObject where Self: FeedOffsetKeeper {
    #if canImport(UIKit)
    func resetAttachment()
    func scrolled()
    func settle()
    func laidOut()
    #endif
}

#if canImport(UIKit)
extension FeedLayoutObserver {
    func attach(_ scroll: UIScrollView, places: ThreadFeedRowPlaces) {
        self.places = places
        guard scroll !== self.scroll else { return }
        self.scroll = scroll
        frames = []
        resetAttachment()
        lastOffset = scroll.contentOffset.y
        lastHeight = scroll.contentSize.height
        observations = [
            scroll.observe(\.contentOffset) { @Sendable [weak self] _, _ in MainQueue.run { self?.scrolled() } },
            scroll.observe(\.contentInset) { @Sendable [weak self] _, _ in MainQueue.run { self?.settle() } },
        ]
        sizeProbe?.removeFromSuperview()
        let probe = FeedSizeProbeView(frame: CGRect(x: 0, y: 0, width: 1, height: scroll.bounds.height))
        probe.onResize = { [weak self] in self?.settle() }
        scroll.addSubview(probe)
        sizeProbe = probe
    }

    /// A row was laid out. The first one of a layout pass has all of them measured, the others find that done.
    func laidOut(_ row: ThreadFeedRowFrame) {
        if frames.first(where: { $0.rowID == row.rowID }) != row { laidOut() }
    }
}
#endif

struct FeedLayoutProbe<Keeper: FeedLayoutObserver>: ViewModifier {
    let keeper: Keeper
    let places: ThreadFeedRowPlaces

    func body(content: Content) -> some View {
        #if canImport(UIKit)
        content.background(FeedLayoutProbeRepresentable(keeper: keeper, places: places).accessibilityHidden(true))
        #else
        content
        #endif
    }
}

#if canImport(UIKit)
private struct FeedLayoutProbeRepresentable<Keeper: FeedLayoutObserver>: UIViewRepresentable {
    let keeper: Keeper
    let places: ThreadFeedRowPlaces

    func makeUIView(context: Context) -> FeedLayoutProbeView<Keeper> {
        let view = FeedLayoutProbeView<Keeper>()
        view.isUserInteractionEnabled = false
        view.keeper = keeper
        view.places = places
        return view
    }

    func updateUIView(_ view: FeedLayoutProbeView<Keeper>, context: Context) {}
}

// UIKit resizes this synchronously. KVO does not report the bounds change.
fileprivate final class FeedSizeProbeView: UIView {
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

final class FeedLayoutProbeView<Keeper: FeedLayoutObserver>: UIView {
    fileprivate(set) weak var keeper: Keeper?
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
