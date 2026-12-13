// Strictly public macOS display layout guard:
// 1. Stage Manager detection via public CFPreferencesCopyAppValue("GloballyEnabled", "com.apple.WindowManager").
// 2. Logical display width < 1280pt guard via public CGGetActiveDisplayList + CGDisplayBounds.

import CoreFoundation
import CoreGraphics
import Foundation

struct DisplayBoundsInfo: Equatable {
  let displayID: UInt32
  let bounds: CGRect
  let isMain: Bool
}

struct DisplayLayoutGuardReport: Equatable {
  let stageManagerEnabled: Bool
  let displayWidthPt: Int
  let displayHeightPt: Int
  let belowMinWidth1280: Bool
  let status: String
  let reasons: [String]

  func toDictionary() -> [String: Any] {
    [
      "stageManagerEnabled": stageManagerEnabled,
      "displayWidthPt": displayWidthPt,
      "displayHeightPt": displayHeightPt,
      "belowMinWidth1280": belowMinWidth1280,
      "status": status,
      "reasons": reasons,
    ]
  }
}

enum DisplayLayoutGuard {
  static let minRecommendedWidthPt: CGFloat = 1280.0
  static let windowManagerDomain = "com.apple.WindowManager"
  static let stageManagerKey = "GloballyEnabled"

  /// Reads Stage Manager status using strictly public CoreFoundation preferences API.
  static func readStageManagerEnabled() -> Bool {
    guard
      let value = CFPreferencesCopyAppValue(
        stageManagerKey as CFString,
        windowManagerDomain as CFString)
    else { return false }
    if let boolVal = value as? Bool { return boolVal }
    if let numVal = value as? NSNumber { return numVal.boolValue }
    return false
  }

  /// Lists active displays and their logical point bounds using strictly public CoreGraphics APIs.
  static func activeDisplays() -> [DisplayBoundsInfo] {
    var count: UInt32 = 0
    guard CGGetActiveDisplayList(0, nil, &count) == .success, count > 0 else { return [] }
    let capped = min(Int(count), 32)
    var ids = [CGDirectDisplayID](repeating: 0, count: capped)
    var actual: UInt32 = 0
    guard CGGetActiveDisplayList(UInt32(capped), &ids, &actual) == .success else { return [] }
    let mainID = CGMainDisplayID()
    return ids.prefix(Int(actual)).compactMap { id in
      let rect = CGDisplayBounds(id)
      guard rect.width.isFinite, rect.height.isFinite, rect.width > 0, rect.height > 0 else {
        return nil
      }
      return DisplayBoundsInfo(displayID: id, bounds: rect, isMain: id == mainID)
    }
  }

  /// Selects the display containing `windowFrame` (by largest intersection area), falling back to
  /// the main display, then the first active display.
  static func displayForWindow(
    windowFrame: CGRect?,
    displays: [DisplayBoundsInfo]
  ) -> DisplayBoundsInfo? {
    guard !displays.isEmpty else { return nil }
    if let frame = windowFrame, frame.width > 0, frame.height > 0 {
      var best: DisplayBoundsInfo?
      var bestArea: CGFloat = 0
      for display in displays {
        let overlap = display.bounds.intersection(frame)
        if !overlap.isNull && !overlap.isEmpty {
          let area = overlap.width * overlap.height
          if area > bestArea {
            bestArea = area
            best = display
          }
        }
      }
      if let best { return best }
    }
    return displays.first(where: { $0.isMain }) ?? displays.first
  }

  /// Evaluates Stage Manager and `<1280pt` logical display width guards.
  static func evaluate(
    stageManagerEnabled: Bool,
    displays: [DisplayBoundsInfo],
    windowFrame: CGRect? = nil,
    strict: Bool = false
  ) -> DisplayLayoutGuardReport {
    let target = displayForWindow(windowFrame: windowFrame, displays: displays)
    let widthPt = Int((target?.bounds.width ?? 0).rounded(.down))
    let heightPt = Int((target?.bounds.height ?? 0).rounded(.down))
    let belowMin = target != nil && (target?.bounds.width ?? 0) < minRecommendedWidthPt

    var reasons: [String] = []
    if stageManagerEnabled { reasons.append("stage_manager_active") }
    if belowMin { reasons.append("display_width_below_1280pt") }

    let status: String
    if reasons.isEmpty {
      status = "ok"
    } else if strict {
      status = "blocked"
    } else {
      status = "warn"
    }

    return DisplayLayoutGuardReport(
      stageManagerEnabled: stageManagerEnabled,
      displayWidthPt: widthPt,
      displayHeightPt: heightPt,
      belowMinWidth1280: belowMin,
      status: status,
      reasons: reasons)
  }

  static func liveReport(windowFrame: CGRect? = nil, strict: Bool = false)
    -> DisplayLayoutGuardReport
  {
    evaluate(
      stageManagerEnabled: readStageManagerEnabled(),
      displays: activeDisplays(),
      windowFrame: windowFrame,
      strict: strict)
  }
}
