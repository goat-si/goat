// Strictly public Darwin libproc process identity and ancestry ownership resolver.
// Uses only public <libproc.h> APIs (proc_pidinfo with PROC_PIDTBSDINFO and proc_pidpath).
// Pure logic is decoupled via PidInspecting so tests/PidOwnershipTests.swift runs deterministically.

import Darwin
import Foundation

/// Process identity captured from public Darwin `proc_pidinfo(PROC_PIDTBSDINFO)` + `proc_pidpath`.
struct PidIdentity: Equatable {
  let pid: Int32
  let ppid: Int32
  let uid: UInt32
  let ruid: UInt32
  let pgid: Int32
  /// Process start timestamp in microseconds (for same-PID reuse checks only, never cross-PID order).
  let startTimeUs: UInt64
  let executablePath: String?
}

enum PidOwnershipKind: String, Equatable {
  case selfOrDescendant = "self_or_descendant"
  case sameBundleFamily = "same_bundle_family"
  case foreign = "foreign"
  case exited = "exited"
  case pidReused = "pid_reused"
  case untrustedUid = "untrusted_uid"
}

struct PidOwnershipResult: Equatable {
  let kind: PidOwnershipKind
  let matchedAncestorPid: Int32?
  let identity: PidIdentity?
}

protocol PidInspecting {
  func inspect(pid: Int32) -> PidIdentity?
}

/// Live public macOS libproc inspector (`proc_pidinfo(PROC_PIDTBSDINFO)` + `proc_pidpath`).
struct SystemPidInspector: PidInspecting {
  func inspect(pid: Int32) -> PidIdentity? {
    guard pid > 1 else { return nil }
    var info = proc_bsdinfo()
    let expectedSize = Int32(MemoryLayout<proc_bsdinfo>.size)
    let readSize = proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, expectedSize)
    guard readSize == expectedSize else { return nil }
    let startUs = UInt64(info.pbi_start_tvsec) &* 1_000_000 &+ UInt64(info.pbi_start_tvusec)
    let path = Self.executablePath(for: pid)
    return PidIdentity(
      pid: pid,
      ppid: Int32(info.pbi_ppid),
      uid: info.pbi_uid,
      ruid: info.pbi_ruid,
      pgid: Int32(info.pbi_pgid),
      startTimeUs: startUs,
      executablePath: path)
  }

  private static func executablePath(for pid: Int32) -> String? {
    // PROC_PIDPATHINFO_MAXSIZE is defined as (4 * MAXPATHLEN) = 4096 in <sys/proc_info.h>.
    let maxBytes = 4 * Int(MAXPATHLEN)
    var buffer = [CChar](repeating: 0, count: maxBytes)
    let length = proc_pidpath(pid, &buffer, UInt32(maxBytes))
    guard length > 0 else { return nil }
    let raw = String(cString: buffer)
    guard !raw.isEmpty else { return nil }
    if let resolved = realpath(raw, nil) {
      defer { free(resolved) }
      return String(cString: resolved)
    }
    return raw
  }
}

enum PidOwnership {
  static let maxAncestorDepth = 32

  /// Extracts the enclosing `.app` bundle root path (normalized, lowercase) from an executable path.
  static func enclosingAppBundlePath(_ executablePath: String?) -> String? {
    guard let raw = executablePath?.trimmingCharacters(in: .whitespacesAndNewlines),
      raw.hasPrefix("/")
    else { return nil }
    let parts = raw.split(separator: "/", omittingEmptySubsequences: true)
    for (index, segment) in parts.enumerated() {
      if segment.lowercased().hasSuffix(".app") {
        let prefix = parts[0...index].joined(separator: "/")
        return "/" + prefix.lowercased()
      }
    }
    return nil
  }

  /// Verifies whether `targetPid` is still the same process instance captured in `expected`.
  static func verifyNotReused(
    expected: PidIdentity,
    inspector: PidInspecting = SystemPidInspector()
  ) -> PidOwnershipKind {
    guard let current = inspector.inspect(pid: expected.pid) else { return .exited }
    guard current.startTimeUs == expected.startTimeUs
      && current.uid == expected.uid
      && current.ruid == expected.ruid
    else { return .pidReused }
    return .selfOrDescendant
  }

  /// Classifies `targetPid` relative to a set of owned root PIDs (`ownerPids`, e.g. GOAT host,
  /// launcher, helper) and optional expected UID + reference bundle path.
  ///
  /// - Never treats PID <= 1 (launchd) as an owned ancestor.
  /// - Stops cleanly on `pid <= 1`, cycle, `maxAncestorDepth`, or `ESRCH` (`nil`).
  /// - Re-reads each child after its parent to fence PID reuse / reparenting races.
  static func classify(
    targetPid: Int32,
    ownerPids: Set<Int32>,
    expectedUid: UInt32 = geteuid(),
    expectedStartTimeUs: UInt64? = nil,
    referenceBundlePath: String? = nil,
    inspector: PidInspecting = SystemPidInspector()
  ) -> PidOwnershipResult {
    guard targetPid > 1 else {
      return PidOwnershipResult(kind: .exited, matchedAncestorPid: nil, identity: nil)
    }
    let validOwners = ownerPids.filter { $0 > 1 }
    guard let initial = inspector.inspect(pid: targetPid) else {
      return PidOwnershipResult(kind: .exited, matchedAncestorPid: nil, identity: nil)
    }
    if let expectedStart = expectedStartTimeUs, initial.startTimeUs != expectedStart {
      return PidOwnershipResult(kind: .pidReused, matchedAncestorPid: nil, identity: initial)
    }
    if initial.uid != expectedUid || initial.ruid != expectedUid {
      return PidOwnershipResult(kind: .untrustedUid, matchedAncestorPid: nil, identity: initial)
    }
    if validOwners.contains(targetPid) {
      return PidOwnershipResult(
        kind: .selfOrDescendant, matchedAncestorPid: targetPid, identity: initial)
    }

    var visited: Set<Int32> = [targetPid]
    var child = initial
    var currentPid = initial.ppid
    var depth = 0
    while currentPid > 1 && depth < maxAncestorDepth {
      if visited.contains(currentPid) { break }
      visited.insert(currentPid)
      guard let parent = inspector.inspect(pid: currentPid) else { break }
      // Fence PID reuse / reparenting: re-read child and confirm ppid and start time are unchanged.
      guard let recheckedChild = inspector.inspect(pid: child.pid),
        recheckedChild.startTimeUs == child.startTimeUs,
        recheckedChild.ppid == currentPid
      else {
        return PidOwnershipResult(kind: .pidReused, matchedAncestorPid: nil, identity: initial)
      }
      if parent.uid != expectedUid || parent.ruid != expectedUid {
        break
      }
      if validOwners.contains(currentPid) {
        return PidOwnershipResult(
          kind: .selfOrDescendant, matchedAncestorPid: currentPid, identity: initial)
      }
      child = parent
      currentPid = parent.ppid
      depth += 1
    }

    if let refBundle = enclosingAppBundlePath(referenceBundlePath),
      let targetBundle = enclosingAppBundlePath(initial.executablePath),
      refBundle == targetBundle
    {
      return PidOwnershipResult(kind: .sameBundleFamily, matchedAncestorPid: nil, identity: initial)
    }

    return PidOwnershipResult(kind: .foreign, matchedAncestorPid: nil, identity: initial)
  }
}
