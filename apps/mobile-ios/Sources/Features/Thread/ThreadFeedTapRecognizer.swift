import SwiftUI
#if canImport(UIKit)
import UIKit

/// RN handleFeedTouchStart/End (ThreadDetailScreen.tsx:1393-1425): a tap on the feed closes the keyboard. SwiftUI's
/// tap gesture does not fire over the feed's selectable text views (UITextView takes the touch), so this installs a
/// UIKit tap recognizer that watches the feed's area, never cancels the touch (links, buttons and text selection
/// keep working) and ignores touches outside the feed or on a layer above it (a sheet).
struct ThreadFeedTapRecognizer: UIViewRepresentable {
    let onTap: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    /// Touches the feed tap leaves alone: a text input over the feed (the find bar's field, an editor) takes the tap to
    /// focus, and closing the keyboard on that same tap would take the focus away again (relay Job 13 step i).
    /// Selectable, non-editable feed text is not an input, so a tap there still closes the keyboard.
    static func ignoresTouch(on view: UIView) -> Bool {
        var current: UIView? = view
        while let candidate = current {
            if candidate is UINavigationBar || candidate is UITextField { return true }
            if let textView = candidate as? UITextView, textView.isEditable { return true }
            current = candidate.superview
        }
        return false
    }

    func makeUIView(context: Context) -> MarkerView {
        let view = MarkerView()
        view.isUserInteractionEnabled = false
        view.backgroundColor = .clear
        view.coordinator = context.coordinator
        context.coordinator.marker = view
        return view
    }

    func updateUIView(_ view: MarkerView, context: Context) {
        context.coordinator.onTap = onTap
    }

    static func dismantleUIView(_ view: MarkerView, coordinator: Coordinator) {
        coordinator.detach()
    }

    /// Sits behind the feed, sized like it; installs the recognizer once it is in a window.
    final class MarkerView: UIView {
        weak var coordinator: Coordinator?

        override func didMoveToWindow() {
            super.didMoveToWindow()
            coordinator?.attach(to: window)
        }
    }

    @MainActor
    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var onTap: () -> Void = {}
        weak var marker: UIView?
        private var recognizer: UITapGestureRecognizer?

        func attach(to window: UIWindow?) {
            detach()
            guard let window else { return }
            let tap = UITapGestureRecognizer(target: self, action: #selector(tapped))
            tap.cancelsTouchesInView = false
            tap.delaysTouchesBegan = false
            tap.delaysTouchesEnded = false
            tap.delegate = self
            window.addGestureRecognizer(tap)
            recognizer = tap
        }

        func detach() {
            if let recognizer { recognizer.view?.removeGestureRecognizer(recognizer) }
            recognizer = nil
        }

        @objc private func tapped() { onTap() }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            guard let marker, let window = marker.window, let touched = touch.view else { return false }
            return acceptsTap(at: touch.location(in: window), touchedView: touched)
        }

        /// Whether a touch at `location` (window coordinates) on `touched` is a feed tap.
        func acceptsTap(at location: CGPoint, touchedView touched: UIView) -> Bool {
            guard let marker, let window = marker.window else { return false }
            // The feed, plus the card slot's gaps, minus whatever floats over them (find bar, menus, floating control,
            // cards): RN's feed only gets the touches nothing above it takes.
            let registry = ThreadFeedTapRegionRegistry.shared
            let areas = [marker.convert(marker.bounds, to: window)] + registry.frames(.area, in: window)
            guard ThreadFeedTapRegions.accepts(
                location: location,
                areas: areas,
                excluded: registry.frames(.excluded, in: window)
            ) else { return false }
            // Only this screen's branch of the window: a sheet or another presented layer over the feed is not the feed.
            guard let branch = window.subviews.last(where: { marker.isDescendant(of: $0) }) else { return false }
            guard !ThreadFeedTapRecognizer.ignoresTouch(on: touched) else { return false }
            return touched.isDescendant(of: branch)
        }

        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer,
            shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
        ) -> Bool {
            true
        }
    }
}
#endif
