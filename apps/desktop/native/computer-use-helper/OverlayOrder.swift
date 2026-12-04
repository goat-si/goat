// Window-server ordering, border styling, hide synchronization, and follow-controller logic
// for GOAT 2's native window border overlay. Kept pure so tests/OverlayOrderTests.swift and
// tests/OverlayFollowTests.swift can verify every rule without AppKit or a live window server.
//
// The overlay is a normal-level window ordered directly above the agent's target window, so any
// window covering the target also covers its border. Pattern from Cua Driver's cursor overlay
// (trycua/cua, MIT: platform-macos/src/cursor/overlay.rs, dispatch_pin_above). The border
// and cursor are drawn by the helper within the target's bounds.

import CoreGraphics
import Darwin
import Foundation

/// Optional cursor position in target-window fractions, with the origin at its top left.
/// Reject malformed and out-of-window positions rather than drawing at an invented location.
enum OverlayCursorProtocol {
  static func point(_ value: Any?) -> CGPoint? {
    guard let point = value as? [String: Any],
      let x = point["x"] as? NSNumber, let y = point["y"] as? NSNumber,
      CFGetTypeID(x) != CFBooleanGetTypeID(), CFGetTypeID(y) != CFBooleanGetTypeID(),
      x.doubleValue.isFinite, y.doubleValue.isFinite,
      (0...1).contains(x.doubleValue), (0...1).contains(y.doubleValue)
    else { return nil }
    return CGPoint(x: x.doubleValue, y: y.doubleValue)
  }

  static func location(_ point: CGPoint, in rect: CGRect) -> CGPoint {
    CGPoint(x: rect.minX + point.x * rect.width, y: rect.minY + (1 - point.y) * rect.height)
  }
}

/// One on-screen window as CGWindowListCopyWindowInfo reports it, front to back.
struct OverlayListedWindow: Equatable {
  let windowId: CGWindowID
  let pid: Int
  let layer: Int
  let width: CGFloat
  let height: CGFloat
}

/// Exact visual tokens for the native window border (matching goat.default cursorSpec.json):
/// - Neutral border: #0D0D0D, 2px, opacity 0.35 active / 0.15 idle
/// - Waiting for user (needsYou): #0169CC, 2px, opacity 0.35
enum OverlayBorderStyle {
  static let widthPx: CGFloat = 2
  static let activeOpacity: Double = 0.35
  static let idleOpacity: Double = 0.15
  static let neutralRed: Double = 13.0 / 255.0
  static let neutralGreen: Double = 13.0 / 255.0
  static let neutralBlue: Double = 13.0 / 255.0
  static let needsYouRed: Double = 1.0 / 255.0
  static let needsYouGreen: Double = 105.0 / 255.0
  static let needsYouBlue: Double = 204.0 / 255.0

  struct Resolved: Equatable {
    let visible: Bool
    let widthPx: CGFloat
    let red: Double
    let green: Double
    let blue: Double
    let opacity: Double
    let needsYou: Bool
  }

  static func isHiddenPhase(_ phase: String) -> Bool {
    phase == "hidden" || phase == "yielded"
  }

  static func isWaitingPhase(_ phase: String) -> Bool {
    phase == "waiting" || phase == "needs_you"
  }

  static func isActivePhase(_ phase: String) -> Bool {
    phase == "moving" || phase == "acting" || phase == "thinking" || isWaitingPhase(phase)
  }

  static func resolve(phase: String, needsYou: Bool, showBorder: Bool) -> Resolved {
    if !showBorder || isHiddenPhase(phase) {
      return Resolved(
        visible: false,
        widthPx: widthPx,
        red: neutralRed,
        green: neutralGreen,
        blue: neutralBlue,
        opacity: 0,
        needsYou: false)
    }
    let waiting = needsYou || isWaitingPhase(phase)
    let active = waiting || isActivePhase(phase)
    return Resolved(
      visible: true,
      widthPx: widthPx,
      red: waiting ? needsYouRed : neutralRed,
      green: waiting ? needsYouGreen : neutralGreen,
      blue: waiting ? needsYouBlue : neutralBlue,
      opacity: active ? activeOpacity : idleOpacity,
      needsYou: waiting)
  }
}

/// Bounded confirmation that a hidden overlay has left the window server before a screenshot
/// capture proceeds. Runs on a non-main queue and fails closed when visibility persists.
enum OverlayHideSync {
  static let defaultMaxPolls = 10
  static let defaultPollInterval: TimeInterval = 0.005

  static func waitUntilHidden(
    isStillVisible: () -> Bool,
    maxPolls: Int = defaultMaxPolls,
    pollInterval: TimeInterval = defaultPollInterval,
    shouldCancel: () -> Bool = { false },
    sleep: (TimeInterval) -> Void
  ) -> Bool {
    if shouldCancel() { return false }
    if !isStillVisible() { return true }
    let limit = max(0, maxPolls)
    for _ in 0..<limit {
      if shouldCancel() { return false }
      sleep(pollInterval)
      if shouldCancel() { return false }
      if !isStillVisible() { return true }
    }
    return !shouldCancel() && !isStillVisible()
  }

