import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Where a chat feed stands relative to the end of its content, by the scroll view's own numbers.
///
/// A `LazyVStack` only estimates the height of rows it has not laid out. When a thread opens, tall markdown rows settle
/// or the keyboard moves, the estimate changes under the scroll offset. The screen can then go blank in two ways: the
/// offset lies past the end of the content, or the stack has no row laid out at the estimated end.
enum ChatFeedEnd {
    static let tolerance: CGFloat = 4

    /// The largest offset at rest: content that fits rests at its top.
    static func restingOffset(
        contentHeight: CGFloat, containerHeight: CGFloat, insetTop: CGFloat, insetBottom: CGFloat
    ) -> CGFloat {
        max(-insetTop, contentHeight + insetBottom - containerHeight)
    }

    /// The viewport shows empty space below the last row.
    static func isPastEnd(
        offsetY: CGFloat, contentHeight: CGFloat, containerHeight: CGFloat, insetTop: CGFloat, insetBottom: CGFloat
    ) -> Bool {
        guard containerHeight > 0, offsetY.isFinite, contentHeight.isFinite else { return false }
        let end = restingOffset(
            contentHeight: contentHeight, containerHeight: containerHeight, insetTop: insetTop, insetBottom: insetBottom
        )
        return offsetY > end + tolerance
    }
}

/// Where the feed's real last point is on screen.
enum ChatFeedTailPlacement: Equatable, Sendable {
    /// At the bottom of the viewport, or anywhere on it when the whole feed fits.
    case settled
    /// Too high: the reader looks at empty space under it.
    case aboveEmptySpace
    /// Below the viewport: newer rows are waiting there.
    case belowViewport
    /// The lazy stack has not laid it out.
    case missing

    /// The feed's bottom padding, and a little more.
    static let slack: CGFloat = 48

    /// `gap` is how far the last point lies above (positive) or below (negative) the bottom of the viewport.
    static func resolve(laidOut: Bool, gap: CGFloat, contentFits: Bool, pastEnd: Bool) -> Self {
        guard laidOut else { return .missing }
        if gap < -slack { return .belowViewport }
        if contentFits { return pastEnd ? .aboveEmptySpace : .settled }
        return gap > slack ? .aboveEmptySpace : .settled
    }

    /// Whether a feed at rest has to be brought back. A reader who scrolled up has left the end on purpose.
    func isStranded(following: Bool, pastEnd: Bool) -> Bool {
        switch self {
        case .settled, .belowViewport: false
        case .aboveEmptySpace: true
        case .missing: following || pastEnd
        }
    }
}

/// Follows one scroll to the end until the last row is really on screen, then stops. Rows measured for the first time by
/// that scroll change the content height again, so a single scroll can miss.
///
/// A miss can leave the lazy stack with no row laid out at all. Scrolling to the end again then does nothing, because the
/// scroll view already rests at the estimated end. A correction therefore moves up to an earlier row first and to the end
/// after it (the same way out as a reader who scrolls up), each time from further back.
struct ChatFeedTailStabilizer: Equatable, Sendable {
    /// Two frames at 60 Hz: enough for the scroll to lay out and report its geometry.
    static let sampleIntervalMs: UInt64 = 32
    static let maxCorrections = 5
    static let stableSamplesNeeded = 2

    enum Step: Equatable, Sendable { case wait, scrollToRow(fromEnd: Int), scrollToEnd, finished }

    private(set) var corrections = 0
    private var stableSamples = 0
    private var missedSamples = 0
    private var movedUp = false

