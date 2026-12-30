import CoreGraphics
import Foundation

/// Pure local zoom & pan math for the Remote Browser viewport, mirrored 1:1 with Android `RemoteBrowserViewportZoom.kt`.
/// Keeps `1.0x` silent (`showsResetChip == false`, `PHIL-02`) and maps zoomed 1-finger touches back to exact unzoomed
/// container coordinates before `RemoteBrowserCoordinateMapper`.
public struct RemoteBrowserViewportZoomState: Equatable, Sendable {
    public static let minScale: CGFloat = 1.0
    public static let maxScale: CGFloat = 4.0
    public static let doubleTapScale: CGFloat = 2.2
    public static let resetChipThreshold: CGFloat = 1.01

    public var scale: CGFloat
    public var offset: CGSize

    public init(scale: CGFloat = 1.0, offset: CGSize = .zero) {
        self.scale = scale
        self.offset = offset
    }

    public static let identity = RemoteBrowserViewportZoomState()

    /// Shown only when zoomed past the epsilon threshold (`PHIL-02` Default Is Silent).
    public var showsResetChip: Bool { scale > Self.resetChipThreshold }

    public var zoomPercentLabel: String {
        "\(Int((scale * 100).rounded()))%"
    }

    /// Clamps `scale` into `[1.0, 4.0]` and constrains `offset` so the zoomed viewport never drifts off canvas.
    public static func clamped(scale: CGFloat, offset: CGSize, in containerSize: CGSize) -> RemoteBrowserViewportZoomState {
        let clampedScale = min(max(scale.isFinite ? scale : minScale, minScale), maxScale)
        if clampedScale <= resetChipThreshold || containerSize.width <= 0 || containerSize.height <= 0 {
            return .identity
        }
        let maxOffsetX = (containerSize.width * (clampedScale - 1)) / 2
        let maxOffsetY = (containerSize.height * (clampedScale - 1)) / 2
        let clampedX = min(max(offset.width.isFinite ? offset.width : 0, -maxOffsetX), maxOffsetX)
        let clampedY = min(max(offset.height.isFinite ? offset.height : 0, -maxOffsetY), maxOffsetY)
        return RemoteBrowserViewportZoomState(scale: clampedScale, offset: CGSize(width: clampedX, height: clampedY))
    }

    /// Toggles `1.0x <-> 2.2x` centered around `tapPoint` in View Mode.
    public func toggledDoubleTap(at tapPoint: CGPoint, in containerSize: CGSize) -> RemoteBrowserViewportZoomState {
        if showsResetChip { return .identity }
        let center = CGPoint(x: containerSize.width / 2, y: containerSize.height / 2)
        let targetScale = Self.doubleTapScale
        let dx = (center.x - tapPoint.x) * (targetScale - 1)
        let dy = (center.y - tapPoint.y) * (targetScale - 1)
        return Self.clamped(scale: targetScale, offset: CGSize(width: dx, height: dy), in: containerSize)
    }

    /// Applies a pinch factor + pan delta from a base state.
    public func applying(
        magnification: CGFloat,
        translation: CGSize,
        in containerSize: CGSize
    ) -> RemoteBrowserViewportZoomState {
        let nextScale = scale * magnification
        let nextOffset = CGSize(width: offset.width + translation.width, height: offset.height + translation.height)
        return Self.clamped(scale: nextScale, offset: nextOffset, in: containerSize)
    }

    /// Inverse transform from visible screen point inside the viewport box back into the unzoomed content coordinates.
    /// SwiftUI scales around center then applies `.offset(offset)`:
    /// `screen = center + (content - center) * scale + offset`
    /// => `content = center + (screen - center - offset) / scale`.
    public func inversePoint(_ point: CGPoint, in containerSize: CGSize) -> CGPoint {
        guard showsResetChip, containerSize.width > 0, containerSize.height > 0 else { return point }
        let cx = containerSize.width / 2
        let cy = containerSize.height / 2
        let contentX = cx + (point.x - cx - offset.width) / scale
        let contentY = cy + (point.y - cy - offset.height) / scale
        return CGPoint(
            x: min(max(contentX, 0), containerSize.width),
            y: min(max(contentY, 0), containerSize.height)
        )
    }
}