  /// Formats the JSONL overlay acknowledgement line. Fails closed with `hide_unconfirmed`
  /// when window-server absence could not be confirmed within the bounded deadline.
  static func ackLine(seq: Int, hiddenConfirmed: Bool) -> String {
    if hiddenConfirmed {
      return "{\"ack\":\(seq),\"ok\":true}\n"
    }
    return "{\"ack\":\(seq),\"ok\":false,\"reason\":\"hide_unconfirmed\"}\n"
  }
}

enum OverlayOrder {
  /// Whether the overlay must also be raised with orderFrontRegardless after ordering it above
  /// the target. macOS can leave a normal-level window from another process behind a target
  /// that is already frontmost even after `order(.above, relativeTo:)`. Raising is safe only
  /// then: for a target in the background it would put the overlay over the person's own app.
  ///
  /// `windows` is front to back. True only when the target is a normal-level (layer 0) window of
  /// the frontmost app and no other normal-level window of that app with a real size is in front
  /// of it. `ownPid` is skipped, so the overlay itself never counts as covering the target.
  static func raisesToFront(
    target: CGWindowID, frontmostPid: Int?, ownPid: Int, windows: [OverlayListedWindow]
  ) -> Bool {
    guard let frontmostPid,
      let found = windows.first(where: { $0.windowId == target }),
      found.layer == 0, found.pid == frontmostPid
    else { return false }
    for window in windows {
      if window.windowId == target { return true }
      if window.pid == ownPid || window.layer != 0 || window.pid != frontmostPid { continue }
      if window.width > 1 && window.height > 1 { return false }
    }
    return false
  }

  /// Whether the overlay already sits where place() would put it: in front of the target with no
  /// other app's normal-level window of a real size between them. Then ordering again would only
  /// repeat the same stacking, so place() skips it. `windows` is front to back.
  static func isStacked(
    overlay: CGWindowID, target: CGWindowID, ownPid: Int, windows: [OverlayListedWindow]
  ) -> Bool {
    guard let overlayIndex = windows.firstIndex(where: { $0.windowId == overlay }),
      let targetIndex = windows.firstIndex(where: { $0.windowId == target }),
      overlayIndex < targetIndex
    else { return false }
    return !windows[(overlayIndex + 1)..<targetIndex].contains {
      $0.pid != ownPid && $0.layer == 0 && $0.width > 1 && $0.height > 1
    }
  }
}

protocol OverlaySchedule: AnyObject {
  func cancel()
}

protocol OverlayScheduling {
  func schedule(every: TimeInterval, repeats: Bool, handler: @escaping () -> Void)
    -> OverlaySchedule
}

private final class OverlayTimerSchedule: OverlaySchedule {
  private var timer: Timer?

  init(timer: Timer) { self.timer = timer }

  func cancel() {
    timer?.invalidate()
    timer = nil
  }

  deinit { cancel() }
}

final class OverlayTimerScheduler: OverlayScheduling {
  func schedule(every: TimeInterval, repeats: Bool, handler: @escaping () -> Void)
    -> OverlaySchedule
  {
    OverlayTimerSchedule(
      timer: Timer.scheduledTimer(withTimeInterval: every, repeats: repeats) { _ in handler() })
  }
}

enum OverlayFollowPhase {
  case active
  case resting
}

final class OverlayFollowController {
  /// Follow ticks in a row without the target's frame before the border goes. One empty read
  /// happens while a window moves between Spaces or the list is rebuilt, and must not blink it.
  static let missLimit = 3

  private let scheduler: OverlayScheduling
  private let frame: (CGWindowID) -> CGRect?
  private let onFrame: (CGRect?) -> Void
  private let onSteady: () -> Void
  private let onBorder: (Bool) -> Void
  private let onIdle: () -> Void
  private var generation = 0
  private var idleGeneration = 0
  private var target: CGWindowID?
  private var follow: OverlaySchedule?
  private var idle: OverlaySchedule?
  private var lastFrame: CGRect?
  private var misses = 0
  private var borderVisible = false

  /// `onFrame` gets a frame only when it changed, and nil once the target has been missing for
  /// `missLimit` ticks. `onSteady` runs on a tick whose frame did not change, so the caller can
  /// repair stacking without placing the panel again.
  init(
    scheduler: OverlayScheduling,
    frame: @escaping (CGWindowID) -> CGRect?,
    onFrame: @escaping (CGRect?) -> Void,
    onSteady: @escaping () -> Void = {},
    onBorder: @escaping (Bool) -> Void,
    onIdle: @escaping () -> Void = {}
  ) {
    self.scheduler = scheduler
    self.frame = frame
    self.onFrame = onFrame
    self.onSteady = onSteady
    self.onBorder = onBorder
    self.onIdle = onIdle
  }

