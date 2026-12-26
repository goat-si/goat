#if canImport(UIKit) && canImport(GhosttyKit)
#if canImport(GoatClientCore)
import GoatClientCore
#endif
import UIKit

/// Two fingers change the text size. While they move, the drawn terminal is only scaled: a new size rebuilds the terminal and
/// resizes the shell that other computers show too, so it is applied once, when the fingers lift.
extension GoatTerminalCoreView: UIGestureRecognizerDelegate {
  /// Two fingers that scroll never keep exactly the same distance. A pinch starts past this change.
  static let pinchThreshold: CGFloat = 0.08

  func installPinchGesture() {
    pinchGesture.addTarget(self, action: #selector(handlePinch(_:)))
    pinchGesture.delegate = self
    terminalViewport.addGestureRecognizer(pinchGesture)
  }

  /// Two fingers scroll until they pinch, so both gestures watch the same touches.
  public func gestureRecognizer(
    _ gestureRecognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer
  ) -> Bool {
    gestureRecognizer === pinchGesture && other === scrollPanGesture
  }

  /// A one-finger scroll that starts on the leading screen edge is the system's swipe back, not a terminal scroll.
  override public func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
    guard gestureRecognizer === scrollPanGesture, let window else {
      return super.gestureRecognizerShouldBegin(gestureRecognizer)
    }
    let startX = scrollPanGesture.location(in: window).x - scrollPanGesture.translation(in: window).x
    return !GoatTerminalEdgeSwipe.yieldsToBackSwipe(
      startX: startX,
      windowWidth: window.bounds.width,
      isRightToLeft: effectiveUserInterfaceLayoutDirection == .rightToLeft
    )
  }

  @objc func handlePinch(_ gesture: UIPinchGestureRecognizer) {
    pinch(scale: gesture.scale, state: gesture.state)
  }

  func pinch(scale: CGFloat, state: UIGestureRecognizer.State) {
    switch state {
    case .began, .changed:
      guard onFontSizeChange != nil, isPinching || abs(scale - 1) > Self.pinchThreshold else { return }
      if !isPinching {
        isPinching = true
        // Off and on again in `endPinch`: that takes the touches of this pinch away from scrolling.
        scrollPanGesture.isEnabled = false
      }
      let size = pinchedSize(scale)
      let shown = size / fontSize
      // The grid grows from its first cell, as the resized terminal will.
      let bounds = terminalViewport.bounds
      terminalViewport.transform = CGAffineTransform(a: shown, b: 0, c: 0, d: shown,
        tx: (shown - 1) * bounds.width / 2, ty: (shown - 1) * bounds.height / 2)
      onPinchPreview?(size)
    case .ended:
      let size = isPinching ? pinchedSize(scale) : fontSize
      endPinch()
      if size != fontSize { onFontSizeChange?(size) }
    default:
      endPinch()
    }
  }

  func endPinch() {
    guard isPinching else { return }
    isPinching = false
    scrollPanGesture.isEnabled = true
    terminalViewport.transform = .identity
    onPinchPreview?(nil)
  }

  private func pinchedSize(_ scale: CGFloat) -> CGFloat {
    terminalPinchFontSize(startPt: fontSize, scale: scale)
  }
}
#endif
