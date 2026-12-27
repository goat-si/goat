import SwiftUI
#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

/// How an inline chart reads a finger. A tap selects at once. A drag selects only once it moves sideways: a drag that starts
/// up or down belongs to the transcript's scroll view, so the feed keeps scrolling when a finger lands on a chart.
enum NativeChartScrub {
    /// Whether a drag that starts to move scrubs the chart. A vertical or exactly diagonal one never does. A drag can start
    /// without a measured speed; its distance decides then.
    static func beginsScrub(velocity: CGPoint, translation: CGPoint) -> Bool {
        let movement = velocity == .zero ? translation : velocity
        return abs(movement.x) > abs(movement.y)
    }
}

extension View {
    /// Tap or sideways drag to select, in the view's own coordinates. Never takes a vertical drag from a scroll view.
    func nativeChartScrub(_ select: @escaping (CGPoint) -> Void) -> some View {
        #if canImport(UIKit) && !os(macOS)
        onTapGesture(coordinateSpace: .local, perform: select)
            .gesture(NativeChartScrubPanGesture(select: select))
        #else
        modifier(NativeChartScrubDragModifier(select: select))
        #endif
    }
}

#if canImport(UIKit) && !os(macOS)
/// A UIKit pan, because only UIKit lets a recognizer refuse a drag by its direction before it takes the touch from the
/// scroll view around it.
private struct NativeChartScrubPanGesture: UIGestureRecognizerRepresentable {
    let select: (CGPoint) -> Void

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard let pan = gestureRecognizer as? UIPanGestureRecognizer else { return false }
            let view = pan.view
            return NativeChartScrub.beginsScrub(velocity: pan.velocity(in: view), translation: pan.translation(in: view))
        }
    }

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator { Coordinator() }

    func makeUIGestureRecognizer(context: Context) -> UIPanGestureRecognizer {
        let pan = UIPanGestureRecognizer()
        pan.maximumNumberOfTouches = 1
        pan.delegate = context.coordinator
        return pan
    }

    func handleUIGestureRecognizerAction(_ recognizer: UIPanGestureRecognizer, context: Context) {
        switch recognizer.state {
        case .began, .changed:
            select(context.converter.localLocation)
        default:
            break
        }
    }
}
#else
/// On the Mac a scroll is a wheel or trackpad, so a SwiftUI drag that waits for sideways movement takes nothing from it.
private struct NativeChartScrubDragModifier: ViewModifier {
    let select: (CGPoint) -> Void
    @State private var isScrubbing: Bool?
    @GestureState private var isActive = false

    func body(content: Content) -> some View {
        content
            .onTapGesture(coordinateSpace: .local, perform: select)
            .simultaneousGesture(
                DragGesture(minimumDistance: 8)
                    .updating($isActive) { _, active, _ in active = true }
                    .onChanged { value in
                        if isScrubbing == nil {
                            isScrubbing = NativeChartScrub.beginsScrub(
                                velocity: .zero, translation: CGPoint(x: value.translation.width, y: value.translation.height)
                            )
                        }
                        if isScrubbing == true { select(value.location) }
                    }
                    .onEnded { _ in isScrubbing = nil }
            )
            .onChange(of: isActive) { _, active in
                if !active { isScrubbing = nil }
            }
    }
}
#endif
