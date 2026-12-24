// The live window behind WindowPlacement: found by its exact window id among the app's own windows.

import ApplicationServices
import CoreGraphics
import Foundation

/// What is left of the time one helper call may take, over all its Accessibility requests. The host waits
/// longer than this: when it stops waiting, every thread loses the shared helper connection.
final class PlacementBudget {
  static let totalMs = 2_500
  private let end: DispatchTime
  init(milliseconds: Int = totalMs) { end = .now() + .milliseconds(milliseconds) }

  /// nil when it is used up.
  var nextTimeoutMs: Int? {
    let now = DispatchTime.now().uptimeNanoseconds
    guard end.uptimeNanoseconds > now else { return nil }
    let left = Int((end.uptimeNanoseconds - now) / 1_000_000)
    return left > 0 ? min(left, AXWatchdog.defaultTimeoutMs) : nil
  }
}

struct AXPlaceableWindow: PlaceableWindow {
  private static let fullScreenAttribute = "AXFullScreen"
  private let element: AXUIElement
  private let budget: PlacementBudget

  /// .gone only when the window server no longer has this window. An app that does not answer, or a window
  /// that cannot be told apart from another one, is .unconfirmed.
  static func find(pid: Int32, windowID: UInt32, budget: PlacementBudget) -> Result<
    AXPlaceableWindow, WindowPlacementError
  > {
    guard let raw = CGWindowListCopyWindowInfo(.optionAll, kCGNullWindowID) as? [[String: Any]] else {
      return .failure(.unconfirmed)
    }
    let known = raw.contains {
      ($0[kCGWindowNumber as String] as? NSNumber)?.uint32Value == windowID
        && ($0[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == pid
    }
    guard known else { return .failure(.gone) }
    guard
      let windows = read(AXUIElementCreateApplication(pid), kAXWindowsAttribute, budget)
        as? [AXUIElement]
    else { return .failure(.unconfirmed) }
    let records = WindowAXWindowMatch.parseRecords(raw)
    let match = windows.first { window in
      guard let frame = Self.frame(of: window, budget) else { return false }
      let snapshot = PublicAXWindowSnapshot(
        pid: pid, frame: frame, title: read(window, kAXTitleAttribute, budget) as? String)
      return WindowAXWindowMatch.matchWindowID(axWindow: snapshot, cgWindows: records) == windowID
    }
    guard let match else { return .failure(.unconfirmed) }
    return .success(AXPlaceableWindow(element: match, budget: budget))
  }

  var frame: CGRect? { Self.frame(of: element, budget) }
  var isFullScreen: Bool { flag(Self.fullScreenAttribute) }
  var isMinimized: Bool { flag(kAXMinimizedAttribute) }
  var isMovable: Bool { settable(kAXPositionAttribute) && settable(kAXSizeAttribute) }

  func setOrigin(_ origin: CGPoint) -> Bool {
    var origin = origin
    return write(kAXPositionAttribute, AXValueCreate(.cgPoint, &origin))
  }

  func setSize(_ size: CGSize) -> Bool {
    var size = size
    return write(kAXSizeAttribute, AXValueCreate(.cgSize, &size))
  }

  private func write(_ name: String, _ value: AXValue?) -> Bool {
    guard let value, let limit = budget.nextTimeoutMs else { return false }
    return AXIPC.set(element, name, value, timeoutMs: limit) == .success
  }

  private func settable(_ name: String) -> Bool {
    guard let limit = budget.nextTimeoutMs else { return false }
    return AXIPC.isSettable(element, name, timeoutMs: limit)
  }

  private func flag(_ name: String) -> Bool {
    (Self.read(element, name, budget) as? NSNumber)?.boolValue == true
  }

  private static func read(_ element: AXUIElement, _ name: String, _ budget: PlacementBudget)
    -> CFTypeRef?
  {
    guard let limit = budget.nextTimeoutMs else { return nil }
    var value: CFTypeRef?
    return AXIPC.copy(element, name, &value, timeoutMs: limit) == .success ? value : nil
  }

  private static func frame(of element: AXUIElement, _ budget: PlacementBudget) -> CGRect? {
    guard let position = read(element, kAXPositionAttribute, budget),
      let extent = read(element, kAXSizeAttribute, budget),
      CFGetTypeID(position) == AXValueGetTypeID(), CFGetTypeID(extent) == AXValueGetTypeID()
    else { return nil }
    var origin = CGPoint.zero
    var size = CGSize.zero
    guard AXValueGetValue(unsafeBitCast(position, to: AXValue.self), .cgPoint, &origin),
      AXValueGetValue(unsafeBitCast(extent, to: AXValue.self), .cgSize, &size)
    else { return nil }
    let rect = CGRect(origin: origin, size: size)
    return WindowAXWindowMatch.isValidFrame(rect) ? rect : nil
  }
}

/// windowFrame and placeWindow: only for an app the host approved, never GOAT itself.
func stageWindow(_ params: [String: Any], method: String) throws -> [String: Any] {
  func refuse(_ error: WindowPlacementError) -> HelperError {
    HelperError(code: error.rawValue, message: "\(method) did not change the window.")
  }
  if let pid = params["pid"] as? Int, let pid32 = Int32(exactly: pid), pid32 > 1,
    kill(pid32, 0) != 0, errno == ESRCH
  {
    throw refuse(.gone)
  }
  let (_, pid) = try admittedAXTarget(params, method: method)
  guard let windowID = (params["windowId"] as? NSNumber)?.uint32Value, windowID > 0 else {
    throw HelperError(code: "bad_request", message: "\(method) needs windowId.")
  }
  let found = AXPlaceableWindow.find(pid: pid, windowID: windowID, budget: PlacementBudget())
  let result: Result<CGRect, WindowPlacementError>
  switch found {
  case .failure(let error): result = .failure(error)
  case .success(let window):
    if method == "placeWindow" {
      guard let target = WindowPlacement.parse(params["frame"]) else {
        throw HelperError(code: "bad_request", message: "placeWindow needs a frame.")
      }
      result = WindowPlacement.place(window, at: target)
    } else {
      result = WindowPlacement.frame(of: window)
    }
  }
  switch result {
  case .success(let frame): return WindowPlacement.answer(frame)
  case .failure(let error): throw refuse(error)
  }
}
