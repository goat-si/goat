// Strictly public-API matching between an AXWindow element (pid, position, size, title) and
// CGWindowListCopyWindowInfo(.optionAll) window records using deterministic bijective 1:1
// geometry + optional title tie-breaking (fails closed on any tie or missing geometry).

import CoreGraphics
import Foundation

struct PublicCGWindowRecord: Equatable {
  let windowID: UInt32
  let ownerPID: Int32
  let layer: Int
  let bounds: CGRect
  let title: String?
  let isOnScreen: Bool
}

struct PublicAXWindowSnapshot: Equatable {
  let pid: Int32
  let frame: CGRect
  let title: String?
}

enum WindowAXWindowMatch {
  /// Maximum per-edge coordinate difference (in Quartz points) tolerated for Retina rounding.
  static let defaultTolerancePt: CGFloat = 2.0

  static func isValidFrame(_ rect: CGRect) -> Bool {
    rect.origin.x.isFinite && rect.origin.y.isFinite
      && rect.size.width.isFinite && rect.size.height.isFinite
      && rect.size.width > 0 && rect.size.height > 0
  }

  /// Parses `CGWindowListCopyWindowInfo` dictionaries into typed records.
  static func parseRecords(_ rawList: [[String: Any]]?) -> [PublicCGWindowRecord] {
    guard let rawList else { return [] }
    return rawList.compactMap { entry in
      guard let number = (entry[kCGWindowNumber as String] as? NSNumber)?.uint32Value, number != 0,
        let owner = (entry[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value, owner > 0,
        let layer = (entry[kCGWindowLayer as String] as? NSNumber)?.intValue,
        let boundsDict = entry[kCGWindowBounds as String] as? NSDictionary,
        let bounds = CGRect(dictionaryRepresentation: boundsDict),
        isValidFrame(bounds)
      else { return nil }
      let title = (entry[kCGWindowName as String] as? String)?
        .trimmingCharacters(in: .whitespacesAndNewlines)
      let isOnScreen = (entry[kCGWindowIsOnscreen as String] as? NSNumber)?.boolValue == true
      return PublicCGWindowRecord(
        windowID: number,
        ownerPID: owner,
        layer: layer,
        bounds: bounds,
        title: title?.isEmpty == true ? nil : title,
        isOnScreen: isOnScreen)
    }
  }

  /// Matches one AXWindow snapshot against public CGWindow records for the same PID.
  ///
  /// Rules (fail-closed):
  /// 1. Only layer-0 windows belonging to `axWindow.pid` with valid finite bounds are considered.
  /// 2. Geometry must match within `tolerancePt` on x, y, width, and height (supports negative
  ///    multi-display coordinates).
  /// 3. If exactly one CG window matches by geometry, it is returned (when both titles are
  ///    non-empty and differ, still rejects mismatching title).
  /// 4. If multiple CG windows share identical geometry (stacked/tabbed), an exact non-empty
  ///    title match disambiguates ONLY when exactly one candidate matches; otherwise returns nil.
  static func matchWindowID(
    axWindow: PublicAXWindowSnapshot,
    cgWindows: [PublicCGWindowRecord],
    tolerancePt: CGFloat = defaultTolerancePt
  ) -> UInt32? {
    guard axWindow.pid > 0, isValidFrame(axWindow.frame) else { return nil }
    let candidates = cgWindows.filter { record in
      record.ownerPID == axWindow.pid && record.layer == 0
        && boundsMatch(axWindow.frame, record.bounds, tolerance: tolerancePt)
    }
    guard !candidates.isEmpty else { return nil }
    let axTitle = axWindow.title?.trimmingCharacters(in: .whitespacesAndNewlines)
    let normalizedAxTitle = (axTitle?.isEmpty == false) ? axTitle : nil

    if candidates.count == 1, let only = candidates.first {
      if let axT = normalizedAxTitle, let cgT = only.title, axT != cgT {
        return nil
      }
      return only.windowID
    }

    // Multiple geometry matches: require unique non-empty title match.
    if let axT = normalizedAxTitle {
      let titled = candidates.filter { $0.title == axT }
      if titled.count == 1 { return titled[0].windowID }
    }
    return nil
  }

  /// Bijective 1:1 matching across all AXWindows of a process.
  /// Any CG window claimed by >= 2 AXWindows (or any AXWindow with ambiguous CG matches) resolves
  /// to nil so callers never misattribute one window to another.
  static func matchAll(
    axWindows: [PublicAXWindowSnapshot],
    cgWindows: [PublicCGWindowRecord],
    tolerancePt: CGFloat = defaultTolerancePt
  ) -> [UInt32?] {
    let raw = axWindows.map { matchWindowID(axWindow: $0, cgWindows: cgWindows, tolerancePt: tolerancePt) }
    var counts: [UInt32: Int] = [:]
    for id in raw {
      if let id { counts[id, default: 0] += 1 }
    }
    return raw.map { id in
      guard let id, counts[id] == 1 else { return nil }
      return id
    }
  }

  private static func boundsMatch(_ a: CGRect, _ b: CGRect, tolerance: CGFloat) -> Bool {
    abs(a.origin.x - b.origin.x) <= tolerance
      && abs(a.origin.y - b.origin.y) <= tolerance
      && abs(a.size.width - b.size.width) <= tolerance
      && abs(a.size.height - b.size.height) <= tolerance
  }
}
