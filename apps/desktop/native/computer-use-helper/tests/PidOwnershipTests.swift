// Pure + live Darwin libproc checks of PidOwnership.swift.

import Darwin
import Foundation

private var failed = false
private func check(_ name: String, _ condition: Bool) {
  if condition {
    print("ok   \(name)")
  } else {
    fputs("FAIL \(name)\n", stderr)
    failed = true
  }
}

private final class FakeInspector: PidInspecting {
  var table: [Int32: PidIdentity]
  var onInspect: ((Int32) -> Void)?
  init(_ table: [Int32: PidIdentity]) { self.table = table }
  func inspect(pid: Int32) -> PidIdentity? {
    onInspect?(pid)
    return table[pid]
  }
}

@main
struct PidOwnershipTests {
  static func main() {
    let uid: UInt32 = 501
    let host = PidIdentity(
      pid: 100, ppid: 1, uid: uid, ruid: uid, pgid: 100, startTimeUs: 1000,
      executablePath: "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2")
    let helper = PidIdentity(
      pid: 200, ppid: 100, uid: uid, ruid: uid, pgid: 200, startTimeUs: 2000,
      executablePath: "/Applications/GOAT 2.app/Contents/Helpers/GOAT 2 Computer Use.app/Contents/MacOS/GOAT 2 Computer Use")
    let grandchild = PidIdentity(
      pid: 300, ppid: 200, uid: uid, ruid: uid, pgid: 200, startTimeUs: 3000,
      executablePath: "/usr/local/bin/node")
    let foreign = PidIdentity(
      pid: 400, ppid: 1, uid: uid, ruid: uid, pgid: 400, startTimeUs: 4000,
      executablePath: "/Applications/Notes.app/Contents/MacOS/Notes")
    let siblingBundle = PidIdentity(
      pid: 401, ppid: 1, uid: uid, ruid: uid, pgid: 401, startTimeUs: 4100,
      executablePath: "/Applications/Notes.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper")
    let otherUid = PidIdentity(
      pid: 500, ppid: 100, uid: 0, ruid: 0, pgid: 500, startTimeUs: 5000,
      executablePath: "/usr/sbin/rootd")

    let fake = FakeInspector([
      100: host, 200: helper, 300: grandchild, 400: foreign, 401: siblingBundle, 500: otherUid,
    ])

    let resGrand = PidOwnership.classify(
      targetPid: 300, ownerPids: [100], expectedUid: uid, inspector: fake)
    check(
      "grandchild process without GOAT bundle ID is classified selfOrDescendant",
      resGrand.kind == .selfOrDescendant && resGrand.matchedAncestorPid == 100)

    let resForeign = PidOwnership.classify(
      targetPid: 400, ownerPids: [100], expectedUid: uid, inspector: fake)
    check("unrelated process is foreign", resForeign.kind == .foreign)

    // PID 1 in ownerPids must never make foreign apps look owned.
    let resPid1 = PidOwnership.classify(
      targetPid: 400, ownerPids: [1, 100], expectedUid: uid, inspector: fake)
    check("PID 1 in ownerPids is ignored", resPid1.kind == .foreign)

    // Same .app bundle family recognition.
    let resFamily = PidOwnership.classify(
      targetPid: 401, ownerPids: [100], expectedUid: uid,
      referenceBundlePath: "/Applications/Notes.app/Contents/MacOS/Notes", inspector: fake)
    check("helper inside same .app bundle is sameBundleFamily", resFamily.kind == .sameBundleFamily)

    // Different UID fails closed as untrustedUid.
    let resUid = PidOwnership.classify(
      targetPid: 500, ownerPids: [100], expectedUid: uid, inspector: fake)
    check("different UID is untrustedUid", resUid.kind == .untrustedUid)

    // PID reuse detected by expectedStartTimeUs mismatch.
    let resReused = PidOwnership.classify(
      targetPid: 300, ownerPids: [100], expectedUid: uid, expectedStartTimeUs: 9999, inspector: fake)
    check("startTimeUs mismatch reports pidReused", resReused.kind == .pidReused)

    // Cycle protection terminates cleanly as foreign.
    let cycA = PidIdentity(pid: 600, ppid: 601, uid: uid, ruid: uid, pgid: 600, startTimeUs: 10, executablePath: nil)
    let cycB = PidIdentity(pid: 601, ppid: 600, uid: uid, ruid: uid, pgid: 600, startTimeUs: 10, executablePath: nil)
    let cycInspector = FakeInspector([600: cycA, 601: cycB])
    check(
      "ancestor cycle terminates cleanly",
      PidOwnership.classify(targetPid: 600, ownerPids: [100], expectedUid: uid, inspector: cycInspector).kind == .foreign)

    // Mid-walk reparenting/PID reuse fence: child changes ppid after parent is inspected.
    let racy = FakeInspector([100: host, 200: helper, 300: grandchild])
    var readsOf300 = 0
    racy.onInspect = { pid in
      if pid == 300 {
        readsOf300 += 1
        if readsOf300 == 2 {
          racy.table[300] = PidIdentity(
            pid: 300, ppid: 1, uid: uid, ruid: uid, pgid: 300, startTimeUs: 3000,
            executablePath: "/usr/local/bin/node")
        }
      }
    }
    check(
      "mid-walk child reparenting returns pidReused",
      PidOwnership.classify(targetPid: 300, ownerPids: [100], expectedUid: uid, inspector: racy).kind == .pidReused)

    // Live macOS libproc smoke check on our own PID.
    let selfPid = getpid()
    let liveSelf = SystemPidInspector().inspect(pid: selfPid)
    check("live SystemPidInspector reads own PID via public libproc", liveSelf?.pid == selfPid && liveSelf?.uid == geteuid())
    check(
      "live classify identifies own PID as selfOrDescendant",
      PidOwnership.classify(targetPid: selfPid, ownerPids: [selfPid]).kind == .selfOrDescendant)

    exit(failed ? 1 : 0)
  }
}
