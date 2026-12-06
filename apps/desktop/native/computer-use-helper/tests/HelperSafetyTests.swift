// Pure checks of HelperSafety.swift, compiled and run by
// scripts/test-computer-use-helper.sh on macOS.

import ApplicationServices
import CoreGraphics
import Foundation

@main
struct HelperSafetyTests {
  static func main() {
    var failures = 0
    func check(_ name: String, _ ok: Bool) {
      print((ok ? "ok   " : "FAIL ") + name)
      if !ok { failures += 1 }
    }

    check(
      "private mode is disabled by default (opt-in via env or watch override)",
      !HelperSafety.isPrivateModeEnabled(environment: [:]) && HelperSafety.privateModeDisabled)

    check("a focus read refused for a missing or stale grant is unknown", HelperSafety.focusReadIsUnknown(.apiDisabled))
    check("a focus read the app could not complete is unknown", HelperSafety.focusReadIsUnknown(.cannotComplete))
    check("nothing focused is a readable answer", !HelperSafety.focusReadIsUnknown(.noValue))
    check("a successful focus read is a readable answer", !HelperSafety.focusReadIsUnknown(.success))

    check("an unknown focus keeps every window private", HelperSafety.isPrivate(.unknown, targetPid: 7))
    check("a secure field in the target app is private", HelperSafety.isPrivate(.secure(pid: 7, windowId: 3), targetPid: 7))
    check("a secure field in another app leaves the target capturable", !HelperSafety.isPrivate(.secure(pid: 8, windowId: 3), targetPid: 7))
    check("no secure field leaves the target capturable", !HelperSafety.isPrivate(.none, targetPid: 7))

    check(
      "pausingWindow returns nil for a focused secure field while private mode is disabled",
      HelperSafety.pausingWindow(.secure(pid: 7, windowId: 3), disabled: true) == nil)
    check(
      "an unreadable focus pauses no agent even when private mode is enabled",
      HelperSafety.pausingWindow(.unknown, disabled: false) == nil)
    check(
      "nothing focused pauses no agent even when private mode is enabled",
      HelperSafety.pausingWindow(.none, disabled: false) == nil)
    check(
      "a focused secure field pauses agents for its own window when private mode is enabled",
      HelperSafety.pausingWindow(.secure(pid: 7, windowId: 3), disabled: false).map { $0.pid == 7 && $0.windowId == 3 } == true)

    check("a listed window set is not refused", HelperSafety.shareableContentRefusal(contentPresent: true, errorCode: nil) == nil)
    check("a Screen Recording refusal says so, not that the window closed",
      HelperSafety.shareableContentRefusal(contentPresent: false, errorCode: -3801) == "screenRecordingNotGranted")
    check("any other lookup failure is a capture failure, not a closed window",
      HelperSafety.shareableContentRefusal(contentPresent: false, errorCode: -3805) == "captureFailed")
    check("a lookup failure without an error is a capture failure",
      HelperSafety.shareableContentRefusal(contentPresent: false, errorCode: nil) == "captureFailed")

    check("a window marked on screen is on screen", HelperSafety.isOnScreen([kCGWindowIsOnscreen as String: true]))
    check("a minimized or other-Space window (no on-screen key) is not on screen", !HelperSafety.isOnScreen([:]))
    check("a window marked off screen is not on screen", !HelperSafety.isOnScreen([kCGWindowIsOnscreen as String: false]))
    check("missing window record is unknown", HelperSafety.windowVisibility(nil) == nil)
    check("missing on-screen key is unknown", HelperSafety.windowVisibility([:]) == nil)
    check("explicit false is off screen", HelperSafety.windowVisibility([kCGWindowIsOnscreen as String: false]) == false)
    check("explicit true is on screen", HelperSafety.windowVisibility([kCGWindowIsOnscreen as String: true]) == true)
    check("malformed on-screen value is unknown", HelperSafety.windowVisibility([kCGWindowIsOnscreen as String: "false"]) == nil)
    check("numeric on-screen value is unknown", HelperSafety.windowVisibility([kCGWindowIsOnscreen as String: 0]) == nil)

    check("overlayPanelVisible fails closed on null windowId", HelperSafety.overlayPanelVisible(windowId: kCGNullWindowID, including: [], onScreen: []) == nil)
    check("overlayPanelVisible fails closed when including query fails", HelperSafety.overlayPanelVisible(windowId: 7, including: nil, onScreen: []) == nil)
    check("overlayPanelVisible fails closed when onScreen query fails", HelperSafety.overlayPanelVisible(windowId: 7, including: [], onScreen: nil) == nil)
    check("overlayPanelVisible fails closed when record omits kCGWindowIsOnscreen", HelperSafety.overlayPanelVisible(windowId: 7, including: [[kCGWindowNumber as String: 7]], onScreen: []) == nil)
    check("overlayPanelVisible reports visible when record says true", HelperSafety.overlayPanelVisible(windowId: 7, including: [[kCGWindowIsOnscreen as String: true]], onScreen: []) == true)
    check("overlayPanelVisible reports visible when present in onScreen list", HelperSafety.overlayPanelVisible(windowId: 7, including: [], onScreen: [[kCGWindowNumber as String: 7]]) == true)
    check("overlayPanelVisible confirms hidden when ordered out and absent from onScreen", HelperSafety.overlayPanelVisible(windowId: 7, including: [], onScreen: [[kCGWindowNumber as String: 9]]) == false)
    check("overlayPanelVisible confirms hidden when record says false and absent from onScreen", HelperSafety.overlayPanelVisible(windowId: 7, including: [[kCGWindowIsOnscreen as String: false]], onScreen: [[kCGWindowNumber as String: 9]]) == false)

    check(
      "post-capture check refuses a missing window as windowGone",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: nil, expectedPid: 42, expectedWindowId: 9, isOwnedByHost: { _ in false })
        == "windowGone")
    check(
      "post-capture check refuses a missing owner pid as windowGone",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [kCGWindowNumber as String: 9], expectedPid: 42, expectedWindowId: 9,
        isOwnedByHost: { _ in false }) == "windowGone")
    check(
      "post-capture check refuses a mismatched window number as windowGone",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [kCGWindowNumber as String: 10, kCGWindowOwnerPID as String: 42],
        expectedPid: 42, expectedWindowId: 9, isOwnedByHost: { _ in false }) == "windowGone")
    check(
      "post-capture check refuses a changed owner pid as windowGone",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [kCGWindowNumber as String: 9, kCGWindowOwnerPID as String: 99],
        expectedPid: 42, expectedWindowId: 9, isOwnedByHost: { _ in false }) == "windowGone")
    check(
      "post-capture check refuses a host-owned window as appNotApproved",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [kCGWindowNumber as String: 9, kCGWindowOwnerPID as String: 42],
        expectedPid: 42, expectedWindowId: 9, isOwnedByHost: { $0 == 42 }) == "appNotApproved")
    check(
      "post-capture check accepts a matching non-host window",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [kCGWindowNumber as String: 9, kCGWindowOwnerPID as String: 42],
        expectedPid: 42, expectedWindowId: 9, isOwnedByHost: { _ in false }) == nil)

    check("missing session dict has no secure input pid", HelperSafety.sessionSecureInputPid(nil) == nil)
    check("empty session dict has no secure input pid", HelperSafety.sessionSecureInputPid([:]) == nil)
    check(
      "zero secure input pid means secure event input is inactive",
      HelperSafety.sessionSecureInputPid([HelperSafety.sessionSecureInputPidKey: 0]) == nil)
    check(
      "negative secure input pid is ignored",
      HelperSafety.sessionSecureInputPid([HelperSafety.sessionSecureInputPidKey: -1]) == nil)
    check(
      "positive Int secure input pid is reported",
      HelperSafety.sessionSecureInputPid([HelperSafety.sessionSecureInputPidKey: 77]) == 77)
    check(
      "positive NSNumber secure input pid is reported",
      HelperSafety.sessionSecureInputPid([HelperSafety.sessionSecureInputPidKey: NSNumber(value: 88)]) == 88)

    // Screen lock detection.
    check("nil session dict is not screen locked", !HelperSafety.isScreenLocked(nil))
    check("empty session dict is not screen locked", !HelperSafety.isScreenLocked([:]))
    check(
      "Bool true marks screen locked",
      HelperSafety.isScreenLocked([HelperSafety.sessionScreenLockedKey: true]))
    check(
      "Bool false marks screen unlocked",
      !HelperSafety.isScreenLocked([HelperSafety.sessionScreenLockedKey: false]))
    check(
      "NSNumber(1) marks screen locked",
      HelperSafety.isScreenLocked([HelperSafety.sessionScreenLockedKey: NSNumber(value: 1)]))
    check(
      "NSNumber(0) marks screen unlocked",
      !HelperSafety.isScreenLocked([HelperSafety.sessionScreenLockedKey: NSNumber(value: 0)]))

    // Blocked / sensitive OS prompts and extra blocked apps.
    check("SecurityAgent is always blocked", HelperSafety.isBlockedApp(bundleId: "com.apple.SecurityAgent"))
    check("Keychain Access is always blocked", HelperSafety.isBlockedApp(bundleId: "com.apple.keychainaccess"))
    check("LocalAuthentication UIAgent is always blocked", HelperSafety.isBlockedApp(bundleId: "com.apple.LocalAuthentication.UIAgent"))
    check("ordinary app is not blocked by default", !HelperSafety.isBlockedApp(bundleId: "com.apple.Safari"))
    check(
      "extra blocked app list matches case-insensitively",
      HelperSafety.isBlockedApp(bundleId: "com.example.Vault", extraBlocked: ["com.example.vault"]))
    check("nil or empty bundleId is not blocked", !HelperSafety.isBlockedApp(bundleId: nil) && !HelperSafety.isBlockedApp(bundleId: "  "))

    // Safety signal serialization.
    let signal = HelperSafety.safetySignal(
      type: "screenLocked", active: true, pid: -4, windowId: 12, reason: "session_locked")
    let target = signal["target"] as? [String: Int]
    check(
      "safetySignal serializes structured fields and clamps negative target ids",
      (signal["type"] as? String) == "screenLocked"
        && (signal["active"] as? Bool) == true
        && target?["pid"] == 0
        && target?["windowId"] == 12
        && (signal["reason"] as? String) == "session_locked"
        && JSONSerialization.isValidJSONObject(signal))

    check(
      "AXSecureTextField role marks secure field even without subrole",
      HelperSafety.isSecureTextField(role: "AXSecureTextField", subrole: nil))
    check(
      "AXSecureTextField subrole marks secure field",
      HelperSafety.isSecureTextField(role: "AXTextField", subrole: "AXSecureTextField"))
    check(
      "plain AXTextField without secure subrole is not secure",
      !HelperSafety.isSecureTextField(role: "AXTextField", subrole: "AXSearchField"))
    check(
      "nil role and subrole are not secure",
      !HelperSafety.isSecureTextField(role: nil, subrole: nil))

    check("private mode defaults off when unset", !HelperSafety.isPrivateModeEnabled(environment: [:]))
    for value in ["0", "FALSE", " off ", "No", "", "other"] {
      check("private mode stays off for: \(value)", !HelperSafety.isPrivateModeEnabled(environment: [HelperSafety.privateModeEnvVar: value]))
    }
    for value in ["1", "TRUE", " on ", "yes"] {
      check("private mode opt-in enabled: \(value)", HelperSafety.isPrivateModeEnabled(environment: [HelperSafety.privateModeEnvVar: value]))
    }
    check("override wins", !HelperSafety.isPrivateModeEnabled(environment: [HelperSafety.privateModeEnvVar: "1"], override: false) && HelperSafety.isPrivateModeEnabled(environment: [:], override: true))
    for title in ["Site — Private Browsing", "Site - Private Browsing", "Site (Incognito)", "Site - Incognito", "Site - InPrivate", "Site [InPrivate]", "Site — Private", "[Private Browsing]"] {
      check("private title \(title)", HelperSafety.isPrivateBrowsingTitle(title))
    }
    for title in ["Private Notes.txt", "Incognito Design Doc", "Private Browsing Guide"] {
      check("ordinary title \(title)", !HelperSafety.isPrivateBrowsingTitle(title))
    }
    let rect = RedactRect(x: -2, y: 1, width: 5, height: 4)
    let clipped = RedactRect(x: 0, y: 1, width: 3, height: 2)
    check("rectangle clamped", rect.clamped(maxWidth: 10, maxHeight: 3) == clipped)
    check("empty and out of bounds", RedactRect(x: 1, y: 1, width: 0, height: 1).isEmpty && rect.clamped(maxWidth: 0, maxHeight: 3) == nil)
    check("rectangle dictionary", clipped.toDictionary() == ["x": 0, "y": 1, "width": 3, "height": 2])
    let policy = DisplayMaskPolicy(allowedPids: [3, 1, 3, 0], excludedBundleIds: [" COM.Example.Vault ", "com.example.vault"], redactRects: [rect], privateModeEnabled: true)
    check("mask excludes bundles and unallowed pids", policy.shouldMask(pid: 3, bundleId: "com.example.vault") && policy.shouldMask(pid: 2, bundleId: nil) && policy.shouldMask(pid: 3, bundleId: "com.apple.SecurityAgent") && !policy.shouldMask(pid: 3, bundleId: nil))
    let entries = policy.driverEnvironmentEntries()
    check("driver policy sorted unique", entries.contains(["name": "CUA_DRIVER_ALLOWED_PIDS", "value": "1,3"]) && entries.contains(["name": "CUA_DRIVER_EXCLUDED_BUNDLES", "value": "com.example.vault"]))
    check("default exclusions include passwords and GOAT", DisplayMaskPolicy.defaultExcludedBundleIds.contains("com.apple.passwords") && DisplayMaskPolicy.defaultExcludedBundleIds.contains("si.goat.goat2"))
    let privateSignal = HelperSafety.safetySignal(type: "privateMode", active: true, redactRects: [clipped])
    check("redact rectangles included only when present", (privateSignal["redactRects"] as? [[String: Int]]) == [clipped.toDictionary()] && signal["redactRects"] == nil)

    // Case-insensitive app approval matching host normalized app_key.
    check("approved apps nil allows any bundle", HelperSafety.isApprovedApp(bundleId: "com.apple.Notes", approvedApps: nil))
    check("approved apps matches mixed-case bundle id", HelperSafety.isApprovedApp(bundleId: "com.apple.Notes", approvedApps: ["com.apple.notes"]))
    check("approved apps rejects unapproved bundle id", !HelperSafety.isApprovedApp(bundleId: "com.apple.Safari", approvedApps: ["com.apple.notes"]))
    check("approved apps rejects empty bundle id", !HelperSafety.isApprovedApp(bundleId: "  ", approvedApps: ["com.apple.notes"]))

    // Post-capture live window title privacy check.
    check(
      "post-capture check refuses private browsing title when privateMode is enabled",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [
          kCGWindowNumber as String: 9,
          kCGWindowOwnerPID as String: 42,
          kCGWindowName as String: "Bank — Private Browsing",
        ],
        expectedPid: 42, expectedWindowId: 9, ownerBundleId: "com.apple.Safari", privateMode: true,
        isOwnedByHost: { _ in false }) == "private")
    check(
      "post-capture check allows non-private title when privateMode is enabled",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [
          kCGWindowNumber as String: 9,
          kCGWindowOwnerPID as String: 42,
          kCGWindowName as String: "Docs",
        ],
        expectedPid: 42, expectedWindowId: 9, ownerBundleId: "com.apple.Safari", privateMode: true,
        isOwnedByHost: { _ in false }) == nil)

    // Shared hello greeting features (service mode + --mcp mode must both satisfy GOAT 2's host check).
    let withFrames = HelperSafety.helloGreeting(
      protocolVersion: 1, pid: 123, bundleId: "si.goat.goat2.nightly.computer-use",
      frameCaptureAvailable: true, version: "0.73.1-goat.2")
    let withFramesFeatures = withFrames["features"] as? [String] ?? []
    check(
      "hello greeting with frames advertises sessions, overlayAck, and framesPrivacy",
      (withFrames["type"] as? String) == "hello"
        && (withFrames["protocol"] as? Int) == 1
        && (withFrames["pid"] as? Int) == 123
        && (withFrames["bundleId"] as? String) == "si.goat.goat2.nightly.computer-use"
        && (withFrames["version"] as? String) == "0.73.1-goat.2"
        && withFramesFeatures.contains("sessions")
        && withFramesFeatures.contains("overlayAck")
        && withFramesFeatures.contains("frames")
        && withFramesFeatures.contains("framesPrivacy"))
    let withoutFrames = HelperSafety.helloGreeting(
      protocolVersion: 1, pid: 456, bundleId: "si.goat.goat2.computer-use",
      frameCaptureAvailable: false)
    let withoutFramesFeatures = withoutFrames["features"] as? [String] ?? []
    check(
      "hello greeting without frames still advertises sessions and overlayAck",
      withoutFramesFeatures.contains("watch")
        && withoutFramesFeatures.contains("sessions")
        && withoutFramesFeatures.contains("overlayAck")
        && !withoutFramesFeatures.contains("frames")
        && withoutFrames["version"] == nil)

    exit(failures == 0 ? 0 : 1)
  }
}
