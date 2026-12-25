import SwiftUI

extension View {
    /// A tap, or a finger that moves sideways, inspects a chart. A finger that moves up or down scrolls what the chart is in.
    func inspectsChart(_ inspect: @escaping (CGPoint) -> Void) -> some View {
        modifier(ChartInspectGesture(inspect: inspect))
    }
}

private struct ChartInspectGesture: ViewModifier {
    let inspect: (CGPoint) -> Void

    func body(content: Content) -> some View {
        #if os(iOS)
        content
            .onTapGesture(coordinateSpace: .local, perform: inspect)
            .gesture(SidewaysPanGesture(onMove: inspect))
        #else
        content.gesture(DragGesture(minimumDistance: 0).onChanged { inspect($0.location) })
        #endif
    }
}

enum ChartInspectDirection {
    static func isSideways(_ velocity: CGPoint) -> Bool { abs(velocity.x) > abs(velocity.y) }
}

#if os(iOS)
import UIKit

/// SwiftUI's drag has no direction: on a chart it takes the finger from the scroll view, whichever way it moves.
private struct SidewaysPanGesture: UIGestureRecognizerRepresentable {
    let onMove: (CGPoint) -> Void

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator { Coordinator() }

    func makeUIGestureRecognizer(context: Context) -> UIPanGestureRecognizer {
        let pan = UIPanGestureRecognizer()
        pan.maximumNumberOfTouches = 1
        pan.delegate = context.coordinator
        return pan
    }

    func handleUIGestureRecognizerAction(_ recognizer: UIPanGestureRecognizer, context: Context) {
        guard recognizer.state == .began || recognizer.state == .changed else { return }
        onMove(context.converter.localLocation)
    }

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
            guard let pan = recognizer as? UIPanGestureRecognizer else { return true }
            return ChartInspectDirection.isSideways(pan.velocity(in: pan.view))
        }

        /// The scroll view waits until the direction is known, which is after the first few points.
        func gestureRecognizer(_ recognizer: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer) -> Bool {
            other is UIPanGestureRecognizer && other.view is UIScrollView
        }
    }
}
#endif