  /// A show for the window already followed keeps its follow timer and frame, so a phase change
  /// neither restarts following nor hides the border.
  func show(windowId: CGWindowID, phase: OverlayFollowPhase) {
    if target != windowId || follow == nil {
      generation += 1
      cancelSchedules()
      target = windowId
      lastFrame = nil
      misses = 0
      let owner = generation
      follow = scheduler.schedule(every: 0.25, repeats: true) { [weak self] in
        guard let self, self.generation == owner, self.target == windowId else { return }
        self.tick(windowId)
      }
    } else {
      idle?.cancel()
      idle = nil
    }
    setBorder(true)
    idleGeneration += 1
    if phase == .resting {
      let owner = generation
      let idleOwner = idleGeneration
      idle = scheduler.schedule(every: 2, repeats: false) { [weak self] in
        guard let self, self.generation == owner, self.idleGeneration == idleOwner,
          self.target == windowId
        else { return }
        self.target = nil
        self.setBorder(false)
        self.onIdle()
        self.cancelSchedules()
      }
    }
  }

  func hide() {
    generation += 1
    cancelSchedules()
    target = nil
    lastFrame = nil
    misses = 0
    setBorder(false)
  }

  private func tick(_ windowId: CGWindowID) {
    guard let next = frame(windowId) else {
      misses += 1
      if misses == Self.missLimit {
        lastFrame = nil
        onFrame(nil)
      }
      return
    }
    misses = 0
    if next == lastFrame {
      onSteady()
    } else {
      lastFrame = next
      onFrame(next)
    }
  }

  private func setBorder(_ visible: Bool) {
    guard borderVisible != visible else { return }
    borderVisible = visible
    onBorder(visible)
  }

  private func cancelSchedules() {
    follow?.cancel()
    follow = nil
    idle?.cancel()
    idle = nil
  }

  deinit { cancelSchedules() }
}

struct OverlayLineBuffer {
  static let maxBytes = 1_048_576

  let limit: Int
  private(set) var bytes: [UInt8] = []

  init(limit: Int = OverlayLineBuffer.maxBytes) {
    self.limit = limit
  }

  mutating func append(_ chunk: ArraySlice<UInt8>) -> [Data]? {
    bytes.append(contentsOf: chunk)
    var lines: [Data] = []
    while let end = bytes.firstIndex(of: 0x0A) {
      if end > limit {
        bytes.removeAll(keepingCapacity: false)
        return nil
      }
      lines.append(Data(bytes[0..<end]))
      bytes.removeSubrange(0...end)
    }
    if bytes.count > limit {
      bytes.removeAll(keepingCapacity: false)
      return nil
    }
    return lines
  }
}

@discardableResult
func writeAllBytes(
  _ data: Data,
  writeChunk: (UnsafeRawPointer, Int) -> Int,
  lastError: () -> Int32
) -> (ok: Bool, errorCode: Int32) {
  guard !data.isEmpty else { return (true, 0) }
  return data.withUnsafeBytes { bytes in
    guard let base = bytes.baseAddress else { return (true, 0) }
    var offset = 0
    while offset < bytes.count {
      let written = writeChunk(base.advanced(by: offset), bytes.count - offset)
      if written < 0 {
        let code = lastError()
        if code == EINTR { continue }
        return (false, code)
      }
      if written == 0 { return (false, EPIPE) }
      offset += written
    }
    return (true, 0)
  }
}

@discardableResult
func writeAllToFileDescriptor(_ fd: Int32, data: Data) -> (ok: Bool, errorCode: Int32) {
  writeAllBytes(
    data,
    writeChunk: { Darwin.write(fd, $0, $1) },
    lastError: { errno })
}

/// Resolves the overlay/safety Unix socket descriptor passed by the host (`--overlay-fd <n>` or
/// `--overlay-fd=<n>`), allowing `posix_spawn` without `pre_exec` on macOS.
///
/// - Absent flag: returns `legacyFd` (3) so older hosts keep working.
/// - Present flag: accepts only a single canonical base-10 `Int32 >= 3`; fails closed (`nil`) on
///   missing, malformed, stdio (`0..2`), overflow, or duplicate flags.
enum OverlayChannelFd {
  static let flag = "--overlay-fd"
  static let legacyFd: Int32 = 3

  static func resolve(arguments: [String]) -> Int32? {
    var parsed: Int32?
    var sawFlag = false
    var index = 0
    while index < arguments.count {
      let arg = arguments[index]
      if arg == "--" { break }
      let rawValue: String?
      if arg == flag {
        guard !sawFlag else { return nil }
        sawFlag = true
        guard index + 1 < arguments.count else { return nil }
        rawValue = arguments[index + 1]
        index += 2
      } else if arg.hasPrefix(flag + "=") {
        guard !sawFlag else { return nil }
        sawFlag = true
        rawValue = String(arg.dropFirst(flag.count + 1))
        index += 1
      } else {
        rawValue = nil
        index += 1
      }
      if let rawValue {
        guard let fd = parseStrictFd(rawValue) else { return nil }
        parsed = fd
      }
    }
    return sawFlag ? parsed : legacyFd
  }

  private static func parseStrictFd(_ raw: String) -> Int32? {
    guard !raw.isEmpty else { return nil }
    if raw.count > 1 && raw.first == "0" { return nil }
    guard raw.utf8.allSatisfy({ $0 >= 0x30 && $0 <= 0x39 }) else { return nil }
    guard let value = Int32(raw), value >= legacyFd else { return nil }
    return value
  }
}
