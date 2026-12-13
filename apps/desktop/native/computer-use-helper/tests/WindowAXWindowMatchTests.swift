// Pure checks of WindowAXWindowMatch.swift (strictly public AX + CGWindowList window matching).

import CoreGraphics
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

@main
struct WindowAXWindowMatchTests {
  static func main() {
    let cg: [PublicCGWindowRecord] = [
      PublicCGWindowRecord(
        windowID: 101, ownerPID: 42, layer: 0,
        bounds: CGRect(x: 100, y: 200, width: 1280, height: 800),
        title: "Editor — main.rs", isOnScreen: true),
      PublicCGWindowRecord(
        windowID: 102, ownerPID: 42, layer: 0,
        bounds: CGRect(x: -1440, y: 50, width: 1400, height: 900),
        title: nil, isOnScreen: false),
      PublicCGWindowRecord(
        windowID: 103, ownerPID: 42, layer: 25, // non-zero layer must be ignored
        bounds: CGRect(x: 100, y: 200, width: 1280, height: 800),
        title: "Status", isOnScreen: true),
      PublicCGWindowRecord(
        windowID: 201, ownerPID: 99, layer: 0,
        bounds: CGRect(x: 100, y: 200, width: 1280, height: 800),
        title: "Other App", isOnScreen: true),
    ]

    // Unique geometry match within 2pt Retina rounding tolerance.
    let snap1 = PublicAXWindowSnapshot(
      pid: 42, frame: CGRect(x: 101, y: 199, width: 1280, height: 801), title: "Editor — main.rs")
    check(
      "matches unique layer-0 window within 2pt tolerance",
      WindowAXWindowMatch.matchWindowID(axWindow: snap1, cgWindows: cg) == 101)

    // Negative multi-display coordinates and omitted kCGWindowName (Screen Recording off).
    let snap2 = PublicAXWindowSnapshot(
      pid: 42, frame: CGRect(x: -1440, y: 50, width: 1400, height: 900), title: "Left Monitor Doc")
    check(
      "matches negative multi-display window without kCGWindowName",
      WindowAXWindowMatch.matchWindowID(axWindow: snap2, cgWindows: cg) == 102)

    // Conflicting non-empty titles must fail closed even on unique geometry.
    let mismatchTitle = PublicAXWindowSnapshot(
      pid: 42, frame: CGRect(x: 100, y: 200, width: 1280, height: 800), title: "Different Title")
    check(
      "rejects conflicting non-empty title",
      WindowAXWindowMatch.matchWindowID(axWindow: mismatchTitle, cgWindows: cg) == nil)

    // Stacked identical-bounds windows: disambiguate only with unique non-empty title; else nil.
    let stacked: [PublicCGWindowRecord] = [
      PublicCGWindowRecord(
        windowID: 301, ownerPID: 50, layer: 0,
        bounds: CGRect(x: 10, y: 20, width: 800, height: 600), title: "Alpha", isOnScreen: true),
      PublicCGWindowRecord(
        windowID: 302, ownerPID: 50, layer: 0,
        bounds: CGRect(x: 10, y: 20, width: 800, height: 600), title: "Beta", isOnScreen: true),
    ]
    check(
      "stacked windows disambiguate with unique title",
      WindowAXWindowMatch.matchWindowID(
        axWindow: PublicAXWindowSnapshot(
          pid: 50, frame: CGRect(x: 10, y: 20, width: 800, height: 600), title: "Beta"),
        cgWindows: stacked) == 302)
    check(
      "stacked windows fail closed when title is absent",
      WindowAXWindowMatch.matchWindowID(
        axWindow: PublicAXWindowSnapshot(
          pid: 50, frame: CGRect(x: 10, y: 20, width: 800, height: 600), title: nil),
        cgWindows: stacked) == nil)

    // Bijective matchAll rejects two AX windows claiming the same CG window.
    let dup = [snap1, snap1]
    check(
      "matchAll fails closed when two AX windows map to the same CG window",
      WindowAXWindowMatch.matchAll(axWindows: dup, cgWindows: cg) == [nil, nil])

    // Zero/invalid bounds fail closed.
    let emptyFrame = PublicAXWindowSnapshot(
      pid: 42, frame: CGRect(x: 0, y: 0, width: 0, height: 800), title: nil)
    check(
      "zero-width frame fails closed",
      WindowAXWindowMatch.matchWindowID(axWindow: emptyFrame, cgWindows: cg) == nil)

    exit(failed ? 1 : 0)
  }
}
