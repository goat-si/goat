import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Where a feed tap counts (RN `handleFeedTouchStart/End`, `ThreadDetailScreen.tsx:1392-1446`). RN's feed is the
/// touch target and everything above it floats: the composer overlay is `pointerEvents="box-none"`
/// (`ThreadDetailScreen.tsx:1602-1603`), so a tap between the pending cards reaches the feed, while a tap on a card,
/// the find bar, the floating control or an '@'/'/' menu does not. Here the feed and the card slot are areas, and the
/// floating pieces are excluded.
public enum ThreadFeedTapRegions {
    /// Whether a tap at `location` (window coordinates) is a feed tap: inside an area and outside every excluded piece.
    public static func accepts(location: CGPoint, areas: [CGRect], excluded: [CGRect]) -> Bool {
        guard areas.contains(where: { $0.contains(location) }) else { return false }
        return !excluded.contains(where: { $0.contains(location) })
    }
}

enum ThreadFeedTapRegionKind {
    case area
    case excluded
    case ownKeyboard
}

extension View {
    /// A screen or a composer that decides itself when its keyboard closes. A tap in it is no tap outside a field.
    func ownsKeyboard() -> some View {
        #if canImport(UIKit)
        background(ThreadFeedTapRegionMarker(kind: .ownKeyboard))
        #else
        self
        #endif
    }

    /// Space where a tap closes the keyboard like a tap on the feed (the gaps of the pending card slot).
    func threadFeedTapArea() -> some View {
        #if canImport(UIKit)
        background(ThreadFeedTapRegionMarker(kind: .area))
        #else
        self
        #endif
    }

    /// A floating piece over the feed (find bar, floating control, trigger menus, pending cards): a tap on it is not a
    /// feed tap.
    func threadFeedTapExcluded() -> some View {
        #if canImport(UIKit)
        background(ThreadFeedTapRegionMarker(kind: .excluded))
        #else
        self
        #endif
    }
}

#if canImport(UIKit)
/// A clear, untouchable view behind a marked piece; the feed tap recognizer reads its frame in the window.
struct ThreadFeedTapRegionMarker: UIViewRepresentable {
    let kind: ThreadFeedTapRegionKind

    func makeUIView(context: Context) -> ThreadFeedTapRegionView {
        let view = ThreadFeedTapRegionView()
        view.kind = kind
        view.isUserInteractionEnabled = false
        view.backgroundColor = .clear
        return view
    }

    func updateUIView(_ view: ThreadFeedTapRegionView, context: Context) {
        view.kind = kind
    }
}

final class ThreadFeedTapRegionView: UIView {
    var kind: ThreadFeedTapRegionKind = .area

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil {
            ThreadFeedTapRegionRegistry.shared.remove(self)
        } else {
            ThreadFeedTapRegionRegistry.shared.add(self)
        }
    }
}

/// The region markers now in a window.
@MainActor
final class ThreadFeedTapRegionRegistry {
    static let shared = ThreadFeedTapRegionRegistry()
    private let markers = NSHashTable<ThreadFeedTapRegionView>.weakObjects()

    func add(_ marker: ThreadFeedTapRegionView) { markers.add(marker) }
    func remove(_ marker: ThreadFeedTapRegionView) { markers.remove(marker) }

    /// Frames in `window` coordinates of the visible markers of one kind.
    func frames(_ kind: ThreadFeedTapRegionKind, in window: UIWindow) -> [CGRect] {
        markers.allObjects.compactMap { marker in
            guard marker.kind == kind, marker.window === window, !marker.isHiddenInHierarchy else { return nil }
            return marker.convert(marker.bounds, to: window)
        }
    }

    /// Only pieces of the layer that was touched count: a sheet over a chat is not the chat.
    func keepsKeyboard(at location: CGPoint, touched: UIView, in window: UIWindow) -> Bool {
        let layer = window.subviews.last { touched.isDescendant(of: $0) }
        return markers.allObjects.contains { marker in
            marker.kind != .area && marker.window === window && !marker.isHiddenInHierarchy
                && layer.map(marker.isDescendant(of:)) ?? false && marker.convert(marker.bounds, to: window).contains(location)
        }
    }
}

private extension UIView {
    var isHiddenInHierarchy: Bool {
        var current: UIView? = self
        while let view = current {
            if view.isHidden || view.alpha < 0.01 { return true }
            current = view.superview
        }
        return false
    }
}
#endif
