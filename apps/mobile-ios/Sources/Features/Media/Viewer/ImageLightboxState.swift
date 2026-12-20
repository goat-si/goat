import Foundation
import CoreGraphics

/// Immutable media descriptor displayed inside `GoatMediaViewer` / `ImageLightboxView`.
public struct LightboxMediaItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String?
    public let accessibilityDescription: String
    public let imageURL: URL?
    public let imageData: Data?
    public let shareURL: URL?

    public init(
        id: String,
        title: String? = nil,
        accessibilityDescription: String,
        imageURL: URL? = nil,
        imageData: Data? = nil,
        shareURL: URL? = nil
    ) {
        self.id = id
        self.title = title
        self.accessibilityDescription = accessibilityDescription
        self.imageURL = imageURL
        self.imageData = imageData
        self.shareURL = shareURL
    }

    /// Explicit shareable URL used by the single-bar top chrome Share action.
    /// Never falls back to raw `imageURL` (which may carry pre-signed or authenticated tokens).
    public var effectiveShareURL: URL? {
        guard let shareURL,
              let scheme = shareURL.scheme?.lowercased(),
              scheme == "https" || scheme == "file" else {
            return nil
        }
        return shareURL
    }
}

/// Pure, deterministic zoom, pan, rubber-band, and index-clamping physics for `GoatMediaViewer`.
public enum ImageLightboxPhysics {
    public static let minZoomScale: CGFloat = 1.0
    public static let maxZoomScale: CGFloat = 4.0
    public static let doubleTapZoomScale: CGFloat = 2.5
    public static let zoomResetEpsilon: CGFloat = 0.01
    public static let dismissDragThreshold: CGFloat = 120.0
    public static let dismissVelocityThreshold: CGFloat = 160.0
    public static let maxRubberBandTravel: CGFloat = 320.0

    public static func clampedZoomScale(_ rawScale: CGFloat) -> CGFloat {
        guard rawScale.isFinite else { return minZoomScale }
        return min(max(rawScale, minZoomScale), maxZoomScale)
    }

    public static func toggledDoubleTapScale(current: CGFloat) -> CGFloat {
        clampedZoomScale(current) > minZoomScale + zoomResetEpsilon ? minZoomScale : doubleTapZoomScale
    }

    public static func rubberBandTranslation(
        rawTranslation: CGFloat,
        maxTravel: CGFloat = maxRubberBandTravel
    ) -> CGFloat {
        guard rawTranslation.isFinite, maxTravel > 0 else { return 0 }
        let magnitude = abs(rawTranslation)
        guard magnitude > 0 else { return 0 }
        let resisted = (magnitude * maxTravel) / (magnitude + maxTravel)
        return rawTranslation < 0 ? -resisted : resisted
    }

    public static func shouldDismiss(
        verticalTranslation: CGFloat,
        predictedEndTranslation: CGFloat = 0,
        zoomScale: CGFloat
    ) -> Bool {
        guard clampedZoomScale(zoomScale) <= minZoomScale + zoomResetEpsilon else { return false }
        let currentDistance = verticalTranslation.isFinite ? abs(verticalTranslation) : 0
        let predictedDistance = predictedEndTranslation.isFinite ? abs(predictedEndTranslation) : 0
        return currentDistance >= dismissDragThreshold || predictedDistance >= dismissVelocityThreshold
    }

    public static func scrimOpacity(forVerticalTranslation translation: CGFloat) -> Double {
        guard translation.isFinite else { return 1.0 }
        let progress = min(abs(Double(translation)) / 300.0, 1.0)
        return max(0.25, 1.0 - (0.75 * progress))
    }

    public static func clampedIndex(_ index: Int, count: Int) -> Int {
        guard count > 0 else { return 0 }
        return min(max(0, index), count - 1)
    }

    public static func clampedPanOffset(
        _ rawOffset: CGSize,
        zoomScale: CGFloat,
        viewportSize: CGSize,
        fittedContentSize: CGSize? = nil
    ) -> CGSize {
        let scale = clampedZoomScale(zoomScale)
        guard scale > minZoomScale + zoomResetEpsilon,
              viewportSize.width > 0, viewportSize.height > 0,
              rawOffset.width.isFinite, rawOffset.height.isFinite else {
            return .zero
        }
        let content = fittedContentSize ?? viewportSize
        let maxX = max(0, (max(0, content.width) * scale - viewportSize.width) * 0.5)
        let maxY = max(0, (max(0, content.height) * scale - viewportSize.height) * 0.5)
        return CGSize(
            width: min(max(rawOffset.width, -maxX), maxX),
            height: min(max(rawOffset.height, -maxY), maxY)
        )
    }

