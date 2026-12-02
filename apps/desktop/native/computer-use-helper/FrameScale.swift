// Pure display-scale and capture-dimension math for live window frames.
// Queries CoreGraphics directly so it is safe to call from background queues (no AppKit/NSScreen).

import CoreGraphics
import Foundation

enum FrameScale {
  private static func normalizedScale(_ scale: Double) -> Double {
    scale.isFinite && scale >= 1.0 ? scale : 1.0
  }

  /// Picks the backing scale factor of the display with the largest intersection area with
  /// `windowFrame` (or containing its center when intersection area is zero), falling back to 1.0.
  static func backingScaleFactor(
    for windowFrame: CGRect,
    displays: [(bounds: CGRect, scale: Double)]
  ) -> Double {
    guard !displays.isEmpty,
      windowFrame.origin.x.isFinite, windowFrame.origin.y.isFinite,
      windowFrame.size.width.isFinite, windowFrame.size.height.isFinite
    else { return 1.0 }

    var bestArea: Double = 0
    var bestScale: Double?
    for display in displays {
      let intersection = windowFrame.intersection(display.bounds)
      guard !intersection.isNull, !intersection.isEmpty else { continue }
      let area = Double(intersection.width * intersection.height)
      if area > bestArea {
        bestArea = area
        bestScale = normalizedScale(display.scale)
      }
    }
    if let bestScale { return bestScale }

    let center = CGPoint(x: windowFrame.midX, y: windowFrame.midY)
    for display in displays {
      if display.bounds.contains(center) {
        return normalizedScale(display.scale)
      }
    }
    return 1.0
  }

  /// Computes integer pixel capture dimensions for `windowFrame` at `scaleFactor`, clamped to
  /// `maxWidth` while preserving aspect ratio.
  static func captureDimensions(
    windowFrame: CGRect,
    maxWidth: Int,
    scaleFactor: Double
  ) -> (width: Int, height: Int) {
    let safeMaxWidth = max(1, maxWidth)
    guard windowFrame.size.width.isFinite, windowFrame.size.height.isFinite,
      windowFrame.size.width > 0, windowFrame.size.height > 0
    else { return (width: 1, height: 1) }

    let effectiveScale = normalizedScale(scaleFactor)
    let scaledWidth = (Double(windowFrame.width) * effectiveScale).rounded()
    let clampedWidth = min(Double(safeMaxWidth), max(1.0, scaledWidth))
    let width = max(1, min(safeMaxWidth, Int(clampedWidth)))
    let height = max(1, Int((Double(width) * Double(windowFrame.height) / max(Double(windowFrame.width), 1.0)).rounded()))
    return (width: width, height: height)
  }

  /// Thread-safe CoreGraphics backing scale lookup for the display hosting `windowFrame`.
  static func displayBackingScale(for windowFrame: CGRect) -> Double {
    let maxDisplays: UInt32 = 16
    var displayIds = [CGDirectDisplayID](repeating: 0, count: Int(maxDisplays))
    var count: UInt32 = 0
    let status = CGGetDisplaysWithRect(windowFrame, maxDisplays, &displayIds, &count)
    if status != .success || count == 0 {
      count = 0
      let fallbackStatus = CGGetActiveDisplayList(maxDisplays, &displayIds, &count)
      guard fallbackStatus == .success, count > 0 else { return 1.0 }
    }
    var displays: [(bounds: CGRect, scale: Double)] = []
    displays.reserveCapacity(Int(count))
    for i in 0..<Int(count) {
      let displayId = displayIds[i]
      let bounds = CGDisplayBounds(displayId)
      let scale: Double
      if let mode = CGDisplayCopyDisplayMode(displayId), mode.width > 0 {
        scale = Double(mode.pixelWidth) / Double(mode.width)
      } else {
        scale = 1.0
      }
      displays.append((bounds: bounds, scale: scale))
    }
    return backingScaleFactor(for: windowFrame, displays: displays)
  }
}
