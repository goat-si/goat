import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Closes the keyboard on a tap outside the focused field and on a drag into the keyboard, on every screen and sheet of the window
/// (MOB-CRAFT-03). The tap is only watched, so buttons, links and rows under the finger keep working.
struct GoatOutsideTapDismissal: ViewModifier {
    /// The padding a field has inside its frame.
    static let slack: CGFloat = 12

    static func isOutside(_ tap: CGPoint, field: CGRect) -> Bool { !field.insetBy(dx: -slack, dy: -slack).contains(tap) }

    func body(content: Content) -> some View {
        content
            .scrollDismissesKeyboard(.interactively)
            #if canImport(UIKit)
            .background(OutsideTapWatcher().accessibilityHidden(true))
            #endif
    }
}

#if canImport(UIKit)
private struct OutsideTapWatcher: UIViewRepresentable {
    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> Anchor {
        let view = Anchor()
        view.isUserInteractionEnabled = false
        view.coordinator = context.coordinator
        return view
    }

    func updateUIView(_ view: Anchor, context: Context) {}

    static func dismantleUIView(_ view: Anchor, coordinator: Coordinator) { coordinator.move(to: nil) }

    /// Sheets are drawn in the same window, so one recognizer there sees their taps too.
    final class Anchor: UIView {
        weak var coordinator: Coordinator?

        override func didMoveToWindow() {
            super.didMoveToWindow()
            coordinator?.move(to: window)
        }
    }

    @MainActor
    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        private var recognizer: UITapGestureRecognizer?
        private weak var touched: UIView?

        func move(to window: UIWindow?) {
            if let recognizer { recognizer.view?.removeGestureRecognizer(recognizer) }
            recognizer = nil
            guard let window else { return }
            let tap = UITapGestureRecognizer(target: self, action: #selector(tapped))
            tap.cancelsTouchesInView = false
            tap.delaysTouchesEnded = false
            tap.delegate = self
            window.addGestureRecognizer(tap)
            recognizer = tap
        }

        @objc private func tapped(_ tap: UITapGestureRecognizer) {
            guard let window = tap.view as? UIWindow, let touched, let field = ChatKeyboardDismisser.focusedField(in: window) else { return }
            let place = tap.location(in: window)
            guard GoatOutsideTapDismissal.isOutside(place, field: field.convert(field.bounds, to: window)),
                  !ThreadFeedTapRegionRegistry.shared.keepsKeyboard(at: place, touched: touched, in: window) else { return }
            Task { @MainActor in
                // The tapped control may move the focus itself. Then the keyboard is its business.
                try? await Task.sleep(for: .milliseconds(ChatKeyboardDismissGate.judgeDelayMs))
                if field.isFirstResponder { field.resignFirstResponder() }
            }
        }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            touched = touch.view
            return touch.view.map { !ThreadFeedTapRecognizer.ignoresTouch(on: $0) } ?? false
        }

        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer
        ) -> Bool { true }
    }
}
#endif
