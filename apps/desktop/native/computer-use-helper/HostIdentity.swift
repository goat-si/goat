// What the helper treats as GOAT itself, so a live picture never shows it (#1321): its windows
// show other sessions and the agent's own cursor, and capturing them would leak those and loop
// back on itself. Pure, so tests/HostIdentityTests.swift can check it.

import Foundation

enum HostIdentity {
  /// Set by the launcher for the service it starts: the pid of the app that launched it. The
  /// service runs only under its own launcher (launcherIsSelf), and the launcher always sets
  /// this itself, so no one else can.
  static let hostPidVariable = "GOAT2_COMPUTER_USE_HOST_PID"

  /// GOAT's bundle ids on every channel: GOAT 2's si.goat.goat2 and everything under it (nightly,
  /// dev, their Electron helpers and each channel's .computer-use helper), and GOAT 1's
  /// si.goat.desktop family. A dev helper must not picture a stable GOAT, or GOAT 1, either.
  static func isGoatBundleId(_ bundleId: String) -> Bool {
    bundleId == "si.goat.goat2" || bundleId.hasPrefix("si.goat.goat2.")
      || bundleId == "si.goat.desktop" || bundleId.hasPrefix("si.goat.desktop.")
  }

  /// Whether a window's owner is GOAT itself: the app that launched the helper, the helper's own
  /// processes, or any app with a GOAT bundle id.
  static func ownsWindow(ownerPid: Int, ownerBundleId: String?, goatPids: Set<Int>) -> Bool {
    goatPids.contains(ownerPid) || ownerBundleId.map(isGoatBundleId) == true
  }

  /// Extended ownership check incorporating an external ancestry verdict (e.g. `PidOwnership`
  /// libproc walk) alongside the independent fail-closed `isGoatBundleId` OR guard.
  static func ownsWindow(
    ownerPid: Int,
    ownerBundleId: String?,
    goatPids: Set<Int>,
    isDescendantOfHost: Bool
  ) -> Bool {
    isDescendantOfHost || ownsWindow(
      ownerPid: ownerPid, ownerBundleId: ownerBundleId, goatPids: goatPids)
  }
}
