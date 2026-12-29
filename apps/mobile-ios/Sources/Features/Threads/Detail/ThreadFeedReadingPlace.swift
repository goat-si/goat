import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Where a row stands on screen, so the reader finds it there again after rows arrived above it.
struct ThreadFeedReadingPlace: Equatable {
    let rowID: String
    /// The row's top edge, measured from the top of the visible area.
    let top: CGFloat
    let height: CGFloat
    let viewport: CGFloat

    /// `scrollTo` puts the same fraction of the row and of the visible area on one line. This fraction gives the row its old top.
    var anchor: UnitPoint {
        let slack = viewport - height
        guard abs(slack) > 1 else { return .top }
        return UnitPoint(x: 0, y: min(1, max(0, top / slack)))
    }

    /// The row the reader looks at: the topmost one that reaches into the visible area.
    static func topmost(of rows: [ThreadFeedReadingPlace]) -> ThreadFeedReadingPlace? {
        rows.filter { $0.top + $0.height > 0 && $0.top < $0.viewport }.min { $0.top < $1.top }
    }
}

/// Finds the rows on screen when asked. Nothing is measured while the feed scrolls.
@MainActor
final class ThreadFeedRowPlaces {
    /// Rows the feed shows now. SwiftUI keeps the views of some rows that scrolled away, at their old position and not hidden.
    private var shown: [String: Int] = [:]

    func isShown(_ rowID: String) -> Bool { shown[rowID] != nil }

    /// Called in the layout pass in which a row got another size.
    var onLayout: (@MainActor (ThreadFeedRowFrame) -> Void)?

    fileprivate func note(_ rowID: String, isShown: Bool) {
        let count = (shown[rowID] ?? 0) + (isShown ? 1 : -1)
        shown[rowID] = count > 0 ? count : nil
    }

    #if canImport(UIKit)
    static let canMeasure = true
    private let markers = NSHashTable<ThreadFeedRowMarkerView>.weakObjects()
    /// Kept while no row is laid out, when no marker leads to it.
    fileprivate weak var scroll: UIScrollView?

    /// The height the reader sees.
    var viewport: CGFloat? {
        scroll.map { $0.bounds.height - $0.adjustedContentInset.top - $0.adjustedContentInset.bottom }
    }

    var description: String {
        guard let scroll else { return "offset=?" }
        return "offset=\(Int(saturating: scroll.contentOffset.y)) height=\(Int(saturating: scroll.contentSize.height)) viewport=\(Int(saturating: viewport ?? 0)) shown=\(shown.count)"
    }

    /// Moves the feed by one point and back, each with a layout pass, which makes the lazy stack look at its rows again.
    func nudge() {
        guard let scroll else { return }
        let offset = scroll.contentOffset.y
        let isAtTop = offset <= 1 - scroll.adjustedContentInset.top
        for y in [offset + (isAtTop ? 1 : -1), offset] {
            scroll.contentOffset.y = y
            scroll.layoutIfNeeded()
        }
    }

    /// The rows that are laid out, from top to bottom.
    func frames(in scroll: UIScrollView) -> [ThreadFeedRowFrame] {
        markers.allObjects.compactMap { marker -> ThreadFeedRowFrame? in
            guard marker.window != nil, marker.bounds.height > 0, marker.isDescendant(of: scroll) else { return nil }
            let frame = marker.convert(marker.bounds, to: scroll)
            return ThreadFeedRowFrame(rowID: marker.rowID, minY: frame.minY, maxY: frame.maxY)
        }
        .sorted { $0.minY < $1.minY }
    }

    fileprivate func add(_ marker: ThreadFeedRowMarkerView) { markers.add(marker) }

    private func place(of marker: ThreadFeedRowMarkerView) -> (scroll: UIScrollView, place: ThreadFeedReadingPlace)? {
        guard isShown(marker.rowID), marker.window != nil, let scroll = marker.enclosingScrollView else { return nil }
        let insets = scroll.adjustedContentInset, frame = marker.convert(marker.bounds, to: scroll)
        return (scroll, ThreadFeedReadingPlace(
            rowID: marker.rowID, top: frame.minY - scroll.contentOffset.y - insets.top, height: frame.height,
            viewport: scroll.bounds.height - insets.top - insets.bottom
        ))
    }

