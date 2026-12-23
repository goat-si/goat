// Telling a repeated live frame from a new one, before it is encoded.
// Pure (CoreGraphics only), so scripts/test-computer-use-helper.sh checks it alone.

import CoreGraphics
import Foundation

/// 64-bit FNV-1a of an image's size, pixel layout and visible pixels. Bytes that only pad a row are
/// left out: nothing sets them, so they could differ between two equal pictures. nil when the pixels
/// cannot be read; such a frame always counts as new.
func framePixelHash(_ image: CGImage) -> UInt64? {
  let rowBytes = (image.width * image.bitsPerPixel + 7) / 8
  guard image.width > 0, image.height > 0, rowBytes > 0, image.bytesPerRow >= rowBytes,
    let data = image.dataProvider?.data, let bytes = CFDataGetBytePtr(data),
    CFDataGetLength(data) >= image.bytesPerRow * (image.height - 1) + rowBytes
  else { return nil }
  let prime: UInt64 = 0x0000_0100_0000_01b3
  var hash: UInt64 = 0xcbf2_9ce4_8422_2325
  for field in [image.width, image.height, image.bitsPerPixel, Int(image.bitmapInfo.rawValue)] {
    for shift in stride(from: 0, to: 64, by: 8) {
      hash = (hash ^ (UInt64(truncatingIfNeeded: field >> shift) & 0xff)) &* prime
    }
  }
  for row in 0..<image.height {
    let start = bytes + row * image.bytesPerRow
    for at in 0..<rowBytes { hash = (hash ^ UInt64(start[at])) &* prime }
  }
  return hash
}

/// A still picture is sent again after this long. The host re-sends one after 1000 ms, and a viewer
/// marks its picture as not updating after 3000 ms (PREVIEW_FRAME_STALE_MS). A viewer that joins a
/// running stream also waits for the next frame.
let frameRepeatRefreshMs: UInt64 = 750

/// The last frame sent for each target: a hash in memory only, never written or logged.
struct FrameRepeatGate {
  private(set) var lastEmittedHash: [String: UInt64] = [:]
  private var emittedAtMs: [String: UInt64] = [:]

  /// Whether this frame shows what the target's last one did, sent too recently to need a refresh.
  func isRepeat(_ key: String, hash: UInt64?, nowMs: UInt64) -> Bool {
    guard let hash, lastEmittedHash[key] == hash, let at = emittedAtMs[key], nowMs >= at
    else { return false }
    return nowMs - at < frameRepeatRefreshMs
  }

  mutating func emitted(_ key: String, hash: UInt64?, nowMs: UInt64) {
    lastEmittedHash[key] = hash
    emittedAtMs[key] = nowMs
  }

  /// After a refusal, a closed window or a failed capture the next frame is always sent.
  mutating func forget(_ key: String) {
    lastEmittedHash[key] = nil
    emittedAtMs[key] = nil
  }

  mutating func forgetAll() {
    lastEmittedHash = [:]
    emittedAtMs = [:]
  }
}
