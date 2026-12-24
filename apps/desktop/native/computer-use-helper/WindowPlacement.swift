// Reads and sets the frame of one exact window of an approved app, for the desktop stage: GOAT beside the app
// an agent is using. Public Accessibility attributes only. The host decides when; agents cannot reach this.

import ApplicationServices
import CoreGraphics
import Foundation

enum WindowPlacementError: String, Error {
  case gone = "window_gone"
  case fullScreen = "window_fullscreen"
  case minimized = "window_minimized"
  case fixed = "window_not_movable"
  /// Not known: the app did not answer in time. The window may have moved; the host reads it again.
  case unconfirmed = "internal"
}

/// The parts of a window a placement needs. Tests stand in for a real one.
protocol PlaceableWindow {
  var frame: CGRect? { get }
  var isFullScreen: Bool { get }
  var isMinimized: Bool { get }
  var isMovable: Bool { get }
  func setOrigin(_ origin: CGPoint) -> Bool
  func setSize(_ size: CGSize) -> Bool
}

enum WindowPlacement {
  static func frame(of window: PlaceableWindow) -> Result<CGRect, WindowPlacementError> {
    guard let frame = window.frame else { return .failure(.unconfirmed) }
    if window.isFullScreen { return .failure(.fullScreen) }
    if window.isMinimized { return .failure(.minimized) }
    return .success(frame)
  }

  /// Answers where the window really is afterwards: an app may round or limit its size.
  static func place(_ window: PlaceableWindow, at target: CGRect) -> Result<CGRect, WindowPlacementError> {
    let before: CGRect
    switch frame(of: window) {
    case .success(let frame): before = frame
    case .failure(let error): return .failure(error)
    }
    guard window.isMovable else { return .failure(.fixed) }
    // Size first, so a large window fits where it goes; size again, because macOS limits it to the display
    // the window was on.
    let moved = window.setSize(target.size) && window.setOrigin(target.origin) && window.setSize(target.size)
    guard moved else {
      _ = window.setSize(before.size)
      _ = window.setOrigin(before.origin)
      return .failure(.unconfirmed)
    }
    guard let after = window.frame else { return .failure(.unconfirmed) }
    return .success(after)
  }

  /// A frame from the host: finite numbers and a real size.
  static func parse(_ value: Any?) -> CGRect? {
    guard let sides = value as? [String: Any] else { return nil }
    func side(_ name: String) -> Double? { (sides[name] as? NSNumber)?.doubleValue }
    guard let x = side("x"), let y = side("y"), let w = side("w"), let h = side("h"),
      [x, y, w, h].allSatisfy({ $0.isFinite && abs($0) <= 100_000 }), w >= 1, h >= 1
    else { return nil }
    return CGRect(x: x, y: y, width: w, height: h)
  }

  static func answer(_ frame: CGRect) -> [String: Any] {
    [
      "frame": [
        "x": Double(frame.minX), "y": Double(frame.minY),
        "w": Double(frame.width), "h": Double(frame.height),
      ]
    ]
  }
}