    #if DEBUG
    /// Tests cannot make a lazy stack drop its rows. This makes the feed believe it did.
    var hidesRowsForTesting = false
    #endif

    var current: ThreadFeedReadingPlace? {
        #if DEBUG
        if hidesRowsForTesting { return nil }
        #endif
        return .topmost(of: markers.allObjects.compactMap { place(of: $0)?.place })
    }

    /// The rows that reach into the visible area, from top to bottom.
    var onScreen: [ThreadFeedReadingPlace] {
        markers.allObjects.compactMap { place(of: $0)?.place }
            .filter { $0.top + $0.height > 0 && $0.top < $0.viewport }
            .sorted { $0.top < $1.top }
    }

    /// How many rows reach into the visible area. Rows below the lazy stack are laid out wherever they are.
    var shownCount: Int {
        markers.allObjects.count { marker in
            place(of: marker).map { $0.place.top + $0.place.height > 0 && $0.place.top < $0.place.viewport } ?? false
        }
    }

    /// The row is laid out and ends more than a screen above the visible area.
    func isFarAbove(_ rowID: String) -> Bool {
        markers.allObjects.lazy.filter { $0.rowID == rowID }.compactMap { self.place(of: $0)?.place }.first
            .map { $0.top + $0.height < -$0.viewport } ?? false
    }

    /// Moves the feed by what `scrollTo` left over. Row heights off screen are estimates, so it does not land exactly.
    /// False when the row is not laid out.
    @discardableResult
    func correct(to wanted: ThreadFeedReadingPlace) -> Bool {
        guard let (scroll, now) = markers.allObjects.lazy.filter({ $0.rowID == wanted.rowID }).compactMap({ self.place(of: $0) }).first
        else { return false }
        if abs(now.top - wanted.top) > 0.5 { scroll.contentOffset.y += now.top - wanted.top }
        return true
    }
    #else
    static let canMeasure = false
    let viewport: CGFloat? = nil
    let description = ""
    let shownCount = 0
    func isFarAbove(_ rowID: String) -> Bool { false }
    func nudge() {}
    var current: ThreadFeedReadingPlace? { nil }
    @discardableResult
    func correct(to wanted: ThreadFeedReadingPlace) -> Bool { false }
    #endif
}

/// Lies behind a row and is as large as it.
struct ThreadFeedRowMarker: ViewModifier {
    let rowID: String
    let places: ThreadFeedRowPlaces

    func body(content: Content) -> some View {
        #if canImport(UIKit)
        content.background(ThreadFeedRowMarkerRepresentable(rowID: rowID, places: places).accessibilityHidden(true))
            .onAppear { places.note(rowID, isShown: true) }
            .onDisappear { places.note(rowID, isShown: false) }
        #else
        content
        #endif
    }
}

#if canImport(UIKit)
private struct ThreadFeedRowMarkerRepresentable: UIViewRepresentable {
    let rowID: String
    let places: ThreadFeedRowPlaces

    func makeUIView(context: Context) -> ThreadFeedRowMarkerView {
        let view = ThreadFeedRowMarkerView()
        view.isUserInteractionEnabled = false
        view.rowID = rowID
        view.places = places
        places.add(view)
        return view
    }

    func updateUIView(_ view: ThreadFeedRowMarkerView, context: Context) { view.rowID = rowID }
}

final class ThreadFeedRowMarkerView: UIView {
    var rowID = ""
    weak var places: ThreadFeedRowPlaces?

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window != nil, let scroll = enclosingScrollView { places?.scroll = scroll }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard window != nil, bounds.height > 0, let scroll = enclosingScrollView else { return }
        let frame = convert(bounds, to: scroll)
        places?.onLayout?(ThreadFeedRowFrame(rowID: rowID, minY: frame.minY, maxY: frame.maxY))
    }

    var enclosingScrollView: UIScrollView? {
        var current = superview
        while let view = current {
            if let scroll = view as? UIScrollView { return scroll }
            current = view.superview
        }
        return nil
    }
}
#endif
