// Pure checks of FrameScale.swift, compiled and run by
// scripts/test-computer-use-helper.sh on macOS.

import CoreGraphics
import Foundation

@main
struct FrameScaleTests {
  static func main() {
    var failures = 0
    func check(_ name: String, _ ok: Bool) {
      print((ok ? "ok   " : "FAIL ") + name)
      if !ok { failures += 1 }
    }

    let nonRetina = (bounds: CGRect(x: 0, y: 0, width: 1920, height: 1080), scale: 1.0)
    let retina = (bounds: CGRect(x: 1920, y: 0, width: 1440, height: 900), scale: 2.0)
    let hiDpi3x = (bounds: CGRect(x: 3360, y: 0, width: 1280, height: 720), scale: 3.0)
    let displays = [nonRetina, retina, hiDpi3x]

    // Non-Retina 1x window must NOT be upscaled by hardcoded * 2.
    let s1 = FrameScale.backingScaleFactor(
      for: CGRect(x: 100, y: 100, width: 300, height: 200), displays: displays)
    check("1x display reports backingScaleFactor 1.0", s1 == 1.0)
    let d1 = FrameScale.captureDimensions(
      windowFrame: CGRect(x: 100, y: 100, width: 300, height: 200), maxWidth: 480, scaleFactor: s1)
    check(
      "1x display 300x200 window captures at 300x200 instead of upscaled 480x320",
      d1.width == 300 && d1.height == 200)

    // Retina 2x window captures at 2x up to maxWidth.
    let s2 = FrameScale.backingScaleFactor(
      for: CGRect(x: 2000, y: 100, width: 200, height: 100), displays: displays)
    check("2x display reports backingScaleFactor 2.0", s2 == 2.0)
    let d2 = FrameScale.captureDimensions(
      windowFrame: CGRect(x: 2000, y: 100, width: 200, height: 100), maxWidth: 480, scaleFactor: s2)
    check("2x display 200x100 window captures at 400x200", d2.width == 400 && d2.height == 200)

    let d2Clamped = FrameScale.captureDimensions(
      windowFrame: CGRect(x: 2000, y: 100, width: 300, height: 200), maxWidth: 480, scaleFactor: s2)
    check(
      "2x display 300x200 window clamps to maxWidth 480 preserving aspect ratio (480x320)",
      d2Clamped.width == 480 && d2Clamped.height == 320)

    // 3x HiDPI display.
    let s3 = FrameScale.backingScaleFactor(
      for: CGRect(x: 3400, y: 50, width: 120, height: 80), displays: displays)
    check("3x display reports backingScaleFactor 3.0", s3 == 3.0)
    let d3 = FrameScale.captureDimensions(
      windowFrame: CGRect(x: 3400, y: 50, width: 120, height: 80), maxWidth: 480, scaleFactor: s3)
    check("3x display 120x80 window captures at 360x240", d3.width == 360 && d3.height == 240)

    // Straddling window picks display with larger intersection area.
    let mostlyNonRetina = CGRect(x: 1700, y: 100, width: 300, height: 200)  // 220 on 1x, 80 on 2x
    check(
      "straddling window mostly on 1x display picks 1.0",
      FrameScale.backingScaleFactor(for: mostlyNonRetina, displays: displays) == 1.0)
    let mostlyRetina = CGRect(x: 1850, y: 100, width: 300, height: 200)  // 70 on 1x, 230 on 2x
    check(
      "straddling window mostly on 2x display picks 2.0",
      FrameScale.backingScaleFactor(for: mostlyRetina, displays: displays) == 2.0)

    // Zero-area window falls back to display containing its center.
    let zeroAreaOnRetina = CGRect(x: 2100, y: 200, width: 0, height: 0)
    check(
      "zero-area window inside 2x display falls back to center match (2.0)",
      FrameScale.backingScaleFactor(for: zeroAreaOnRetina, displays: displays) == 2.0)

    // Off-screen or empty display list falls back to 1.0.
    check(
      "off-screen window falls back to 1.0",
      FrameScale.backingScaleFactor(
        for: CGRect(x: -5000, y: -5000, width: 200, height: 200), displays: displays) == 1.0)
    check(
      "empty display list falls back to 1.0",
      FrameScale.backingScaleFactor(
        for: CGRect(x: 100, y: 100, width: 200, height: 200), displays: []) == 1.0)

    // Invalid scales clamp/fallback to 1.0.
    for badScale in [0.0, -2.0, 0.5, Double.nan, Double.infinity] {
      let picked = FrameScale.backingScaleFactor(
        for: CGRect(x: 10, y: 10, width: 100, height: 100),
        displays: [(bounds: CGRect(x: 0, y: 0, width: 500, height: 500), scale: badScale)])
      check("invalid display scale \(badScale) falls back to 1.0", picked == 1.0)

      let dims = FrameScale.captureDimensions(
        windowFrame: CGRect(x: 0, y: 0, width: 200, height: 100),
        maxWidth: 480,
        scaleFactor: badScale)
      check(
        "captureDimensions clamps invalid scale \(badScale) to 1.0 (200x100)",
        dims.width == 200 && dims.height == 100)
    }

    // Zero / negative / non-finite window sizes clamp safely to 1x1.
    let zeroDims = FrameScale.captureDimensions(
      windowFrame: CGRect(x: 0, y: 0, width: 0, height: 0), maxWidth: 480, scaleFactor: 2.0)
    check("zero-sized window clamps to 1x1", zeroDims.width == 1 && zeroDims.height == 1)

    let negDims = FrameScale.captureDimensions(
      windowFrame: CGRect(x: 0, y: 0, width: -100, height: 50), maxWidth: 480, scaleFactor: 2.0)
    check("negative-width window clamps to 1x1", negDims.width == 1 && negDims.height == 1)

    exit(failures == 0 ? 0 : 1)
  }
}
