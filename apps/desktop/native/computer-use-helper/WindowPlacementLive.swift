// The live window behind WindowPlacement: found by its exact window id among the app's own windows.

import ApplicationServices
import CoreGraphics
import Foundation

struct AXPlaceableWindow: PlaceableWindow {
  private static let fullScreenAttribute = "AXFullScreen"
  private let element: AXUIElement

  /// nil when no window of `pid` is certainly `windowID`.
  init?(pid: Int32, windowID: UInt32) {
    var list: CFTypeRef?
    guard
      AXIPC.copy(AXUIElementCreateApplication(pid), kAXWindowsAttribute, &list) == .success,
      let windows = list as? [AXUIElement]
    else { return nil }
    let raw = CGWindowListCopyWindowInfo(.optionAll, kCGNullWindowID) as? [[String: Any]]
    let records = WindowAXWindowMatch.parseRecords(raw)
    let match = windows.first { window in
      guard let frame = Self.frame(of: window) else { return false }
      var title: CFTypeRef?
      let named = AXIPC.copy(window, kAXTitleAttribute, &title) == .success
      let snapshot = PublicAXWindowSnapshot(
        pid: pid, frame: frame, title: named ? title as? String : nil)
      return WindowAXWindowMatch.matchWindowID(axWindow: snapshot, cgWindows: records) == windowID
    }
    guard let match else { return nil }
    element = match
  }

  var frame: CGRect? { Self.frame(of: element) }
  var isFullScreen: Bool { flag(Self.fullScreenAttribute) }
  var isMinimized: Bool { flag(kAXMinimizedAttribute) }
  var isMovable: Bool {
    AXIPC.isSettable(element, kAXPositionAttribute) && AXIPC.isSettable(element, kAXSizeAttribute)
  }

  func setOrigin(_ origin: CGPoint) -> Bool {
    var origin = origin
    guard let value = AXValueCreate(.cgPoint, &origin) else { return false }
    return AXIPC.set(element, kAXPositionAttribute, value) == .success
  }

  func setSize(_ size: CGSize) -> Bool {
    var size = size
    guard let value = AXValueCreate(.cgSize, &size) else { return false }
    return AXIPC.set(element, kAXSizeAttribute, value) == .success
  }

  private func flag(_ name: String) -> Bool {
    var value: CFTypeRef?
    return AXIPC.copy(element, name, &value) == .success && (value as? NSNumber)?.boolValue == true
  }

  private static func frame(of element: AXUIElement) -> CGRect? {
    var position: CFTypeRef?
    var extent: CFTypeRef?
    guard AXIPC.copy(element, kAXPositionAttribute, &position) == .success,
      AXIPC.copy(element, kAXSizeAttribute, &extent) == .success,
      let position, let extent,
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
  let (_, pid) = try admittedAXTarget(params, method: method)
  guard let windowID = (params["windowId"] as? NSNumber)?.uint32Value, windowID > 0 else {
    throw HelperError(code: "bad_request", message: "\(method) needs windowId.")
  }
  let window = AXPlaceableWindow(pid: pid, windowID: windowID)
  let result: Result<CGRect, WindowPlacementError>
  if method == "placeWindow" {
    guard let target = WindowPlacement.parse(params["frame"]) else {
      throw HelperError(code: "bad_request", message: "placeWindow needs a frame.")
    }
    result = WindowPlacement.place(window, at: target)
  } else {
    result = WindowPlacement.frame(of: window)
  }
  switch result {
  case .success(let frame): return WindowPlacement.answer(frame)
  case .failure(let error):
    throw HelperError(code: error.rawValue, message: "\(method) did not change the window.")
  }
}
