import CoreGraphics

/// Arithmetic between points, pixels and cells. A view that is not laid out yet can have a scale of 0 or a size that is no number, and
/// a shared terminal can be far smaller than this screen.
enum TerminalPixelGeometry {
    /// The side of the largest Metal texture that every supported device can draw.
    static let largestSide: UInt32 = 16_384

    static func isUsable(scale: CGFloat) -> Bool { scale.isFinite && scale > 0 }

    /// Whole pixels, at least one.
    static func pixels(_ points: CGFloat, scale: CGFloat) -> UInt32 {
        min(largestSide, max(1, UInt32(saturating: points * scale)))
    }

    /// `pixels` without the cells past the `shared` ones, at least one pixel.
    static func trimmed(_ pixels: UInt32, cells: Int, shared: Int, cellPixels: UInt32) -> UInt32 {
        guard cells > shared else { return pixels }
        let (extra, isTooLarge) = UInt64(clamping: cells - max(0, shared)).multipliedReportingOverflow(by: UInt64(cellPixels))
        guard !isTooLarge, extra < UInt64(pixels) else { return 1 }
        return pixels - UInt32(extra)
    }

    /// The grid to expect before the surface can say it.
    static func estimatedGrid(size: CGSize, fontSize: CGFloat) -> (cols: Int, rows: Int) {
        func count(_ length: CGFloat, cell: CGFloat) -> Int { Int(saturating: length / (cell.isFinite ? max(cell, 1) : 1)) }
        return (
            cols: max(20, min(400, count(size.width, cell: fontSize * 0.62))),
            rows: max(5, min(200, count(max(0, size.height), cell: fontSize * 1.35)))
        )
    }

    /// Whole steps in a drag of `points`, and the points that are left for the next one.
    static func scrollSteps(points: CGFloat, step: CGFloat) -> (steps: Int, rest: CGFloat) {
        guard points.isFinite, step.isFinite, step > 0 else { return (0, 0) }
        let steps = Int(saturating: points / step)
        return (steps, points - CGFloat(steps) * step)
    }
}
