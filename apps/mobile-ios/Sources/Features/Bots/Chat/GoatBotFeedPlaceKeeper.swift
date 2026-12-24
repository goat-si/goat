import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Keeps what a reader looks at where it is when the chat above it is laid out again.
///
/// Settled rows stand in a lazy stack, which guesses the height of those off screen. Every new layout of the stack, such as
/// after an older message changed or was drawn late, guesses anew. The rows below it then moved by thousands of points under a
/// reader who had scrolled up. The place is taken again in that same layout pass, before anything is drawn. A chat that follows
/// its end, a finger, a fold and a jump move the chat on their own, and nothing is held then.
@MainActor
final class GoatBotFeedPlaceKeeper {
    let places: ThreadFeedRowPlaces
    /// Whether somebody reads here and nothing else moves the chat.
    var holds: @MainActor () -> Bool = { false }

    init(places: ThreadFeedRowPlaces) { self.places = places }

    #if canImport(UIKit)
    private weak var scroll: UIScrollView?
    private var observation: NSKeyValueObservation?
    /// The rows on screen when the chat was last at rest, from top to bottom.
    private var reading: [ThreadFeedReadingPlace] = []
    /// The content height that belongs to `reading`.
    private var contentHeight: CGFloat = 0
    private var isMoving = false

    private var readerMoves: Bool { scroll.map { $0.isTracking || $0.isDragging || $0.isDecelerating } ?? false }

    fileprivate func attach(_ scroll: UIScrollView) {
        guard scroll !== self.scroll else { return }
        self.scroll = scroll
        reading = []
        observation = scroll.observe(\.contentOffset) { [weak self] _, _ in MainActor.assumeIsolated { self?.scrolled() } }
    }

    /// Rows were laid out, and nothing is drawn yet.
    fileprivate func laidOut() {
        guard let scroll, scroll.window != nil, !isMoving else { return }
        if holds(), !readerMoves {
            isMoving = true
            // The topmost row can be gone, then the next one tells.
            _ = reading.first { places.correct(to: $0) }
            stayInContent(scroll)
            isMoving = false
        }
        remember()
    }

    private func stayInContent(_ scroll: UIScrollView) {
        let insets = scroll.adjustedContentInset
        let end = ChatFeedEnd.restingOffset(
            contentHeight: scroll.contentSize.height, containerHeight: scroll.bounds.height, insetTop: insets.top, insetBottom: insets.bottom
        )
        let offset = min(end, max(-insets.top, scroll.contentOffset.y))
        if abs(offset - scroll.contentOffset.y) > 0.5 { scroll.contentOffset.y = offset }
    }

    /// Takes the rows on screen as the place to keep.
    func remember() {
        guard let scroll else { return }
        contentHeight = scroll.contentSize.height
        reading = holds() && !readerMoves ? places.onScreen : []
    }

    /// The chat is about to be moved on purpose.
    func forget() { reading = [] }

    private func scrolled() {
        guard !isMoving, let scroll else { return }
        if readerMoves { return reading = [] }
        // SwiftUI also moves the offset by itself in the middle of a new layout. That is not where the reader went.
        guard abs(scroll.contentSize.height - contentHeight) < 0.5 else { return }
        remember()
    }
    #else
    func remember() {}
    func forget() {}
    #endif
}

/// Lies behind the whole chat and is as high as it, so it takes part in every layout that changes the height.
struct GoatBotFeedPlaceProbe: ViewModifier {
    let keeper: GoatBotFeedPlaceKeeper

    func body(content: Content) -> some View {
        #if canImport(UIKit)
        content.background(GoatBotFeedPlaceProbeRepresentable(keeper: keeper).accessibilityHidden(true))
        #else
        content
        #endif
    }
}

#if canImport(UIKit)
private struct GoatBotFeedPlaceProbeRepresentable: UIViewRepresentable {
    let keeper: GoatBotFeedPlaceKeeper

    func makeUIView(context: Context) -> GoatBotFeedPlaceProbeView {
        let view = GoatBotFeedPlaceProbeView()
        view.isUserInteractionEnabled = false
        view.keeper = keeper
        return view
    }

    func updateUIView(_ view: GoatBotFeedPlaceProbeView, context: Context) {}
}

private final class GoatBotFeedPlaceProbeView: UIView {
    weak var keeper: GoatBotFeedPlaceKeeper?

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window != nil else { return }
        let scroll = sequence(first: superview, next: { $0?.superview }).lazy.compactMap { $0 as? UIScrollView }.first
        if let scroll { keeper?.attach(scroll) }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        keeper?.laidOut()
    }
}
#endif
