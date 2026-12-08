// Human keyboard, pointer, and physical Escape detection while an agent session runs.

import CoreGraphics
import Foundation

/// Pure pointer-event filter for the listen-only tap. Every non-driver pointer event is reported
/// with its own arrival timestamp; driver-tagged events (userData == driverEventUserData) are
/// ignored so agent clicks/moves never false-trigger human-input pause.
enum PointerTap {
  /// The eventSourceUserData tag ("GOATCUA1") the GOAT driver sets on CGEvents it posts.
  static let driverEventUserData: Int64 = 0x474F_4154_4355_4131

  /// Pointer event types the tap reports as human activity.
  static let types: [CGEventType] = [
    .mouseMoved, .leftMouseDown, .rightMouseDown, .otherMouseDown, .scrollWheel,
    .leftMouseDragged, .rightMouseDragged, .otherMouseDragged,
  ]

  static func isDriverOwned(
    userData: Int64,
    sourcePid: Int64 = 0,
    isDriverPid: (Int64) -> Bool = { _ in false }
  ) -> Bool {
    userData == driverEventUserData || (sourcePid > 0 && isDriverPid(sourcePid))
  }

  /// The time to report for a tapped event of `type` that arrived at `at`, or nil.
  static func report(
    _ type: CGEventType,
    userData: Int64 = 0,
    sourcePid: Int64 = 0,
    isDriverPid: (Int64) -> Bool = { _ in false },
    at: Double
  ) -> Double? {
    guard !isDriverOwned(userData: userData, sourcePid: sourcePid, isDriverPid: isDriverPid) else {
      return nil
    }
    return types.contains(type) ? at : nil
  }
}

/// Pure physical Escape emergency-stop detector: triggers only on non-driver keyDown events
/// with virtual keyCode 53 while the session is active.
enum EscapeTap {
  static let escapeKeyCode: Int64 = 53

  static func shouldStop(
    type: CGEventType,
    keyCode: Int64,
    userData: Int64,
    sourcePid: Int64 = 0,
    isDriverPid: (Int64) -> Bool = { _ in false },
    active: Bool
  ) -> Bool {
    active && type == .keyDown && keyCode == escapeKeyCode
      && !PointerTap.isDriverOwned(
        userData: userData, sourcePid: sourcePid, isDriverPid: isDriverPid)
  }
}

/// One kind's poll of its newest event, kept free of the system so it can be tested. The system
/// keeps only each kind's newest event, so a poll reports at most one; two events of a kind within
/// one interval show as the later one.
struct PolledKind {
  static let interval = 0.025
  private var latest: Double

  /// Whatever happened before this connection is no one's concern here.
  init(newestAtStart: Double) { latest = newestAtStart }

  /// The time to report for the kind's newest event, or nil when it was already reported.
  mutating func poll(newest at: Double) -> Double? {
    // A millisecond of slack: the same event read twice must not count as a new one.
    guard at.isFinite, at > latest + 0.001 else { return nil }
    latest = at
    return at
  }
}

/// Reports activity as kind and time, and emits an immediate high-priority signal on physical Esc.
/// What the human-input watcher listens with, kept free of the system so it can be tested.
struct InputListening: Equatable {
  /// Make the listen-only event tap (pointer events, plus keyDown for physical Esc).
  let tap: Bool

  /// Only with Input Monitoring: without it, creating the tap (whatever its mask) makes macOS ask.
  static func plan(listenAccess: Bool) -> InputListening { InputListening(tap: listenAccess) }

  /// The kinds polled every PolledKind.interval once the tap was, or was not, made.
  static func polled(tapped: Bool) -> [String] { tapped ? ["keyboard"] : ["keyboard", "pointer"] }
}

/// Reports activity as kind and time, and emits an immediate high-priority signal on physical Esc.
///
/// With Input Monitoring, pointer events come one by one from a listen-only event tap, and
/// physical Esc is captured by the same tap and dispatched immediately without waiting behind
/// queued pointer events. Without it no tap is made: a listen-only tap makes macOS ask for Input
/// Monitoring even when it watches only the pointer, and GOAT's setup never asks for that grant.
/// Keyboard events are always polled every PolledKind.interval, and the pointer too when there is
/// no tap; polling asks for nothing. Nothing listens once stopped.
final class InputActivity {
  private static let keyboard: [CGEventType] = [.keyDown, .flagsChanged]
  private let report: (String, Double) -> Void
  private let onEscape: () -> Void
  private let isActive: () -> Bool
  private let isDriverPid: (Int64) -> Bool
  private(set) var escapeAvailable = false
  private let queue = DispatchQueue(label: "si.goat.goat2.computer-use.input")
  private let escapeQueue = DispatchQueue(
    label: "si.goat.goat2.computer-use.escape", qos: .userInteractive)
  private let stopLock = NSLock()
  private var tap: CFMachPort?
  private var timer: DispatchSourceTimer?
  private var polled: [(source: String, types: [CGEventType], kind: PolledKind)] = []
  private var stopped = false
  private var tapLoop: CFRunLoop?

  /// `at` is on `InputActivity.now()`'s clock, so a later writer can say how long ago it was.
  init(
    report: @escaping (_ source: String, _ at: Double) -> Void,
    isActive: @escaping () -> Bool = { false },
    isDriverPid: @escaping (Int64) -> Bool = { _ in false },
    onEscape: @escaping () -> Void = {}
  ) {
    self.report = report
    self.isActive = isActive
    self.isDriverPid = isDriverPid
    self.onEscape = onEscape
  }

  private var isStopped: Bool {
    stopLock.lock()
    defer { stopLock.unlock() }
    return stopped
  }

