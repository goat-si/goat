import CoreGraphics
import Foundation

// Coordinate mapping for the remote browser picture (origin/goat2 apps/mobile/src/features/browser/liveViewCoords.ts).

public struct RemoteBrowserRect: Equatable, Sendable {
    public var x: Double
    public var y: Double
    public var width: Double
    public var height: Double

    public init(x: Double, y: Double, width: Double, height: Double) {
        self.x = x
        self.y = y
        self.width = width
        self.height = height
    }
}

/// A point inside the drawn frame, each axis in 0...1.
public struct RemoteBrowserNormalizedPoint: Equatable, Sendable {
    public var x: Double
    public var y: Double

    public init(x: Double, y: Double) {
        self.x = x
        self.y = y
    }
}

/// A point in the remote page's CSS viewport pixels (what goat2.liveViewInput carries).
public struct RemoteBrowserViewportPoint: Equatable, Sendable {
    public var x: Int
    public var y: Int

    public init(x: Int, y: Int) {
        self.x = x
        self.y = y
    }
}

public enum RemoteBrowserCoordinateMapper {
    /// The rectangle an aspect-fit (resizeMode "contain") frame occupies inside the container
    /// (liveViewCoords.ts containImageRect). Nil for an unusable container; the whole container when the
    /// media size is unknown.
    public static func contentRect(
        containerWidth: Double,
        containerHeight: Double,
        mediaWidth: Double?,
        mediaHeight: Double?
    ) -> RemoteBrowserRect? {
        guard containerWidth.isFinite, containerHeight.isFinite, containerWidth > 0, containerHeight > 0 else {
            return nil
        }
        guard let mediaWidth, let mediaHeight, mediaWidth.isFinite, mediaHeight.isFinite,
              mediaWidth > 0, mediaHeight > 0
        else {
            return RemoteBrowserRect(x: 0, y: 0, width: containerWidth, height: containerHeight)
        }
        let containerAspect = containerWidth / containerHeight
        let mediaAspect = mediaWidth / mediaHeight
        if mediaAspect > containerAspect {
            let renderedHeight = containerWidth / mediaAspect
            return RemoteBrowserRect(
                x: 0,
                y: (containerHeight - renderedHeight) / 2,
                width: containerWidth,
                height: renderedHeight
            )
        }
        let renderedWidth = containerHeight * mediaAspect
        return RemoteBrowserRect(
            x: (containerWidth - renderedWidth) / 2,
            y: 0,
            width: renderedWidth,
            height: containerHeight
        )
    }

    /// Clamps a container location into the drawn frame. Letterbox and pillarbox taps clamp to the nearest
    /// edge, as on RN.
    public static func normalizedPoint(
        locationX: Double,
        locationY: Double,
        in rect: RemoteBrowserRect
    ) -> RemoteBrowserNormalizedPoint? {
        guard locationX.isFinite, locationY.isFinite, rect.width > 0, rect.height > 0 else { return nil }
        return RemoteBrowserNormalizedPoint(
            x: min(1, max(0, (locationX - rect.x) / rect.width)),
            y: min(1, max(0, (locationY - rect.y) / rect.height))
        )
    }

    /// Scales a normalized point to viewport pixels with JavaScript Math.round (halves round up).
    public static func viewportPoint(
        _ point: RemoteBrowserNormalizedPoint,
        viewportWidth: Double,
        viewportHeight: Double
    ) -> RemoteBrowserViewportPoint? {
        guard viewportWidth.isFinite, viewportHeight.isFinite, viewportWidth > 0, viewportHeight > 0 else {
            return nil
        }
        return RemoteBrowserViewportPoint(
            x: Int(saturating: javaScriptRound(point.x * viewportWidth)),
            y: Int(saturating: javaScriptRound(point.y * viewportHeight))
        )
    }

    /// Port of mapLiveViewTouchToPoint: the frame decides the fitted rectangle (falling back to the viewport's
    /// aspect), the viewport decides the scale.
    public static func mapTouch(
        locationX: Double,
        locationY: Double,
        containerWidth: Double,
        containerHeight: Double,
        viewportWidth: Double,
        viewportHeight: Double,
        frameWidth: Double?,
        frameHeight: Double?
    ) -> RemoteBrowserViewportPoint? {
        guard locationX.isFinite, locationY.isFinite, viewportWidth > 0, viewportHeight > 0 else { return nil }
        let mediaWidth = (frameWidth ?? 0) > 0 ? frameWidth : viewportWidth
        let mediaHeight = (frameHeight ?? 0) > 0 ? frameHeight : viewportHeight
        guard let rect = contentRect(
            containerWidth: containerWidth,
            containerHeight: containerHeight,
            mediaWidth: mediaWidth,
            mediaHeight: mediaHeight
        ),
            let normalized = normalizedPoint(locationX: locationX, locationY: locationY, in: rect)
        else {
            return nil
        }
        return viewportPoint(normalized, viewportWidth: viewportWidth, viewportHeight: viewportHeight)
    }

    /// Where a normalized agent cursor sits inside the container (liveViewCursorPosition), rounded to 0.01 pt.
    public static func overlayPosition(
        _ point: RemoteBrowserNormalizedPoint,
        containerWidth: Double,
        containerHeight: Double,
        frameWidth: Double?,
        frameHeight: Double?
    ) -> CGPoint? {
        guard let rect = contentRect(
            containerWidth: containerWidth,
            containerHeight: containerHeight,
            mediaWidth: frameWidth,
            mediaHeight: frameHeight
        ) else {
            return nil
        }
        let fx = min(1, max(0, point.x))
        let fy = min(1, max(0, point.y))
        return CGPoint(
            x: javaScriptRound((rect.x + fx * rect.width) * 100) / 100,
            y: javaScriptRound((rect.y + fy * rect.height) * 100) / 100
        )
    }

    static func javaScriptRound(_ value: Double) -> Double {
        (value + 0.5).rounded(.down)
    }
}
