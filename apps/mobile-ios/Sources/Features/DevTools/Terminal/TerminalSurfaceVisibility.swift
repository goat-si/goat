import Foundation

/// Whether a terminal's Metal surface can be seen. A surface off the window (a covered route, a
/// closed tab), hidden, or in a backgrounded app is occluded: Ghostty stops rendering it and the
/// view skips draws until it shows again.
struct TerminalSurfaceVisibility: Equatable {
  var inWindow = false
  var hidden = false
  var appInBackground = false

  var visible: Bool { inWindow && !hidden && !appInBackground }
}

/// Reports each change of visibility once, so the view calls Ghostty only on a real transition.
struct TerminalSurfaceVisibilityTracker {
  private(set) var state = TerminalSurfaceVisibility()
  private var reported: Bool?

  /// Applies a change and returns the new visibility when Ghostty must hear it, else nil.
  mutating func apply(_ change: (inout TerminalSurfaceVisibility) -> Void) -> Bool? {
    change(&state)
    let visible = state.visible
    guard visible != reported else { return nil }
    reported = visible
    return visible
  }

  /// A new surface has heard nothing yet, so it always gets the current visibility.
  mutating func surfaceCreated() -> Bool {
    reported = state.visible
    return state.visible
  }
}
