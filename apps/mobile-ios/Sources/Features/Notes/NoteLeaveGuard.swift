import SwiftUI
#if os(iOS)
import UIKit

/// Turns off swipe-back while the note has typing that was not saved, and restores it afterwards.
private struct NoteSwipeBackBlocker: UIViewControllerRepresentable {
    let isBlocked: Bool

    func makeUIViewController(context: Context) -> Controller { Controller() }

    func updateUIViewController(_ controller: Controller, context: Context) { controller.isBlocked = isBlocked }

    static func dismantleUIViewController(_ controller: Controller, coordinator: ()) { controller.isBlocked = false }

    final class Controller: UIViewController {
        /// Only gestures this view turned off, so it never enables one that was off before.
        private var blockedGestures: [UIGestureRecognizer] = []
        /// False while another screen covers the note, so its swipe-back is left alone.
        private var isVisible = false
        var isBlocked = false {
            didSet { apply() }
        }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            isVisible = true
            apply()
        }

        override func viewWillDisappear(_ animated: Bool) {
            super.viewWillDisappear(animated)
            isVisible = false
            restore()
        }

        private func apply() {
            guard isBlocked, isVisible else { return restore() }
            for gesture in popGestures where gesture.isEnabled {
                gesture.isEnabled = false
                blockedGestures.append(gesture)
            }
        }

        private func restore() {
            blockedGestures.forEach { $0.isEnabled = true }
            blockedGestures = []
        }

        /// The edge swipe, and the swipe from anywhere in the content that iOS 26 added.
        private var popGestures: [UIGestureRecognizer] {
            guard let navigationController else { return [] }
            var gestures = [navigationController.interactivePopGestureRecognizer].compactMap { $0 }
            if #available(iOS 26.0, *), let content = navigationController.interactiveContentPopGestureRecognizer {
                gestures.append(content)
            }
            return gestures
        }
    }
}
#endif

extension View {
    /// Hides Back and turns off swipe-back while the note has typing that was not saved.
    func noteLeaveGuard(isBlocked: Bool) -> some View {
        navigationBarBackButtonHidden(isBlocked)
            #if os(iOS)
            .background(NoteSwipeBackBlocker(isBlocked: isBlocked))
            #endif
    }
}