    public static func aspectFitSize(imageSize: CGSize, in viewportSize: CGSize) -> CGSize {
        guard imageSize.width > 0, imageSize.height > 0,
              viewportSize.width > 0, viewportSize.height > 0 else {
            return viewportSize
        }
        let ratio = min(viewportSize.width / imageSize.width, viewportSize.height / imageSize.height)
        return CGSize(width: imageSize.width * ratio, height: imageSize.height * ratio)
    }
}

/// Pure, testable state machine for multi-image lightbox paging, zoom, pan, and vertical dismissal.
public struct ImageLightboxState: Sendable, Equatable {
    public private(set) var items: [LightboxMediaItem]
    public private(set) var currentIndex: Int
    public private(set) var zoomScale: CGFloat
    public private(set) var panOffset: CGSize
    public private(set) var dragDismissOffset: CGFloat
    public var isChromeVisible: Bool

    public init(items: [LightboxMediaItem], initialIndex: Int = 0, isChromeVisible: Bool = true) {
        self.items = items
        self.currentIndex = ImageLightboxPhysics.clampedIndex(initialIndex, count: items.count)
        self.zoomScale = ImageLightboxPhysics.minZoomScale
        self.panOffset = .zero
        self.dragDismissOffset = 0
        self.isChromeVisible = isChromeVisible
    }

    public var currentItem: LightboxMediaItem? { items.indices.contains(currentIndex) ? items[currentIndex] : nil }
    public var isZoomed: Bool { zoomScale > ImageLightboxPhysics.minZoomScale + ImageLightboxPhysics.zoomResetEpsilon }
    public var scrimOpacity: Double { ImageLightboxPhysics.scrimOpacity(forVerticalTranslation: dragDismissOffset) }
    public var pagingLabel: String? { items.count > 1 ? "\(currentIndex + 1) / \(items.count)" : nil }
    public var canStepPrevious: Bool { currentIndex > 0 }
    public var canStepNext: Bool { currentIndex + 1 < items.count }

    public mutating func selectIndex(_ index: Int) {
        let clamped = ImageLightboxPhysics.clampedIndex(index, count: items.count)
        guard clamped != currentIndex else { return }
        currentIndex = clamped
        resetZoom()
        dragDismissOffset = 0
    }

    public mutating func stepNext() { selectIndex(currentIndex + 1) }
    public mutating func stepPrevious() { selectIndex(currentIndex - 1) }

    public mutating func applyMagnification(
        _ magnification: CGFloat,
        baseScale: CGFloat,
        viewportSize: CGSize? = nil,
        fittedContentSize: CGSize? = nil
    ) {
        guard magnification.isFinite, baseScale.isFinite else { resetZoom(); return }
        let next = ImageLightboxPhysics.clampedZoomScale(baseScale * magnification)
        zoomScale = next
        if !isZoomed {
            panOffset = .zero
        } else if let viewportSize {
            panOffset = ImageLightboxPhysics.clampedPanOffset(
                panOffset, zoomScale: next, viewportSize: viewportSize, fittedContentSize: fittedContentSize
            )
        }
        dragDismissOffset = 0
    }

    public mutating func toggleDoubleTapZoom() {
        zoomScale = ImageLightboxPhysics.toggledDoubleTapScale(current: zoomScale)
        if !isZoomed { panOffset = .zero }
        dragDismissOffset = 0
    }

    public mutating func resetZoom() {
        zoomScale = ImageLightboxPhysics.minZoomScale
        panOffset = .zero
    }

    public mutating func updatePan(
        translation: CGSize,
        baseOffset: CGSize,
        viewportSize: CGSize,
        fittedContentSize: CGSize? = nil
    ) {
        guard isZoomed else { panOffset = .zero; return }
        let proposed = CGSize(width: baseOffset.width + translation.width, height: baseOffset.height + translation.height)
        panOffset = ImageLightboxPhysics.clampedPanOffset(
            proposed, zoomScale: zoomScale, viewportSize: viewportSize, fittedContentSize: fittedContentSize
        )
    }

    public mutating func updateVerticalDrag(_ rawTranslation: CGFloat) {
        guard !isZoomed else { dragDismissOffset = 0; return }
        dragDismissOffset = ImageLightboxPhysics.rubberBandTranslation(rawTranslation: rawTranslation)
    }

    @discardableResult
    public mutating func finishVerticalDrag(_ rawTranslation: CGFloat, predictedEnd: CGFloat = 0) -> Bool {
        let dismiss = ImageLightboxPhysics.shouldDismiss(
            verticalTranslation: rawTranslation, predictedEndTranslation: predictedEnd, zoomScale: zoomScale
        )
        if !dismiss { dragDismissOffset = 0 }
        return dismiss
    }

    public mutating func replaceItems(_ nextItems: [LightboxMediaItem]) {
        items = nextItems
        currentIndex = ImageLightboxPhysics.clampedIndex(currentIndex, count: nextItems.count)
        resetZoom()
        dragDismissOffset = 0
    }
}