    /// The next move, one sample after the last one. `grew`: rows changed since then.
    mutating func step(_ tail: ChatFeedTailPlacement, grew: Bool = false) -> Step {
        if movedUp {
            movedUp = false
            return .scrollToEnd
        }
        if tail == .settled {
            missedSamples = 0
            // Following a reply that stays in view costs no correction.
            stableSamples = grew ? 0 : stableSamples + 1
            if grew { return .scrollToEnd }
            return stableSamples >= Self.stableSamplesNeeded ? .finished : .wait
        }
        stableSamples = 0
        missedSamples += 1
        // Geometry can arrive a frame after the scroll.
        guard missedSamples > 1 else { return .wait }
        guard corrections < Self.maxCorrections else { return .finished }
        missedSamples = 0
        corrections += 1
        // With the last row laid out only the offset is off, and the end alone usually fixes it without showing earlier rows.
        guard tail == .missing || (tail == .aboveEmptySpace && corrections > 1) else { return .scrollToEnd }
        movedUp = true
        return .scrollToRow(fromEnd: 2 << (2 * corrections))
    }
}

/// Measures the feed's last point the moment it is asked. SwiftUI's geometry callbacks only say when to look: after a
/// resize or a jump they can keep reporting an outdated offset, content height or marker position.
@MainActor
final class ChatFeedTail {
    #if canImport(UIKit)
    fileprivate weak var marker: ChatFeedTailMarkerView?
    #endif

    /// `contentFits` and `pastEnd` are SwiftUI's last report, used only where UIKit cannot be asked.
    func placement(contentFits: Bool, pastEnd: Bool) -> ChatFeedTailPlacement {
        #if canImport(UIKit)
        guard let marker, marker.window != nil, let scroll = marker.enclosingScrollView else { return .missing }
        let inset = scroll.adjustedContentInset
        let viewportBottom = scroll.contentOffset.y + scroll.bounds.height - inset.bottom
        return .resolve(
            laidOut: true,
            gap: viewportBottom - marker.convert(marker.bounds, to: scroll).maxY,
            contentFits: scroll.contentSize.height + inset.top + inset.bottom <= scroll.bounds.height + 0.5,
            pastEnd: ChatFeedEnd.isPastEnd(
                offsetY: scroll.contentOffset.y, contentHeight: scroll.contentSize.height,
                containerHeight: scroll.bounds.height, insetTop: inset.top, insetBottom: inset.bottom
            )
        )
        #else
        return pastEnd ? .aboveEmptySpace : .settled
        #endif
    }
}

/// Puts the marker on the feed's last point.
struct ChatFeedTailProbe: ViewModifier {
    let tail: ChatFeedTail
    /// The lazy stack dropped the end of the feed. Rows can vanish with no change of size or offset, so this is the only
    /// sign of it. A reader who scrolls up causes it too; the caller tells the two apart.
    let onLost: @MainActor () -> Void

    func body(content: Content) -> some View {
        #if canImport(UIKit)
        content.background(ChatFeedTailMarker(tail: tail, onLost: onLost))
        #else
        content
        #endif
    }
}

#if canImport(UIKit)
private struct ChatFeedTailMarker: UIViewRepresentable {
    let tail: ChatFeedTail
    let onLost: @MainActor () -> Void

    func makeUIView(context: Context) -> ChatFeedTailMarkerView {
        let view = ChatFeedTailMarkerView()
        view.isUserInteractionEnabled = false
        view.backgroundColor = .clear
        view.tail = tail
        return view
    }

    func updateUIView(_ view: ChatFeedTailMarkerView, context: Context) {
        view.onLost = onLost
    }
}

final class ChatFeedTailMarkerView: UIView {
    fileprivate weak var tail: ChatFeedTail?
    fileprivate var onLost: @MainActor () -> Void = {}

    fileprivate var enclosingScrollView: UIScrollView? {
        var current = superview
        while let view = current {
            if let scroll = view as? UIScrollView { return scroll }
            current = view.superview
        }
        return nil
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window != nil {
            tail?.marker = self
        } else if tail?.marker === self {
            // A chat switch adds the new chat's marker before the old one goes away, so a marker only clears itself.
            tail?.marker = nil
            // After this layout pass: a scroll cannot start inside it.
            Task { @MainActor [onLost] in onLost() }
        }
    }
}
#endif
