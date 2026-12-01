// Pure decisions behind the helper's privacy, screen-lock, blocked-app, capture, and safety
// signal serialization rules, so tests/HelperSafetyTests.swift can verify them without a
// window server or grants.

import ApplicationServices
import CoreGraphics
import Foundation

/// What the helper can say about the focused element when deciding private mode.
enum FocusedSecureField: Equatable {
  /// A secure text field has focus, in this window.
  case secure(pid: Int, windowId: Int)
  /// Focus is readable and is not a secure field (or nothing has focus).
  case none
  /// Focus could not be read (Accessibility not effective, or the app did not answer), so a
  /// secure field may have focus unseen. Private mode treats this as private for frame captures.
  case unknown
}

enum HelperSafety {
  /// Private mode is disabled for GOAT 2 frame/focus gating so unreadable focused elements
  /// never falsely blank live preview frames or stall active agents. Screen-lock detection
  /// (`isScreenLocked`), always-blocked OS security prompts (`alwaysBlockedBundleIds`,
  /// `isBlockedApp`), and structured safety signals (`safetySignal`) remain fully active.
  static let privateModeDisabled = true

  /// Reading the system-wide focused element: kAXErrorNoValue means nothing has focus, which is
  /// a readable answer. Any other error (APIDisabled when the grant is missing or stale,
  /// CannotComplete when the focused app does not answer) leaves the question open, and private
  /// mode must fail closed on it: a missed password field would stream its window.
  static func focusReadIsUnknown(_ error: AXError) -> Bool {
    error != .success && error != .noValue
  }

  /// Whether a capture of the target window must be refused as private.
  static func isPrivate(_ focus: FocusedSecureField, targetPid: Int) -> Bool {
    switch focus {
    case .secure(let pid, _): return pid == targetPid
    case .none: return false
    case .unknown: return true
    }
  }

  /// The window a focus answer pauses agents for. Returns nil while private mode is disabled
  /// (`privateModeDisabled == true`). When enabled, only a secure field known to have focus
  /// pauses: an unreadable focus only keeps windows out of frames (`isPrivate`) so it never
  /// falsely stalls every agent on the machine.
  static func pausingWindow(
    _ focus: FocusedSecureField,
    disabled: Bool = privateModeDisabled
  ) -> (pid: Int, windowId: Int)? {
    if disabled { return nil }
    switch focus {
    case .secure(let pid, let windowId): return (pid: pid, windowId: windowId)
    case .none, .unknown: return nil
    }
  }

  /// The frame refusal for a shareable-content lookup. A nil list is never "the window closed":
  /// the error says why it failed (SCStreamError.userDeclined, -3801, is the Screen Recording
  /// refusal even when CGPreflightScreenCaptureAccess reported a grant).
  static func shareableContentRefusal(contentPresent: Bool, errorCode: Int?) -> String? {
    if contentPresent { return nil }
    return errorCode == screenCaptureUserDeclined ? "screenRecordingNotGranted" : "captureFailed"
  }

  /// SCStreamError.Code.userDeclined.
  static let screenCaptureUserDeclined = -3801

  /// The window server lists kCGWindowIsOnscreen only for windows on screen now; a minimized
  /// window or one on another Space has no such key. The overlay draws only over those.
  static func isOnScreen(_ info: [String: Any]) -> Bool {
    info[kCGWindowIsOnscreen as String] as? Bool == true
  }

  static let sessionSecureInputPidKey = "kCGSSessionSecureInputPID"
  static let sessionScreenLockedKey = "CGSSessionScreenIsLocked"

  static func sessionSecureInputPid(_ sessionInfo: [String: Any]?) -> Int? {
    guard let sessionInfo,
      let pid = (sessionInfo[sessionSecureInputPidKey] as? Int)
        ?? (sessionInfo[sessionSecureInputPidKey] as? NSNumber)?.intValue,
      pid > 0
    else { return nil }
    return pid
  }

  /// True when the active macOS console session reports the screen is locked.
  static func isScreenLocked(_ sessionInfo: [String: Any]?) -> Bool {
    guard let sessionInfo else { return false }
    if let locked = sessionInfo[sessionScreenLockedKey] as? Bool { return locked }
    if let number = sessionInfo[sessionScreenLockedKey] as? NSNumber { return number.boolValue }
    return false
  }

  static func isSecureTextField(role: String?, subrole: String?) -> Bool {
    role == "AXSecureTextField" || subrole == (kAXSecureTextFieldSubrole as String)
  }

  /// OS security/authentication prompts and credential vaults that are always denied to computer
  /// use regardless of user allowlists.
  static let alwaysBlockedBundleIds: Set<String> = [
    "com.apple.securityagent",
    "com.apple.localauthentication.uiagent",
    "com.apple.coreauthentication",
    "com.apple.authorizationhost",
    "com.apple.authkitui",
    "com.apple.keychainaccess",
    "com.apple.loginwindow",
    "com.apple.screensaver.engine",
  ]

  static func isBlockedApp(bundleId: String?, extraBlocked: Set<String> = []) -> Bool {
    guard let raw = bundleId?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
      return false
    }
    let normalized = raw.lowercased()
    if alwaysBlockedBundleIds.contains(normalized) { return true }
    return extraBlocked.contains { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == normalized }
  }

  /// Builds a structured, secret-free safety signal payload for watch event emission.
  static func safetySignal(
    type: String,
    active: Bool,
    pid: Int = 0,
    windowId: Int = 0,
    reason: String? = nil
  ) -> [String: Any] {
    var payload: [String: Any] = [
      "type": type,
      "active": active,
      "target": ["pid": max(0, pid), "windowId": max(0, windowId)],
    ]
    if let reason, !reason.isEmpty {
      payload["reason"] = reason
    }
    return payload
  }

  static func postCaptureWindowRefusal(
    windowInfo: [String: Any]?,
    expectedPid: Int,
    expectedWindowId: Int? = nil,
    isOwnedByHost: (Int) -> Bool
  ) -> String? {
    guard let windowInfo else { return "windowGone" }
    if let expectedWindowId,
      let listedId = (windowInfo[kCGWindowNumber as String] as? Int)
        ?? (windowInfo[kCGWindowNumber as String] as? NSNumber)?.intValue,
      listedId != expectedWindowId
    {
      return "windowGone"
    }
    guard
      let ownerPid = (windowInfo[kCGWindowOwnerPID as String] as? Int)
        ?? (windowInfo[kCGWindowOwnerPID as String] as? NSNumber)?.intValue
    else { return "windowGone" }
    if isOwnedByHost(ownerPid) { return "appNotApproved" }
    guard ownerPid == expectedPid else { return "windowGone" }
    return nil
  }
}