  /// Seconds on a clock that never steps back with the wall clock.
  static func now() -> Double { Double(DispatchTime.now().uptimeNanoseconds) / 1e9 }

  /// Stops listening; nothing is reported after it returns, and it is safe to call again.
  func stop() {
    stopLock.lock()
    stopped = true
    stopLock.unlock()
    let (activeTap, loop): (CFMachPort?, CFRunLoop?) = queue.sync {
      timer?.cancel()
      timer = nil
      let currentTap = tap
      tap = nil
      return (currentTap, tapLoop)
    }
    if let activeTap {
      CGEvent.tapEnable(tap: activeTap, enable: false)
      CFMachPortInvalidate(activeTap)
    }
    if let loop {
      CFRunLoopStop(loop)
      CFRunLoopWakeUp(loop)
    }
  }

  func start() {
    let plan = InputListening.plan(listenAccess: CGPreflightListenEventAccess())
    let tapped = plan.tap && startTap()
    let kinds: [String: [CGEventType]] = ["keyboard": Self.keyboard, "pointer": PointerTap.types]
    startPolling(InputListening.polled(tapped: tapped).compactMap { source in
      kinds[source].map { (source, $0) }
    })
  }

  // MARK: Pointer & Escape tap

  /// Called only with Input Monitoring (InputListening.plan), so Esc is always in the mask.
  private func startTap() -> Bool {
    let pointerMask = PointerTap.types.reduce(CGEventMask(0)) { $0 | (CGEventMask(1) << $1.rawValue) }
    let mask = pointerMask | (CGEventMask(1) << CGEventType.keyDown.rawValue)
    guard
      let tap = CGEvent.tapCreate(
        tap: .cgSessionEventTap, place: .tailAppendEventTap, options: .listenOnly,
        eventsOfInterest: mask,
        callback: { _, type, event, info in
          // Read only the driver tag, posting PID, and on keyDown the key code used to detect physical Esc.
          if let info {
            let userData = event.getIntegerValueField(.eventSourceUserData)
            let sourcePid = event.getIntegerValueField(.eventSourceUnixProcessID)
            let keyCode = type == .keyDown ? event.getIntegerValueField(.keyboardEventKeycode) : -1
            Unmanaged<InputActivity>.fromOpaque(info).takeUnretainedValue()
              .received(type, userData: userData, sourcePid: sourcePid, keyCode: keyCode)
          }
          return Unmanaged.passUnretained(event)
        },
        userInfo: Unmanaged.passUnretained(self).toOpaque())
    else { return false }
    queue.sync { self.tap = tap }
    escapeAvailable = true
    let thread = Thread {
      let source = CFMachPortCreateRunLoopSource(nil, tap, 0)
      let loop = CFRunLoopGetCurrent()
      if let source, let loop {
        CFRunLoopAddSource(loop, source, .commonModes)
      }
      CGEvent.tapEnable(tap: tap, enable: true)
      let alreadyStopped: Bool = self.queue.sync {
        self.tapLoop = loop
        return self.isStopped
      }
      if !alreadyStopped { CFRunLoopRun() }
      if let source, let loop {
        CFRunLoopRemoveSource(loop, source, .commonModes)
        CFRunLoopSourceInvalidate(source)
      }
      self.queue.sync {
        if self.tapLoop === loop { self.tapLoop = nil }
      }
    }
    thread.name = "si.goat.goat2.computer-use.pointer-tap"
    thread.start()
    return true
  }

  /// On the tap's thread, as each event arrives.
  private func received(
    _ type: CGEventType, userData: Int64 = 0, sourcePid: Int64 = 0, keyCode: Int64 = -1
  ) {
    // The system turns off a tap it judges slow or during secure input; listening goes on.
    if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
      let currentTap: CFMachPort? = queue.sync { self.tap }
      if !isStopped, let currentTap { CGEvent.tapEnable(tap: currentTap, enable: true) }
      return
    }
    guard !isStopped else { return }
    // Physical Esc bypasses pointer queueing so emergency stop fires immediately.
    if EscapeTap.shouldStop(
      type: type, keyCode: keyCode, userData: userData, sourcePid: sourcePid,
      isDriverPid: isDriverPid, active: isActive())
    {
      escapeQueue.async { [self] in
        guard !isStopped else { return }
        onEscape()
      }
      return
    }
    let at = Self.now()
    queue.async { [self] in
      guard !isStopped else { return }
      if let at = PointerTap.report(
        type, userData: userData, sourcePid: sourcePid, isDriverPid: isDriverPid, at: at)
      {
        report("pointer", at)
      }
    }
  }

  // MARK: Polling

  /// When the newest event of these types happened, on now()'s clock.
  private static func newest(_ types: [CGEventType], now: Double) -> Double {
    now
      - (types.map { CGEventSource.secondsSinceLastEventType(.hidSystemState, eventType: $0) }
        .min() ?? .infinity)
  }

  private func startPolling(_ kinds: [(source: String, types: [CGEventType])]) {
    queue.async { [self] in
      guard !isStopped else { return }
      let now = Self.now()
      polled = kinds.map {
        ($0.source, $0.types, PolledKind(newestAtStart: Self.newest($0.types, now: now)))
      }
      let timer = DispatchSource.makeTimerSource(queue: queue)
      timer.schedule(
        deadline: .now() + PolledKind.interval, repeating: PolledKind.interval,
        leeway: .milliseconds(5))
      timer.setEventHandler { [weak self] in self?.poll() }
      timer.resume()
      self.timer = timer
    }
  }

  private func poll() {
    guard !isStopped else { return }
    let now = Self.now()
    for index in polled.indices {
      let at = Self.newest(polled[index].types, now: now)
      if let at = polled[index].kind.poll(newest: at) { report(polled[index].source, at) }
    }
  }
}
