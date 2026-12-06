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
  static let privateModeEnvVar = "GOAT2_CUA_PRIVATE_MODE"
  /// Opt-in at the helper layer (default off, matching GOAT 1 #1695) so unreadable AX focus
  /// (`.unknown`) never falsely blanks live preview frames or stalls non-private apps unless
  /// explicitly enabled via `GOAT2_CUA_PRIVATE_MODE=1` or per-watch `privateMode: true`.
  static func isPrivateModeEnabled(environment: [String: String] = ProcessInfo.processInfo.environment, override: Bool? = nil) -> Bool {
    if let override { return override }
    switch environment[privateModeEnvVar]?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
    case "1", "true", "on", "yes": return true
    default: return false
    }
  }
  static var privateModeDisabled: Bool { !isPrivateModeEnabled() }

  static func isPrivateBrowsingTitle(_ title: String?, bundleId: String? = nil) -> Bool {
    guard let title else { return false }
    let value = title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    let standalone = ["private browsing", "incognito", "inprivate", "private", "[private browsing]"]
    if standalone.contains(value) { return true }
    return [" — private browsing", " - private browsing", " (incognito)", " - incognito", " - inprivate", " [inprivate]", " — private", " [private browsing]"].contains { value.hasSuffix($0) }
  }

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
    windowVisibility(info) == true
  }

  /// A missing record, missing key, or malformed value cannot confirm visibility.
  static func windowVisibility(_ info: [String: Any]?) -> Bool? {
    guard let info, let value = info[kCGWindowIsOnscreen as String] else { return nil }
    guard let number = value as? NSNumber,
      CFGetTypeID(number) == CFBooleanGetTypeID()
    else { return nil }
    return number.boolValue
  }

  /// Fail-closed overlay visibility check combining `.optionIncludingWindow` and
  /// `.optionOnScreenOnly` WindowServer snapshots.
  ///
  /// Returns `nil` (unknown -> caller treats as visible) when either snapshot query failed or a
  /// matching window record has a missing/malformed `kCGWindowIsOnscreen` value. Returns `false`
  /// only when both queries succeeded, any matching record explicitly reports `false`, and the
  /// window is absent from the on-screen window list.
  static func overlayPanelVisible(
    windowId: CGWindowID,
    including: [[String: Any]]?,
    onScreen: [[String: Any]]?
  ) -> Bool? {
    guard windowId != kCGNullWindowID, let including, let onScreen else { return nil }
    if let record = including.first {
      guard let visible = windowVisibility(record) else { return nil }
      if visible { return true }
    }
    let target = Int64(windowId)
    if onScreen.contains(where: {
      ($0[kCGWindowNumber as String] as? NSNumber)?.int64Value == target
    }) {
      return true
    }
    return false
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
    reason: String? = nil,
    redactRects: [RedactRect] = []
  ) -> [String: Any] {
    var payload: [String: Any] = [
      "type": type,
      "active": active,
      "target": ["pid": max(0, pid), "windowId": max(0, windowId)],
    ]
    if let reason, !reason.isEmpty {
      payload["reason"] = reason
    }
    if !redactRects.isEmpty { payload["redactRects"] = redactRects.map { $0.toDictionary() } }
    return payload
  }

  /// Case-insensitive bundle-id allow check matching the host's normalized `app_key`.
  static func isApprovedApp(bundleId: String, approvedApps: [String]?) -> Bool {
    guard let approvedApps else { return true }
    let normalized = bundleId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    guard !normalized.isEmpty else { return false }
    return approvedApps.contains {
      $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == normalized
    }
  }

  static func postCaptureWindowRefusal(
    windowInfo: [String: Any]?,
    expectedPid: Int,
    expectedWindowId: Int? = nil,
    ownerBundleId: String? = nil,
    privateMode: Bool = !privateModeDisabled,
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
    if privateMode,
      isPrivateBrowsingTitle(windowInfo[kCGWindowName as String] as? String, bundleId: ownerBundleId)
    {
      return "private"
    }
    return nil
  }

  /// Feature flags advertised in both service-mode (`main.swift`) and `--mcp`-mode
  /// (`McpRelay.swift`) hello greetings. Kept in one place so `--mcp` never drops required
  /// GOAT 2 features (`sessions`, `overlayAck`, and `framesPrivacy` alongside `frames`).
  static func helloFeatures(frameCaptureAvailable: Bool) -> [String] {
    (frameCaptureAvailable
      ? ["watch", "frames", "framesPrivacy", "captureCheck"]
      : ["watch"])
      + ["sessions", "overlayAck"]
  }

  /// Canonical hello greeting payload shared by service mode and `--mcp` mode.
  static func helloGreeting(
    protocolVersion: Int,
    pid: Int,
    bundleId: String,
    frameCaptureAvailable: Bool,
    version: String? = nil
  ) -> [String: Any] {
    var payload: [String: Any] = [
      "type": "hello",
      "protocol": protocolVersion,
      "pid": pid,
      "bundleId": bundleId,
      "features": helloFeatures(frameCaptureAvailable: frameCaptureAvailable),
    ]
    if let version {
      payload["version"] = version
    }
    return payload
  }
}

struct RedactRect: Equatable {
  var x: Int
  var y: Int
  var width: Int
  var height: Int
  var isEmpty: Bool { width <= 0 || height <= 0 }
  func clamped(maxWidth: Int, maxHeight: Int) -> RedactRect? {
    guard !isEmpty, maxWidth > 0, maxHeight > 0 else { return nil }
    let right = x.addingReportingOverflow(width)
    let bottom = y.addingReportingOverflow(height)
    let left = max(0, x), top = max(0, y)
    let r = min(maxWidth, right.overflow ? Int.max : right.partialValue)
    let b = min(maxHeight, bottom.overflow ? Int.max : bottom.partialValue)
    guard r > left, b > top else { return nil }
    return RedactRect(x: left, y: top, width: r - left, height: b - top)
  }
  func toDictionary() -> [String: Int] { ["x": x, "y": y, "width": width, "height": height] }
}

struct DisplayMaskPolicy: Equatable {
  var allowedPids: [Int]
  var excludedBundleIds: [String]
  var redactRects: [RedactRect]
  var privateModeEnabled: Bool
  static let defaultExcludedBundleIds = Array(HelperSafety.alwaysBlockedBundleIds.union([
    "com.apple.passwords", "com.1password.1password", "com.agilebits.onepassword7",
    "com.bitwarden.desktop", "org.keepassxc.keepassxc", "si.goat.goat2",
    "si.goat.goat2.dev", "si.goat.goat2.nightly",
  ])).sorted()
  func shouldMask(pid: Int, bundleId: String?) -> Bool {
    HelperSafety.isBlockedApp(bundleId: bundleId, extraBlocked: Set(excludedBundleIds))
      || (!allowedPids.isEmpty && !allowedPids.contains(pid))
  }
  func driverEnvironmentEntries() -> [[String: String]] {
    let pids = Set(allowedPids.filter { $0 > 0 }).sorted().map(String.init).joined(separator: ",")
    let bundles = Set(excludedBundleIds.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }.filter { !$0.isEmpty && !$0.contains(",") }).sorted().joined(separator: ",")
    var result: [[String: String]] = []
    if !pids.isEmpty { result.append(["name": "CUA_DRIVER_ALLOWED_PIDS", "value": pids]) }
    result.append(["name": "CUA_DRIVER_EXCLUDED_BUNDLES", "value": bundles])
    return result
  }
}
