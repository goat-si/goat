// Pure checks of FramePixelHash.swift, compiled and run by
// scripts/test-computer-use-helper.sh on macOS.

import CoreGraphics
import Foundation

@main
struct FramePixelHashTests {
  /// A BGRA picture of one grey, with `padding` bytes of `padValue` after each row.
  static func picture(
    width: Int = 8, height: Int = 4, padding: Int = 0, padValue: UInt8 = 0,
    change: (index: Int, value: UInt8)? = nil
  ) -> CGImage {
    let rowBytes = width * 4
    var bytes: [UInt8] = []
    for _ in 0..<height {
      bytes += [UInt8](repeating: 0x7f, count: rowBytes)
      bytes += [UInt8](repeating: padValue, count: padding)
    }
    if let change { bytes[change.index] = change.value }
    let info = CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
    return CGImage(
      width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
      bytesPerRow: rowBytes + padding, space: CGColorSpaceCreateDeviceRGB(),
      bitmapInfo: CGBitmapInfo(rawValue: info),
      provider: CGDataProvider(data: Data(bytes) as CFData)!, decode: nil,
      shouldInterpolate: false, intent: .defaultIntent)!
  }

  static func main() {
    var failures = 0
    func check(_ name: String, _ ok: Bool) {
      print((ok ? "ok   " : "FAIL ") + name)
      if !ok { failures += 1 }
    }

    let base = framePixelHash(picture())
    check("a picture has a hash", base != nil)
    check("equal pixels give the equal hash", framePixelHash(picture()) == base)
    let missed = (0..<(8 * 4 * 4)).filter {
      framePixelHash(picture(change: (index: $0, value: 0x7e))) == base
    }
    check("one changed byte anywhere changes the hash", missed.isEmpty)
    check(
      "the same bytes in another shape give another hash",
      framePixelHash(picture(width: 4, height: 8)) != base)
    check(
      "row padding does not count",
      framePixelHash(picture(padding: 16, padValue: 1)) == base
        && framePixelHash(picture(padding: 16, padValue: 2)) == base)

    var gate = FrameRepeatGate()
    check("the first frame is sent", !gate.isRepeat("a", hash: 1, nowMs: 1_000))
    gate.emitted("a", hash: 1, nowMs: 1_000)
    check("the same frame 500 ms later is skipped", gate.isRepeat("a", hash: 1, nowMs: 1_500))
    check("a changed frame is sent", !gate.isRepeat("a", hash: 2, nowMs: 1_500))
    check("another target is on its own", !gate.isRepeat("b", hash: 1, nowMs: 1_500))
    check("an unreadable frame is sent", !gate.isRepeat("a", hash: nil, nowMs: 1_500))
    check(
      "a still picture is refreshed", !gate.isRepeat("a", hash: 1, nowMs: 1_000 + frameRepeatRefreshMs))
    check("the refresh comes well before a viewer calls it stale", frameRepeatRefreshMs * 3 < 3_000)
    gate.emitted("b", hash: 5, nowMs: 1_500)
    gate.forget("a")
    check("a refused target is sent again", !gate.isRepeat("a", hash: 1, nowMs: 1_501))
    check("the other target is kept", gate.isRepeat("b", hash: 5, nowMs: 1_600))
    gate.emitted("b", hash: nil, nowMs: 1_600)
    check("an unreadable frame leaves no hash", gate.lastEmittedHash["b"] == nil)
    gate.emitted("a", hash: 1, nowMs: 1_600)
    gate.forgetAll()
    check("a new request forgets every target", gate.lastEmittedHash.isEmpty)

    if failures > 0 { exit(1) }
  }
}
