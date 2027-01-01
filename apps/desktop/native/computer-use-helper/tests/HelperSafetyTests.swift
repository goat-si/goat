// discipline-allow: test-bloat-ratio Pure checks of HelperSafety.swift, whose production lines live in the parent directory.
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
      "private mode is enabled by default matching Rust private_mode.rs (disabled only on 0/false/off/no)",
      HelperSafety.isPrivateModeEnabled(environment: [:])
        && !HelperSafety.isPrivateModeEnabled(environment: [HelperSafety.privateModeEnvVar: "0"]))

    check("a focus read refused for a missing or stale grant is unknown", HelperSafety.focusReadIsUnknown(.apiDisabled))
    check("a focus read the app could not complete is unknown", HelperSafety.focusReadIsUnknown(.cannotComplete))
    check("nothing focused is a readable answer", !HelperSafety.focusReadIsUnknown(.noValue))
    check("a successful focus read is a readable answer", !HelperSafety.focusReadIsUnknown(.success))

    check("an unknown/unreadable focus does not falsely block frames", !HelperSafety.isPrivate(.unknown, targetPid: 7))
    check("a confirmed secure field with unreadable owner pid still fails closed", HelperSafety.isPrivate(.secure(pid: 0, windowId: 0), targetPid: 7))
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
    check(
      "a secure field with unreadable owner pid (0) does not emit a bogus pid-0 pause target",
      HelperSafety.pausingWindow(.secure(pid: 0, windowId: 0), disabled: false) == nil)

    // PrivateModeWatch pure decision checks (DF-703).
    let sampleRect = RedactRect(x: 10, y: 20, width: 100, height: 30)
    let winRect = RedactRect(x: 0, y: 0, width: 800, height: 600)
    check(
      "PrivateModeWatch ignores .unknown focus on normal app so live sessions never false-pause",
      HelperSafety.evaluatePrivateWatch(
        privateModeEnabled: true, focus: .unknown,
        frontmostPid: 50, frontmostBundleId: "com.apple.Notes",
        frontmostWindowId: 11, frontmostWindowTitle: "Notes", frontmostWindowRect: winRect) == nil)
    check(
      "PrivateModeWatch pauses on confirmed secure field with field redact rect",
      HelperSafety.evaluatePrivateWatch(
        privateModeEnabled: true, focus: .secure(pid: 50, windowId: 11), secureRect: sampleRect,
        frontmostPid: 50, frontmostBundleId: "com.apple.Notes",
        frontmostWindowId: 11, frontmostWindowTitle: "Notes", frontmostWindowRect: winRect)
        == PrivateWatchDecision(pid: 50, windowId: 11, redactRects: [sampleRect]))
    check(
      "PrivateModeWatch pauses on private browsing window even when AX focus is .unknown",
      HelperSafety.evaluatePrivateWatch(
        privateModeEnabled: true, focus: .unknown,
        frontmostPid: 60, frontmostBundleId: "com.apple.Safari",
        frontmostWindowId: 22, frontmostWindowTitle: "Bank — Private Browsing", frontmostWindowRect: winRect)
        == PrivateWatchDecision(pid: 60, windowId: 22, redactRects: [winRect]))
    check(
      "PrivateModeWatch pauses on blocked app or unallowed pid with window redact rect",
      HelperSafety.evaluatePrivateWatch(
        privateModeEnabled: true, focus: .none,
        frontmostPid: 70, frontmostBundleId: "com.apple.SecurityAgent",
        frontmostWindowId: 33, frontmostWindowTitle: "Auth", frontmostWindowRect: winRect)
        == PrivateWatchDecision(pid: 70, windowId: 33, redactRects: [winRect])
        && HelperSafety.evaluatePrivateWatch(
          privateModeEnabled: true, focus: .none,
          frontmostPid: 71, frontmostBundleId: "com.apple.Safari",
          frontmostWindowId: 34, frontmostWindowTitle: "Docs", frontmostWindowRect: winRect,
          allowedPids: [50])
          == PrivateWatchDecision(pid: 71, windowId: 34, redactRects: [winRect]))
    check(
      "PrivateModeWatch stays inactive when explicitly disabled (privateMode: false)",
      HelperSafety.evaluatePrivateWatch(
        privateModeEnabled: false, focus: .secure(pid: 50, windowId: 11), secureRect: sampleRect,
        frontmostPid: 60, frontmostBundleId: "com.apple.Safari",
        frontmostWindowId: 22, frontmostWindowTitle: "Bank — Private Browsing", frontmostWindowRect: winRect)
        == nil)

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
    check("overlayPanelVisible confirms hidden when offscreen record omits kCGWindowIsOnscreen and window is absent from onScreen", HelperSafety.overlayPanelVisible(windowId: 7, including: [[kCGWindowNumber as String: 7]], onScreen: []) == false)
    check("overlayPanelVisible reports visible when record omits kCGWindowIsOnscreen but window is still in onScreen list", HelperSafety.overlayPanelVisible(windowId: 7, including: [[kCGWindowNumber as String: 7]], onScreen: [[kCGWindowNumber as String: 7]]) == true)
    check("overlayPanelVisible fails closed when kCGWindowIsOnscreen value is malformed", HelperSafety.overlayPanelVisible(windowId: 7, including: [[kCGWindowNumber as String: 7, kCGWindowIsOnscreen as String: "false"]], onScreen: []) == nil)
    check("overlayPanelVisible fails closed when kCGWindowIsOnscreen value is numeric non-bool", HelperSafety.overlayPanelVisible(windowId: 7, including: [[kCGWindowNumber as String: 7, kCGWindowIsOnscreen as String: 0]], onScreen: []) == nil)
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

    check("private mode defaults on when unset (Rust/Swift parity)", HelperSafety.isPrivateModeEnabled(environment: [:]))
    for value in ["0", "FALSE", " off ", "No"] {
      check("private mode disabled for: \(value)", !HelperSafety.isPrivateModeEnabled(environment: [HelperSafety.privateModeEnvVar: value]))
    }
    for value in ["", "other", "1", "TRUE", " on ", "yes"] {
      check("private mode enabled for: \(value)", HelperSafety.isPrivateModeEnabled(environment: [HelperSafety.privateModeEnvVar: value]))
    }
    check("override wins", !HelperSafety.isPrivateModeEnabled(environment: [HelperSafety.privateModeEnvVar: "1"], override: false) && HelperSafety.isPrivateModeEnabled(environment: [HelperSafety.privateModeEnvVar: "0"], override: true))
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
    let expectedSyncedExcluded: [String] = [
      "com.1password.1password",
      "com.1password.safari",
      "com.agilebits.onepassword7",
      "com.apple.authkitui",
      "com.apple.authorizationhost",
      "com.apple.automator",
      "com.apple.coreauthd",
      "com.apple.coreauthentication",
      "com.apple.ctkahp",
      "com.apple.keychainaccess",
      "com.apple.localauthentication.uiagent",
      "com.apple.loginwindow",
      "com.apple.passbook",
      "com.apple.passwords",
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
      "com.apple.wallet",
      "com.bitwarden.desktop",
      "com.dashlane.dashlane",
      "com.dashlane.dashlanephonefinal",
      "com.hicknhacksoftware.macpass",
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
      "microsoft.sechealthui",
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
    ]
    check(
      "defaultExcludedBundleIds matches 3-way manifest/private_mode/helper SSOT (58 entries)",
      DisplayMaskPolicy.defaultExcludedBundleIds == expectedSyncedExcluded)
    for vault in [
      "com.keepersecurity.passwordmanager",
      "in.sinew.Enpass-Desktop",
      "com.yubico.authenticator",
      "com.yubico.yubioath",
      "com.1password.1password8",
      "com.bitwarden.desktop.helper",
      "org.keepassxc.keepassxc.proxy",
      "com.dashlane.Dashlane",
      "com.lastpass.LastPass",
      "com.lastpass.lastpassmacdesktop.safariext",
      "com.nordsec.nordpass.safari.extension",
      "com.SiberSystems.RoboForm",
      "com.hicknhacksoftware.MacPass",
      "me.proton.pass.electron.xpcservice",
      "org.keepassx.keepassxc",
    ] {
      check("vault app \(vault) is blocked by id or vendor prefix", HelperSafety.isBlockedApp(bundleId: vault))
    }
    check("prefix block leaves ordinary apps alone", !HelperSafety.isBlockedApp(bundleId: "com.apple.Notes"))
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
    check(
      "post-capture check allows private browsing title when privateMode is explicitly disabled",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [
          kCGWindowNumber as String: 9,
          kCGWindowOwnerPID as String: 42,
          kCGWindowName as String: "Bank — Private Browsing",
        ],
        expectedPid: 42, expectedWindowId: 9, ownerBundleId: "com.apple.Safari", privateMode: false,
        isOwnedByHost: { _ in false }) == nil)

    // Unconditional fail-closed frame guards (P0-1): blocked apps, screen lock, and session secure
    // input refuse capture even when privateModeEnabled == false or approvedApps == nil.
    check(
      "frameSessionRefusal refuses locked screen as paused",
      HelperSafety.frameSessionRefusal(sessionInfo: [HelperSafety.sessionScreenLockedKey: true]) == "paused"
        && HelperSafety.frameSessionRefusal(sessionInfo: [HelperSafety.sessionScreenLockedKey: NSNumber(value: 1)]) == "paused")
    check(
      "frameSessionRefusal refuses active sessionSecureInputPid as private",
      HelperSafety.frameSessionRefusal(sessionInfo: [HelperSafety.sessionSecureInputPidKey: 99]) == "private")
    check(
      "frameSessionRefusal allows unlocked session without secure input",
      HelperSafety.frameSessionRefusal(sessionInfo: [:]) == nil
        && HelperSafety.frameSessionRefusal(sessionInfo: nil) == nil)

    for blockedBundle in [
      "com.apple.SecurityAgent",
      "com.apple.keychainaccess",
      "com.apple.LocalAuthentication.UIAgent",
      "com.apple.passwords",
      "com.1password.1password",
      "com.bitwarden.desktop",
      "org.keepassxc.keepassxc",
    ] {
      check(
        "frameWindowRefusal blocks \(blockedBundle) even when privateModeEnabled is false and approvedApps is nil",
        HelperSafety.frameWindowRefusal(
          ownerBundleId: blockedBundle,
          approvedApps: nil,
          isOwnedByHost: false,
          sessionInfo: [:],
          focus: .none,
          targetPid: 42,
          windowTitle: "Vault",
          privateModeEnabled: false) == "appNotApproved")
    }
    check(
      "frameWindowRefusal blocks locked screen even when privateModeEnabled is false",
      HelperSafety.frameWindowRefusal(
        ownerBundleId: "com.apple.Notes",
        approvedApps: nil,
        isOwnedByHost: false,
        sessionInfo: [HelperSafety.sessionScreenLockedKey: true],
        focus: .none,
        targetPid: 42,
        windowTitle: "Notes",
        privateModeEnabled: false) == "paused")
    check(
      "frameWindowRefusal blocks active sessionSecureInputPid (even from another pid) when privateModeEnabled is false",
      HelperSafety.frameWindowRefusal(
        ownerBundleId: "com.apple.Notes",
        approvedApps: nil,
        isOwnedByHost: false,
        sessionInfo: [HelperSafety.sessionSecureInputPidKey: 999],
        focus: .none,
        targetPid: 42,
        windowTitle: "Notes",
        privateModeEnabled: false) == "private")
    check(
      "frameWindowRefusal blocks private browsing title under default privateModeEnabled",
      HelperSafety.frameWindowRefusal(
        ownerBundleId: "com.apple.Safari",
        approvedApps: nil,
        isOwnedByHost: false,
        sessionInfo: [:],
        focus: .none,
        targetPid: 42,
        windowTitle: "Bank — Private Browsing",
        privateModeEnabled: HelperSafety.isPrivateModeEnabled(environment: [:])) == "private")
    check(
      "frameWindowRefusal refuses nil ownerBundleId when an explicit approvedApps allowlist is active",
      HelperSafety.frameWindowRefusal(
        ownerBundleId: nil,
        approvedApps: ["com.apple.Safari"],
        isOwnedByHost: false,
        sessionInfo: [:],
        focus: .none,
        targetPid: 42,
        windowTitle: "Unnamed",
        privateModeEnabled: false) == "appNotApproved")
    check(
      "frameWindowRefusal allows ordinary approved window when unlocked and no secure input",
      HelperSafety.frameWindowRefusal(
        ownerBundleId: "com.apple.Notes",
        approvedApps: ["com.apple.notes"],
        isOwnedByHost: false,
        sessionInfo: [:],
        focus: .none,
        targetPid: 42,
        windowTitle: "Notes",
        privateModeEnabled: true) == nil)
    check(
      "post-capture check unconditionally blocks defaultExcludedBundleIds even when privateMode is false",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [kCGWindowNumber as String: 9, kCGWindowOwnerPID as String: 42],
        expectedPid: 42, expectedWindowId: 9, ownerBundleId: "com.1password.1password",
        privateMode: false, sessionInfo: [:], isOwnedByHost: { _ in false }) == "appNotApproved")
    check(
      "post-capture check unconditionally refuses locked screen even when privateMode is false",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [kCGWindowNumber as String: 9, kCGWindowOwnerPID as String: 42],
        expectedPid: 42, expectedWindowId: 9, ownerBundleId: "com.apple.Notes",
        privateMode: false, sessionInfo: [HelperSafety.sessionScreenLockedKey: true],
        isOwnedByHost: { _ in false }) == "paused")
    check(
      "post-capture check unconditionally refuses sessionSecureInputPid even when privateMode is false",
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [kCGWindowNumber as String: 9, kCGWindowOwnerPID as String: 42],
        expectedPid: 42, expectedWindowId: 9, ownerBundleId: "com.apple.Notes",
        privateMode: false, sessionInfo: [HelperSafety.sessionSecureInputPidKey: 777],
        isOwnedByHost: { _ in false }) == "private")

    check("owner view requires an explicit JSON boolean",
      HelperSafety.isOwnerView(["ownerView": true])
        && !HelperSafety.isOwnerView([:])
        && !HelperSafety.isOwnerView(["ownerView": false])
        && !HelperSafety.isOwnerView(["ownerView": 1])
        && !HelperSafety.isOwnerView(["ownerView": "true"]))
    func ownerWindow(
      _ bundle: String, approved: Bool = true, host: Bool = false, locked: Bool = false
    ) -> String? {
      HelperSafety.frameWindowRefusal(
        ownerBundleId: bundle, approvedApps: approved ? [bundle] : [],
        isOwnedByHost: host,
        sessionInfo: [HelperSafety.sessionSecureInputPidKey: 42, HelperSafety.sessionScreenLockedKey: locked],
        focus: .secure(pid: 42, windowId: 9), targetPid: 42, windowTitle: "Private Browsing",
        privateModeEnabled: true, ownerView: true)
    }
    func ownerPost(
      _ bundle: String, pid: Int = 42, id: Int = 9, host: Bool = false, locked: Bool = false
    ) -> String? {
      HelperSafety.postCaptureWindowRefusal(
        windowInfo: [kCGWindowNumber as String: id, kCGWindowOwnerPID as String: pid,
          kCGWindowName as String: "Private Browsing"],
        expectedPid: 42, expectedWindowId: 9, ownerBundleId: bundle, privateMode: true,
        sessionInfo: [HelperSafety.sessionSecureInputPidKey: 42, HelperSafety.sessionScreenLockedKey: locked],
        ownerView: true, isOwnedByHost: { _ in host })
    }
    for bundle in ["com.apple.Safari", "com.1password.1password", "com.apple.systempreferences"] {
      check("owner can view approved secure and private windows before and after capture",
        ownerWindow(bundle) == nil && ownerPost(bundle) == nil)
      check("owner capture checks approvals and host ownership",
        ownerWindow(bundle, approved: false) == "appNotApproved"
          && ownerWindow(bundle, host: true) == "appNotApproved"
          && ownerPost(bundle, host: true) == "appNotApproved")
      check("owner capture checks lock and window identity",
        ownerWindow(bundle, locked: true) == "paused" && ownerPost(bundle, locked: true) == "paused"
          && ownerPost(bundle, pid: 123) == "windowGone" && ownerPost(bundle, id: 123) == "windowGone")
    }
    for bundle in ["si.goat.goat2.dev", "SI.GOAT.DESKTOP", "com.trycua.driver"] {
      check("owner capture excludes GOAT and the driver",
        ownerWindow(bundle) == "appNotApproved" && ownerPost(bundle) == "appNotApproved")
    }

    var queried = false
    let deniedRows = HelperSafety.desktopWindows(granted: false) {
      queried = true
      return []
    }
    check("denied picker never queries window metadata", deniedRows.isEmpty && !queried)
    let escapedTitle = String(repeating: "\u{01}", count: 1024)
    let rows = HelperSafety.desktopWindows(granted: true) {
      (1...1000).map { index in
        [kCGWindowLayer as String: 0, kCGWindowOwnerPID as String: 10 + index / 40,
          kCGWindowNumber as String: index, kCGWindowName as String: escapedTitle]
      }
    }
    let wire = try? JSONSerialization.data(withJSONObject: ["id": "svc-1",
      "result": ["windows": rows, "accessibility": true, "screenRecording": true]])
    check("picker caps each pid, title and escaped reply below the service limit",
      rows.count == 512 && rows.filter { $0["pid"] as? Int == 10 }.count == 32
        && (rows.first?["title"] as? String)?.utf16.count == 256
        && (wire?.count ?? Int.max) < (1 << 20) - 1)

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
        && withFramesFeatures.contains("framesPrivacy")
        && withFramesFeatures.contains("framesOwnerView"))
    let withoutFrames = HelperSafety.helloGreeting(
      protocolVersion: 1, pid: 456, bundleId: "si.goat.goat2.computer-use",
      frameCaptureAvailable: false)
    let withoutFramesFeatures = withoutFrames["features"] as? [String] ?? []
    check(
      "hello greeting without frames still advertises sessions and overlayAck",
      !withoutFramesFeatures.contains("framesOwnerView")
        && withoutFramesFeatures.contains("watch")
        && withoutFramesFeatures.contains("sessions")
        && withoutFramesFeatures.contains("overlayAck")
        && !withoutFramesFeatures.contains("frames")
        && withoutFrames["version"] == nil
        && withoutFrames["accessibility"] == nil
        && withoutFrames["screenRecording"] == nil
        && withoutFrames["inputMonitoring"] == nil)
    let withGrants = HelperSafety.helloGreeting(
      protocolVersion: 1, pid: 789, bundleId: "si.goat.goat2.nightly.computer-use",
      frameCaptureAvailable: true, version: "0.73.1-goat.13",
      accessibility: true, screenRecording: true, inputMonitoring: false)
    check(
      "hello greeting carries optional accessibility and screenRecording preflight booleans",
      (withGrants["accessibility"] as? Bool) == true
        && (withGrants["screenRecording"] as? Bool) == true
        && (withGrants["inputMonitoring"] as? Bool) == false
        && JSONSerialization.isValidJSONObject(withGrants))
    let withInputMonitoringTrue = HelperSafety.helloGreeting(
      protocolVersion: 1, pid: 789, bundleId: "si.goat.goat2.nightly.computer-use",
      frameCaptureAvailable: true, version: "0.73.1-goat.2", inputMonitoring: true)
    let withInputMonitoringFalse = HelperSafety.helloGreeting(
      protocolVersion: 1, pid: 789, bundleId: "si.goat.goat2.nightly.computer-use",
      frameCaptureAvailable: true, version: "0.73.1-goat.2", inputMonitoring: false)
    let imFeatures = withInputMonitoringTrue["features"] as? [String] ?? []
    check(
      "hello greeting carries optional inputMonitoring alongside required GOAT 2 features",
      (withInputMonitoringTrue["inputMonitoring"] as? Bool) == true
        && (withInputMonitoringFalse["inputMonitoring"] as? Bool) == false
        && imFeatures.contains("sessions")
        && imFeatures.contains("overlayAck")
        && imFeatures.contains("framesPrivacy")
        && JSONSerialization.isValidJSONObject(withInputMonitoringTrue)
        && JSONSerialization.isValidJSONObject(withInputMonitoringFalse))

    // G-06: checkDesktopTargetSafe occlusion, excluded window, private browsing & redaction.
    let targetWin = LiveWindowEntry(
      windowId: 10, pid: 100, bundleId: "com.apple.Notes", title: "Notes", titleReadable: true,
      bounds: CGRect(x: 0, y: 0, width: 800, height: 600), layer: 0, zOrder: 1,
      isOnScreen: true, alpha: 1.0, isHostOwned: false)
    let peerWin = LiveWindowEntry(
      windowId: 20, pid: 200, bundleId: "com.example.Bank", title: "Secret Balance $999",
      titleReadable: true, bounds: CGRect(x: 0, y: 0, width: 300, height: 300), layer: 0, zOrder: 0,
      isOnScreen: true, alpha: 1.0, isHostOwned: false)
    let overlayWin = LiveWindowEntry(
      windowId: 500, pid: 1, bundleId: nil, title: nil, titleReadable: true,
      bounds: CGRect(x: 0, y: 0, width: 900, height: 700), layer: 25, zOrder: 0,
      isOnScreen: true, alpha: 1.0, isHostOwned: true)
    let occ = HelperSafety.checkDesktopTargetSafe(
      targetPid: 100, targetWindowId: 10, targetBundleId: "com.apple.Notes",
      liveWindows: [peerWin, targetWin], points: [CGPoint(x: 150, y: 150)])
    if case .unsafe(let code, _, let redacted) = occ {
      check(
        "checkDesktopTargetSafe refuses occluded point and redacts peer title",
        code == "window_occluded" && redacted?.title == "[REDACTED]" && redacted?.samePid == false)
    } else {
      check("checkDesktopTargetSafe refuses occluded point", false)
    }
    check(
      "checkDesktopTargetSafe ignores explicit non-interactive overlay window id",
      HelperSafety.checkDesktopTargetSafe(
        targetPid: 100, targetWindowId: 10, targetBundleId: "com.apple.Notes",
        liveWindows: [overlayWin, targetWin], points: [CGPoint(x: 400, y: 300)],
        overlayWindowIds: [500]) == .safe)
    let unreadableBrowser = LiveWindowEntry(
      windowId: 77, pid: 700, bundleId: "com.apple.Safari", title: nil, titleReadable: false,
      bounds: CGRect(x: 0, y: 0, width: 800, height: 600), layer: 0, zOrder: 0,
      isOnScreen: true, alpha: 1.0, isHostOwned: false)
    if case .unsafe(let code, _, _) = HelperSafety.checkDesktopTargetSafe(
      targetPid: 700, targetWindowId: 77, targetBundleId: "com.apple.Safari",
      liveWindows: [unreadableBrowser], points: [CGPoint(x: 100, y: 100)])
    {
      check("checkDesktopTargetSafe fails closed on unreadable browser title", code == "window_stack_unverified")
    } else {
      check("checkDesktopTargetSafe fails closed on unreadable browser title", false)
    }

    // macOS script-execution/automation hosts: refused for observation, focus, and input without narrower rules.
    for runner in ["com.apple.scripteditor2", "com.apple.ScriptEditor2", "com.apple.automator", "com.apple.Automator", "com.apple.shortcuts", "com.apple.Shortcuts"] {
      check("script runner \(runner) blocked without narrower rules",
        HelperSafety.isScriptRunnerApp(bundleId: runner) && HelperSafety.isBlockedApp(bundleId: runner, extraBlocked: []) && HelperSafety.frameAppBlocked(runner, ownerView: false))
      check("script runner \(runner) refused for frame/post-capture/watch",
        HelperSafety.frameWindowRefusal(ownerBundleId: runner, approvedApps: nil, isOwnedByHost: false, sessionInfo: [:], focus: .none, targetPid: 42, windowTitle: "Untitled", privateModeEnabled: false) == "appNotApproved"
          && HelperSafety.postCaptureWindowRefusal(windowInfo: [kCGWindowNumber as String: 9, kCGWindowOwnerPID as String: 42], expectedPid: 42, expectedWindowId: 9, ownerBundleId: runner, privateMode: false, sessionInfo: [:], isOwnedByHost: { _ in false }) == "appNotApproved"
          && HelperSafety.evaluatePrivateWatch(privateModeEnabled: true, focus: .none, frontmostPid: 80, frontmostBundleId: runner, frontmostWindowId: 40, frontmostWindowTitle: "Workflow", frontmostWindowRect: winRect, allowedPids: [], excludedBundleIds: []) == PrivateWatchDecision(pid: 80, windowId: 40, redactRects: [winRect]))
      let runnerWin = LiveWindowEntry(windowId: 88, pid: 800, bundleId: runner, title: "Untitled", titleReadable: true, bounds: CGRect(x: 0, y: 0, width: 800, height: 600), layer: 0, zOrder: 0, isOnScreen: true, alpha: 1.0, isHostOwned: false)
      let v1 = HelperSafety.checkDesktopTargetSafe(targetPid: 800, targetWindowId: 88, targetBundleId: runner, liveWindows: [runnerWin], points: [CGPoint(x: 100, y: 100)], privateModeEnabled: false)
      let v2 = HelperSafety.checkDesktopTargetSafe(targetPid: 800, targetWindowId: 88, targetBundleId: nil, liveWindows: [runnerWin], points: [CGPoint(x: 100, y: 100)], privateModeEnabled: false)
      let msg = HelperSafety.excludedAppRefusalMessage(bundleId: runner, defaultMessage: "Target app is excluded.")
      check("script runner \(runner) checkDesktopTargetSafe and guidance",
        v1 == .unsafe(code: "app_excluded", detail: HelperSafety.scriptRunnerExcludedDetail, redactedOccluder: nil)
          && { if case .unsafe(let c, let d, _) = v2 { return c == "app_excluded" && d == HelperSafety.scriptRunnerExcludedDetail } else { return false } }()
          && msg.contains("sandboxed shell") && msg.contains("user action"))
    }
    check("ordinary app and 'shortcuts' word stay non-excluded",
      !HelperSafety.isScriptRunnerApp(bundleId: "com.apple.Notes") && !HelperSafety.isScriptRunnerApp(bundleId: "shortcuts") && !HelperSafety.isBlockedApp(bundleId: "shortcuts")
        && HelperSafety.excludedAppRefusalMessage(bundleId: "com.apple.keychainaccess", defaultMessage: "Target app is excluded.") == "Target app is excluded.")

    exit(failures == 0 ? 0 : 1)
  }
}
