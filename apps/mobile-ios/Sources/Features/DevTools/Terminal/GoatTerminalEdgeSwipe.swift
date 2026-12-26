import CoreGraphics

/// The strip along the leading screen edge where iOS starts its swipe back. The terminal's scroll pan leaves a touch that
/// starts there to the navigation stack, so a terminal screen can be left with the same swipe as any other.
enum GoatTerminalEdgeSwipe {
    static let edgeWidth: CGFloat = 24

    /// Whether a pan that started at `startX` (window coordinates) belongs to the system's swipe back: the left edge,
    /// or the right edge in a right-to-left layout.
    static func yieldsToBackSwipe(startX: CGFloat, windowWidth: CGFloat, isRightToLeft: Bool) -> Bool {
        guard startX.isFinite, windowWidth.isFinite, windowWidth > 0 else { return false }
        return isRightToLeft ? startX > windowWidth - edgeWidth : startX < edgeWidth
    }
}
