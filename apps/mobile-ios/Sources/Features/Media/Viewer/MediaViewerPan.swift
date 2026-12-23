import SwiftUI
#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

/// Who gets a one-finger drag in a full-screen gallery. At 1x a sideways drag belongs to the pages (`TabView(.page)` is a
/// scroll view, and a SwiftUI `DragGesture` on or inside it takes the touch even when its handler does nothing) and a
/// vertical one closes the viewer. While zoomed, every drag moves the image.
enum MediaViewerPan {
    /// The mask for the drag that moves a zoomed image. `.subviews` turns off only that drag; `.none` would also turn off
    /// the pinch it is attached to.
    static func imagePanMask(isZoomed: Bool) -> GestureMask { isZoomed ? .all : .subviews }

    /// Whether a drag that starts to move closes the viewer. A sideways or exactly diagonal one never does, so the pages
    /// get it. A drag can start without a measured speed; its distance decides then.
    static func beginsDismissal(velocity: CGPoint, translation: CGPoint, isEnabled: Bool) -> Bool {
        guard isEnabled else { return false }
        let movement = velocity == .zero ? translation : velocity
        return abs(movement.y) > abs(movement.x)
    }

    /// Where the drag would come to rest, as SwiftUI's `predictedEndTranslation` has it: a quarter second at its speed.
    static func predictedEnd(translation: CGFloat, velocity: CGFloat) -> CGFloat { translation + velocity / 4 }
}

/// One step of a vertical drag that may close a viewer.
enum MediaDismissDrag: Equatable {
    case changed(CGFloat)
    case ended(translation: CGFloat, predictedEnd: CGFloat)
    case cancelled
}

extension View {
    /// Reports vertical one-finger drags and leaves sideways ones to the pages inside.
    func mediaDismissPan(isEnabled: Bool, action: @escaping (MediaDismissDrag) -> Void) -> some View {
        #if canImport(UIKit) && !os(macOS)
        gesture(MediaDismissPanGesture(isEnabled: isEnabled, action: action))
        #else
        modifier(MediaDismissDragModifier(isEnabled: isEnabled, action: action))
        #endif
    }
}

#if canImport(UIKit) && !os(macOS)
/// A UIKit pan, because only UIKit lets a recognizer refuse a drag by its direction before it takes the touch.
struct MediaDismissPanGesture: UIGestureRecognizerRepresentable {
    let isEnabled: Bool
    let action: (MediaDismissDrag) -> Void

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var isEnabled = false

        func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard let pan = gestureRecognizer as? UIPanGestureRecognizer else { return false }
            let window = pan.view?.window
            return MediaViewerPan.beginsDismissal(
                velocity: pan.velocity(in: window), translation: pan.translation(in: window), isEnabled: isEnabled
            )
        }
    }

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator { Coordinator() }

    func makeUIGestureRecognizer(context: Context) -> UIPanGestureRecognizer {
        let pan = UIPanGestureRecognizer()
        // Two fingers are a pinch.
        pan.maximumNumberOfTouches = 1
        pan.delegate = context.coordinator
        context.coordinator.isEnabled = isEnabled
        return pan
    }

    func updateUIGestureRecognizer(_ recognizer: UIPanGestureRecognizer, context: Context) {
        context.coordinator.isEnabled = isEnabled
    }

    func handleUIGestureRecognizerAction(_ recognizer: UIPanGestureRecognizer, context: Context) {
        // Measured in the window: the view itself moves with the drag.
        let window = recognizer.view?.window
        let translation = recognizer.translation(in: window).y
        switch recognizer.state {
        case .began, .changed:
            action(.changed(translation))
        case .ended:
            let velocity = recognizer.velocity(in: window).y
            action(.ended(
                translation: translation,
                predictedEnd: MediaViewerPan.predictedEnd(translation: translation, velocity: velocity)
            ))
        case .cancelled, .failed:
            action(.cancelled)
        default:
            break
        }
    }
}
#else
/// On the Mac the viewers have buttons for their pages, so a SwiftUI drag takes nothing from them.
private struct MediaDismissDragModifier: ViewModifier {
    let isEnabled: Bool
    let action: (MediaDismissDrag) -> Void
    @State private var isClosing = false
    @GestureState private var isActive = false

    func body(content: Content) -> some View {
        content
            .simultaneousGesture(
                DragGesture(minimumDistance: 10)
                    .updating($isActive) { _, active, _ in active = true }
                    .onChanged { value in
                        if !isClosing {
                            isClosing = MediaViewerPan.beginsDismissal(
                                velocity: .zero,
                                translation: CGPoint(x: value.translation.width, y: value.translation.height),
                                isEnabled: isEnabled
                            )
                        }
                        if isClosing { action(.changed(value.translation.height)) }
                    }
                    .onEnded { value in
                        guard isClosing else { return }
                        isClosing = false
                        action(.ended(
                            translation: value.translation.height, predictedEnd: value.predictedEndTranslation.height
                        ))
                    }
            )
            .onChange(of: isActive) { _, active in
                guard !active, isClosing else { return }
                isClosing = false
                action(.cancelled)
            }
    }
}
#endif
