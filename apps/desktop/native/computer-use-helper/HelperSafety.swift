// Pure decisions behind the helper's privacy, screen-lock, blocked-app, capture, and safety
// signal serialization rules, so tests/HelperSafetyTests.swift can verify them without a
// window server or grants.

import ApplicationServices
import CoreGraphics
import Foundation

/// What the helper can say about the focused element when deciding private mode.
enum FocusedSecureField: Equatable {
  /// A confirmed secure text field has focus, in this window (`pid == 0` when confirmed secure
  /// but the owning pid could not be read).
  case secure(pid: Int, windowId: Int)
  /// Focus is readable and is not a secure field (or nothing has focus).
  case none
  /// Focus could not be read (Accessibility not effective, or the app did not answer). Does not
  /// falsely block live preview frames or stall non-private apps while secure event input is off.
  case unknown
}

/// Pure result of `HelperSafety.evaluatePrivateWatch(...)` for `PrivateModeWatch`.
struct PrivateWatchDecision: Equatable {
  let pid: Int
  let windowId: Int
  let redactRects: [RedactRect]
}

enum HelperSafety {
  static let privateModeEnvVar = "GOAT2_CUA_PRIVATE_MODE"
  /// Enabled by default (matching Rust `private_mode::parse_private_mode_flag`); disabled only
  /// when `GOAT2_CUA_PRIVATE_MODE` is explicitly `"0"`, `"false"`, `"off"`, or `"no"` (or via a
  /// per-request `override: false`).
  static func isPrivateModeEnabled(
    environment: [String: String] = ProcessInfo.processInfo.environment,
    override: Bool? = nil
  ) -> Bool {
    if let override { return override }
    switch environment[privateModeEnvVar]?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
    case "0", "false", "off", "no": return false
    default: return true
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
  /// CannotComplete when the focused app does not answer) yields `.unknown` so callers can
  /// distinguish unreadable AX focus from `.none` without falsely blocking live frames while
  /// OS secure event input (`kCGSSessionSecureInputPID`) is inactive.
  static func focusReadIsUnknown(_ error: AXError) -> Bool {
    error != .success && error != .noValue
  }

  /// Whether a capture of the target window must be refused due to a focused secure field.
  ///
  /// Only a confirmed secure field in `targetPid` (or a confirmed secure field whose owning pid
  /// could not be read, `pid <= 0`) refuses capture. An unreadable/unconfirmed AX focus
  /// (`.unknown`, while `kCGSSessionSecureInputPID` is inactive) never falsely blanks frames.
  static func isPrivate(_ focus: FocusedSecureField, targetPid: Int) -> Bool {
    switch focus {
    case .secure(let pid, _): return pid <= 0 || pid == targetPid
    case .none, .unknown: return false
    }
  }

  /// The window a focus answer pauses agents for. Returns nil while private mode is disabled
  /// (`disabled == true`). When enabled, only a secure field with a known positive pid pauses:
  /// an unreadable focus (`.unknown`) never falsely stalls agents on the machine.
  static func pausingWindow(
    _ focus: FocusedSecureField,
    disabled: Bool = privateModeDisabled
  ) -> (pid: Int, windowId: Int)? {
    if disabled { return nil }
    switch focus {
    case .secure(let pid, let windowId) where pid > 0: return (pid: pid, windowId: windowId)
    case .secure, .none, .unknown: return nil
    }
  }

  /// Pure decision for `PrivateModeWatch`: returns the active private target and redaction rects,
  /// or `nil` when private mode is disabled or no private/blocked target is active.
  static func evaluatePrivateWatch(
    privateModeEnabled: Bool,
    focus: FocusedSecureField,
    secureRect: RedactRect? = nil,
    frontmostPid: Int? = nil,
    frontmostBundleId: String? = nil,
    frontmostWindowId: Int? = nil,
    frontmostWindowTitle: String? = nil,
    frontmostWindowRect: RedactRect? = nil,
    allowedPids: Set<Int> = [],
    excludedBundleIds: Set<String> = []
  ) -> PrivateWatchDecision? {
    guard privateModeEnabled else { return nil }
    if let pid = frontmostPid, pid > 0, let windowId = frontmostWindowId {
      let blocked = isBlockedApp(bundleId: frontmostBundleId, extraBlocked: excludedBundleIds)
        || (!allowedPids.isEmpty && !allowedPids.contains(pid))
      if blocked || isPrivateBrowsingTitle(frontmostWindowTitle, bundleId: frontmostBundleId) {
        return PrivateWatchDecision(
          pid: pid,
          windowId: windowId,
          redactRects: frontmostWindowRect.map { [$0] } ?? [])
      }
    }
    if let secureTarget = pausingWindow(focus, disabled: false) {
      return PrivateWatchDecision(
        pid: secureTarget.pid,
        windowId: secureTarget.windowId,
        redactRects: secureRect.map { [$0] } ?? [])
    }
    return nil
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

  /// Match the picker caps. At most 512 rows of 256 UTF-16 units fit in one 1 MiB
  /// service reply even if JSON escapes every unit as six bytes.
  static func desktopWindows(granted: Bool, read: () -> [[String: Any]]) -> [[String: Any]] {
    guard granted else { return [] }
    var rows = [[String: Any]]()
    var counts = [Int: Int]()
    for window in read() {
      guard window[kCGWindowLayer as String] as? Int == 0,
        let pid = window[kCGWindowOwnerPID as String] as? Int, pid > 0,
        counts[pid, default: 0] < 32,
        let id = window[kCGWindowNumber as String] as? Int, id > 0,
        let title = window[kCGWindowName as String] as? String, !title.isEmpty
      else { continue }
      counts[pid, default: 0] += 1
      rows.append(["pid": pid, "windowId": id,
        "title": String(decoding: title.utf16.prefix(256), as: UTF16.self)])
      if rows.count == 512 { break }
    }
    return rows
  }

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
  /// matching window record has a present-but-malformed `kCGWindowIsOnscreen` value. On macOS,
  /// `CGWindowListCopyWindowInfo([.optionIncludingWindow], id)` omits `kCGWindowIsOnscreen` for
  /// ordered-out/offscreen windows, so an omitted key is treated as offscreen here and still
  /// cross-checked against `onScreen`. Returns `false` only when both queries succeeded, any
  /// present `kCGWindowIsOnscreen` value is `false`, and the window is absent from `onScreen`.
  static func overlayPanelVisible(
    windowId: CGWindowID,
    including: [[String: Any]]?,
    onScreen: [[String: Any]]?
  ) -> Bool? {
    guard windowId != kCGNullWindowID, let including, let onScreen else { return nil }
    if let record = including.first, record[kCGWindowIsOnscreen as String] != nil {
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

  /// macOS script-execution and automation hosts excluded from computer use so agents cannot
  /// bypass shell sandboxing via GUI script runners. Kept in sync with Rust
  /// `manifest::SCRIPT_RUNNER_BUNDLE_IDS`.
  static let scriptRunnerBundleIds: Set<String> = [
    "com.apple.automator",
    "com.apple.scripteditor2",
    "com.apple.shortcuts",
  ]

  static let scriptRunnerExcludedDetail = "script_runner_app_excluded"
  static let scriptRunnerExcludedMessage =
    "macOS script-execution and automation apps (Script Editor, Automator, Shortcuts) are excluded from computer use. Use sandboxed shell tools or request direct user action instead."

  static func isScriptRunnerApp(bundleId: String?) -> Bool {
    guard let raw = bundleId?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
      return false
    }
    return scriptRunnerBundleIds.contains(raw.lowercased())
  }

  static func excludedAppRefusalMessage(bundleId: String?, defaultMessage: String) -> String {
    isScriptRunnerApp(bundleId: bundleId) ? scriptRunnerExcludedMessage : defaultMessage
  }

  /// OS security/auth prompts, TCC/Screen Time surfaces, credential vaults, and macOS
  /// script-execution/automation hosts always denied regardless of user allowlists. Combined
  /// with `DisplayMaskPolicy.defaultExcludedBundleIds`, this stays in 3-way sync with Rust
  /// `manifest::EXCLUDED_BUNDLE_IDS` and `private_mode.rs`.
  static let alwaysBlockedBundleIds: Set<String> = [
    "com.apple.authkitui",
    "com.apple.authorizationhost",
    "com.apple.automator",
    "com.apple.coreauthd",
    "com.apple.coreauthentication",
    "com.apple.ctkahp",
    "com.apple.keychainaccess",
    "com.apple.localauthentication.uiagent",
    "com.apple.loginwindow",
    "com.apple.screensaver.engine",
    "com.apple.screentimeagent",
    "com.apple.screentimesettingsagent",
    "com.apple.screentimeviewservice",
    "com.apple.screentimewidgetapplication",
    "com.apple.scripteditor2",
    "com.apple.security.authorizationhost",
    "com.apple.securityagent",
    "com.apple.shortcuts",
    "com.apple.systempreferences",
    "com.apple.tccd",
    "com.apple.usernotificationcenter",
    "com.hicknhacksoftware.macpass",
    "microsoft.sechealthui",
  ]

  /// Vault and one-time-code vendors whose every bundle is blocked (helpers, browser bridges and
  /// new major versions get new ids). Kept in sync with Rust `manifest::PROTECTED_BUNDLE_PREFIXES`.
  static let protectedBundlePrefixes: [String] = [
    "com.1password.",
    "com.agilebits.onepassword",
    "com.bitwarden.",
    "com.dashlane.",
    "com.keepersecurity.",
    "com.lastpass.",
    "com.nordsec.nordpass",
    "com.sibersystems.roboform",
    "com.yubico.",
    "in.sinew.enpass",
    "me.proton.pass.",
    "org.keepassx.",
    "org.keepassxc.",
    "windows.immersivecontrolpanel",
  ]

  static func isBlockedApp(bundleId: String?, extraBlocked: Set<String> = []) -> Bool {
    guard let raw = bundleId?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
      return false
    }
    let normalized = raw.lowercased()
    if alwaysBlockedBundleIds.contains(normalized) { return true }
    if protectedBundlePrefixes.contains(where: { normalized.hasPrefix($0) }) { return true }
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

  /// Only the service-mode frames RPC can opt in. JSON numbers also bridge to Bool in Swift.
  static func isOwnerView(_ params: [String: Any]) -> Bool {
    guard let flag = params["ownerView"] as? NSNumber,
      CFGetTypeID(flag) == CFBooleanGetTypeID()
    else { return false }
    return flag.boolValue
  }

  /// Host identity and driver exclusions remain in force even when the viewer is the owner.
  static func frameAppBlocked(_ bundleId: String?, ownerView: Bool) -> Bool {
    if ownerView {
      let id = bundleId?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
      return id == "com.trycua.driver" || id == "si.goat.desktop" || id.hasPrefix("si.goat.desktop.")
        || id == "si.goat.goat2" || id.hasPrefix("si.goat.goat2.")
    }
    return isBlockedApp(bundleId: bundleId, extraBlocked: Set(DisplayMaskPolicy.defaultExcludedBundleIds))
  }

  static func postCaptureWindowRefusal(
    windowInfo: [String: Any]?,
    expectedPid: Int,
    expectedWindowId: Int? = nil,
    ownerBundleId: String? = nil,
    privateMode: Bool = !privateModeDisabled,
    sessionInfo: [String: Any]? = nil,
    ownerView: Bool = false,
    isOwnedByHost: (Int) -> Bool
  ) -> String? {
    if let sessionRefusal = frameSessionRefusal(sessionInfo: sessionInfo, ownerView: ownerView) {
      return sessionRefusal
    }
    if frameAppBlocked(ownerBundleId, ownerView: ownerView) {
      return "appNotApproved"
    }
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
    if !ownerView, privateMode,
      isPrivateBrowsingTitle(windowInfo[kCGWindowName as String] as? String, bundleId: ownerBundleId)
    {
      return "private"
    }
    return nil
  }

  /// Locked sessions always pause capture. Older hosts retain the secure-input refusal.
  static func frameSessionRefusal(sessionInfo: [String: Any]?, ownerView: Bool = false) -> String? {
    if isScreenLocked(sessionInfo) { return "paused" }
    if !ownerView, sessionSecureInputPid(sessionInfo) != nil { return "private" }
    return nil
  }

  /// The owner still needs the exact approved, non-host window and an unlocked session.
  static func frameWindowRefusal(
    ownerBundleId: String?,
    approvedApps: [String]?,
    isOwnedByHost: Bool,
    sessionInfo: [String: Any]?,
    focus: FocusedSecureField,
    targetPid: Int,
    windowTitle: String?,
    privateModeEnabled: Bool,
    ownerView: Bool = false
  ) -> String? {
    if isOwnedByHost || frameAppBlocked(ownerBundleId, ownerView: ownerView) {
      return "appNotApproved"
    }
    if !isApprovedApp(bundleId: ownerBundleId ?? "", approvedApps: approvedApps) {
      return "appNotApproved"
    }
    if let sessionRefusal = frameSessionRefusal(sessionInfo: sessionInfo, ownerView: ownerView) {
      return sessionRefusal
    }
    if ownerView { return nil }
    if isPrivate(focus, targetPid: targetPid) {
      return "private"
    }
    if privateModeEnabled,
      isPrivateBrowsingTitle(windowTitle, bundleId: ownerBundleId)
    {
      return "private"
    }
    return nil
  }

  /// Feature flags advertised in both service-mode (`main.swift`) and `--mcp`-mode
  /// (`McpRelay.swift`) hello greetings. Kept in one place so `--mcp` never drops required
  /// GOAT 2 features (`sessions`, `overlayAck`, and `framesPrivacy` alongside `frames`).
  static func helloFeatures(
    frameCaptureAvailable: Bool,
    nativeRecordingAvailable: Bool = false
  ) -> [String] {
    var list =
      (frameCaptureAvailable
        ? ["watch", "frames", "framesPrivacy", "framesOwnerView", "captureCheck"]
        : ["watch"])
      + ["sessions", "overlayAck"]
    if nativeRecordingAvailable {
      list.append("nativeRecording")
    }
    return list
  }

  /// Canonical hello greeting payload shared by service mode and `--mcp` mode.
  static func helloGreeting(
    protocolVersion: Int,
    pid: Int,
    bundleId: String,
    frameCaptureAvailable: Bool,
    version: String? = nil,
    accessibility: Bool? = nil,
    screenRecording: Bool? = nil,
    inputMonitoring: Bool? = nil,
    nativeRecordingAvailable: Bool = false,
    extraFeatures: [String] = []
  ) -> [String: Any] {
    var features = helloFeatures(
      frameCaptureAvailable: frameCaptureAvailable,
      nativeRecordingAvailable: nativeRecordingAvailable)
    for feat in extraFeatures where !features.contains(feat) {
      features.append(feat)
    }
    var payload: [String: Any] = [
      "type": "hello",
      "protocol": protocolVersion,
      "pid": pid,
      "bundleId": bundleId,
      "features": features,
    ]
    if let version {
      payload["version"] = version
    }
    if let accessibility {
      payload["accessibility"] = accessibility
    }
    if let screenRecording {
      payload["screenRecording"] = screenRecording
    }
    if let inputMonitoring {
      payload["inputMonitoring"] = inputMonitoring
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
  /// Kept in exact 3-way sync with Rust `manifest::EXCLUDED_BUNDLE_IDS` and
  /// `private_mode::DEFAULT_EXCLUDED_MASK_BUNDLES`.
  static let defaultExcludedBundleIds = Array(HelperSafety.alwaysBlockedBundleIds.union([
    "com.1password.1password",
    "com.1password.safari",
    "com.agilebits.onepassword7",
    "com.apple.passbook",
    "com.apple.passwords",
    "com.apple.wallet",
    "com.bitwarden.desktop",
    "com.dashlane.dashlane",
    "com.dashlane.dashlanephonefinal",
    "com.keepersecurity.passwordmanager",
    "com.lastpass.lastpass",
    "com.lastpass.lastpassmacdesktop",
    "com.nordsec.nordpass",
    "com.sibersystems.roboform",
    "com.sibersystems.roboformmac",
    "com.trycua.driver",
    "com.yubico.authenticator",
    "com.yubico.yubioath",
    "in.sinew.enpass-desktop",
    "me.proton.pass.catalyst",
    "me.proton.pass.electron",
    "org.keepassx.keepassxc",
    "org.keepassxc.keepassxc",
    "si.goat.desktop",
    "si.goat.desktop.computer-use",
    "si.goat.desktop.dev",
    "si.goat.desktop.dev.computer-use",
    "si.goat.desktop.nightly",
    "si.goat.desktop.nightly.computer-use",
    "si.goat.goat2",
    "si.goat.goat2.computer-use",
    "si.goat.goat2.dev",
    "si.goat.goat2.dev.computer-use",
    "si.goat.goat2.nightly",
    "si.goat.goat2.nightly.computer-use",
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

// MARK: - G-06 Live Window-Stack Safety (Public CoreGraphics Only, Zero Private SPI)

struct LiveWindowEntry: Equatable {
  let windowId: UInt32
  let pid: Int32
  let bundleId: String?
  let title: String?
  let titleReadable: Bool
  let bounds: CGRect
  let layer: Int
  let zOrder: Int
  let isOnScreen: Bool
  let alpha: Double
  let isHostOwned: Bool
}

struct RedactedPeerWindow: Equatable {
  let title: String
  let isExcludedOrPrivate: Bool
  let layer: Int
  let samePid: Bool

  func toDictionary() -> [String: Any] {
    [
      "title": title,
      "isExcludedOrPrivate": isExcludedOrPrivate,
      "layer": layer,
      "samePid": samePid,
    ]
  }
}

enum DesktopTargetSafetyVerdict: Equatable {
  case safe
  case unsafe(code: String, detail: String, redactedOccluder: RedactedPeerWindow?)
}

extension HelperSafety {
  static func isBrowserBundle(_ bundleId: String?) -> Bool {
    guard let lower = bundleId?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
      !lower.isEmpty
    else { return false }
    let prefixes = [
      "com.apple.safari", "com.google.chrome", "org.chromium.chromium", "com.brave.browser",
      "com.microsoft.edgemac", "org.mozilla.firefox", "company.thebrowser.browser",
      "app.zen-browser.zen", "com.vivaldi.vivaldi", "com.operasoftware.opera",
    ]
    return prefixes.contains { lower == $0 || lower.hasPrefix($0 + ".") }
  }

  /// Fail-closed live window-stack validation (`checkDesktopTargetSafe(liveWindows, points)`).
  /// Strictly redacts peer and excluded window titles/bundles in every returned verdict.
  static func checkDesktopTargetSafe(
    targetPid: Int32,
    targetWindowId: UInt32,
    targetBundleId: String?,
    liveWindows: [LiveWindowEntry],
    points: [CGPoint],
    overlayWindowIds: Set<UInt32> = [],
    privateModeEnabled: Bool = true,
    secureInputActive: Bool = false,
    checkOcclusion: Bool = true
  ) -> DesktopTargetSafetyVerdict {
    if secureInputActive {
      return .unsafe(code: "secure_input", detail: "secure_input_active", redactedOccluder: nil)
    }
    let excludedSet = Set(DisplayMaskPolicy.defaultExcludedBundleIds)
    if isBlockedApp(bundleId: targetBundleId, extraBlocked: excludedSet) {
      let detail = isScriptRunnerApp(bundleId: targetBundleId)
        ? scriptRunnerExcludedDetail : "target_app_excluded"
      return .unsafe(code: "app_excluded", detail: detail, redactedOccluder: nil)
    }
    guard !liveWindows.isEmpty else {
      return .unsafe(
        code: "window_stack_unverified", detail: "live_window_stack_empty", redactedOccluder: nil)
    }
    for pt in points where !pt.x.isFinite || !pt.y.isFinite {
      return .unsafe(
        code: "window_stack_unverified", detail: "non_finite_screen_point", redactedOccluder: nil)
    }
    guard let targetIdx = liveWindows.firstIndex(where: {
      $0.windowId == targetWindowId && $0.pid == targetPid && $0.isOnScreen
    }) else {
      return .unsafe(code: "target_missing", detail: "window_not_on_screen", redactedOccluder: nil)
    }
    let targetWin = liveWindows[targetIdx]
    let redact: (LiveWindowEntry) -> RedactedPeerWindow = { win in
      let exclOrPriv =
        win.isHostOwned
        || isBlockedApp(bundleId: win.bundleId, extraBlocked: excludedSet)
        || (privateModeEnabled && isPrivateBrowsingTitle(win.title, bundleId: win.bundleId))
      return RedactedPeerWindow(
        title: "[REDACTED]",
        isExcludedOrPrivate: exclOrPriv,
        layer: win.layer,
        samePid: win.pid == targetPid)
    }
    if targetWin.isHostOwned || isBlockedApp(bundleId: targetWin.bundleId, extraBlocked: excludedSet) {
      let detail = isScriptRunnerApp(bundleId: targetWin.bundleId)
        ? scriptRunnerExcludedDetail : "target_window_excluded"
      return .unsafe(
        code: "app_excluded", detail: detail, redactedOccluder: redact(targetWin))
    }
    if privateModeEnabled && isPrivateBrowsingTitle(targetWin.title, bundleId: targetWin.bundleId) {
      return .unsafe(
        code: "private_surface", detail: "target_private_browsing", redactedOccluder: redact(targetWin))
    }
    if privateModeEnabled && !targetWin.titleReadable && isBrowserBundle(targetWin.bundleId) {
      return .unsafe(
        code: "window_stack_unverified", detail: "browser_title_unreadable", redactedOccluder: nil)
    }

    let frontWindows = liveWindows.enumerated().compactMap { idx, win -> LiveWindowEntry? in
      guard win.windowId != targetWin.windowId,
        win.isOnScreen,
        win.layer >= 0,
        win.alpha.isFinite && win.alpha > 0.01,
        !overlayWindowIds.contains(win.windowId),
        win.bounds.width.isFinite && win.bounds.height.isFinite
          && win.bounds.width > 0 && win.bounds.height > 0
      else { return nil }
      if win.zOrder < targetWin.zOrder || (win.zOrder == targetWin.zOrder && idx < targetIdx) {
        return win
      }
      return nil
    }

    for front in frontWindows {
      let excluded = front.isHostOwned || isBlockedApp(bundleId: front.bundleId, extraBlocked: excludedSet)
      if excluded && front.layer > 0 && !front.isHostOwned {
        return .unsafe(
          code: "app_excluded", detail: "security_prompt_overlay", redactedOccluder: redact(front))
      }
    }

    guard checkOcclusion else { return .safe }

    let checkPoints: [CGPoint] =
      points.isEmpty
      ? [CGPoint(x: targetWin.bounds.midX, y: targetWin.bounds.midY)]
      : points
    for pt in checkPoints {
      for front in frontWindows {
        let contains =
          pt.x >= front.bounds.minX && pt.x <= front.bounds.maxX
          && pt.y >= front.bounds.minY && pt.y <= front.bounds.maxY
        guard contains else { continue }
        let summary = redact(front)
        if front.isHostOwned || isBlockedApp(bundleId: front.bundleId, extraBlocked: excludedSet) {
          return .unsafe(
            code: "app_excluded", detail: "point_occluded_by_excluded_window",
            redactedOccluder: summary)
        }
        if privateModeEnabled && isPrivateBrowsingTitle(front.title, bundleId: front.bundleId) {
          return .unsafe(
            code: "private_surface", detail: "point_occluded_by_private_window",
            redactedOccluder: summary)
        }
        if privateModeEnabled && !front.titleReadable && isBrowserBundle(front.bundleId) {
          return .unsafe(
            code: "window_stack_unverified", detail: "point_occluded_by_unverified_browser",
            redactedOccluder: summary)
        }
        return .unsafe(
          code: "window_occluded", detail: "point_occluded_by_peer_window",
          redactedOccluder: summary)
      }
    }
    return .safe
  }
}
