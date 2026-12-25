// A wall-clock limit for each Accessibility request to another app.
//
// The request runs on a worker, and the caller stops waiting at the limit. A worker stuck in a hung app
// cannot be cancelled, so it is counted as abandoned until it returns. Too many of them for one app, or in
// total, refuse further requests at once, so a hung app cannot use up the helper's threads.

import ApplicationServices
import Foundation

enum AXWatchdogError: Error, Equatable {
  case axIpcTimeout(op: String, timeoutMs: Int)
  case axWorkerSaturated
}

final class AXWatchdog {
  struct Stats: Equatable {
    let timedOutCalls: UInt64
    let inFlightAbandoned: Int
    let saturatedPidCount: Int

    func toDictionary() -> [String: Any] {
      [
        "timedOutCalls": timedOutCalls,
        "inFlightAbandoned": inFlightAbandoned,
        "saturatedPidCount": saturatedPidCount,
      ]
    }
  }

  static let defaultTimeoutMs = 1_500
  static let maxTimeoutMs = 5_000
  static let maxAbandonedPerPid = 3
  static let maxTotalAbandoned = 16
  static let shared = AXWatchdog()

  /// One request. Every field is read and written under the watchdog's lock.
  private final class Slot<T> {
    var value: T?
    var abandoned = false
  }

  private let lock = NSLock()
  private let workers = DispatchQueue(
    label: "goat.ax-watchdog", qos: .userInitiated, attributes: .concurrent)
  private var abandonedByPid: [Int32: Int] = [:]
  private var abandonedTotal = 0
  private var timeouts: UInt64 = 0

  static func clampedTimeout(_ timeoutMs: Int) -> Int { min(max(timeoutMs, 1), maxTimeoutMs) }

  /// Runs work on a worker for at most timeoutMs. A result that comes later is dropped, so work must return
  /// what it read and never write to the caller's variables.
  func call<T>(
    pid: Int32, op: String, timeoutMs: Int = defaultTimeoutMs, work: @escaping () -> T
  ) -> Result<T, AXWatchdogError> {
    let limit = Self.clampedTimeout(timeoutMs)
    let slot = Slot<T>()
    let done = DispatchSemaphore(value: 0)
    lock.lock()
    guard abandonedTotal < Self.maxTotalAbandoned,
      abandonedByPid[pid, default: 0] < Self.maxAbandonedPerPid
    else {
      lock.unlock()
      return .failure(.axWorkerSaturated)
    }
    lock.unlock()
    workers.async { [self] in
      let value = work()
      lock.lock()
      if slot.abandoned { returned(pid) } else { slot.value = value }
      lock.unlock()
      done.signal()
    }
    _ = done.wait(timeout: .now() + .milliseconds(limit))
    lock.lock()
    defer { lock.unlock() }
    if let value = slot.value { return .success(value) }
    slot.abandoned = true
    abandonedTotal += 1
    abandonedByPid[pid, default: 0] += 1
    timeouts += 1
    return .failure(.axIpcTimeout(op: op, timeoutMs: limit))
  }

  /// An abandoned worker came back. Called under the lock.
  private func returned(_ pid: Int32) {
    abandonedTotal = max(0, abandonedTotal - 1)
    let left = max(0, abandonedByPid[pid, default: 0] - 1)
    abandonedByPid[pid] = left == 0 ? nil : left
  }

  func stats() -> Stats {
    lock.lock()
    defer { lock.unlock() }
    return Stats(
      timedOutCalls: timeouts, inFlightAbandoned: abandonedTotal,
      saturatedPidCount: abandonedByPid.values.filter { $0 >= Self.maxAbandonedPerPid }.count)
  }
}

/// The system's Accessibility requests under the watchdog. A request that ran out of time, or was refused
/// because too many are stuck, reads as cannotComplete: callers must treat it as unknown, never as absent.
enum AXIPC {
  /// The system's own limit ends first where it works, which leaves no abandoned worker behind.
  private static let messagingShare = 0.9

  private static func run<T>(
    _ element: AXUIElement, _ op: String, _ nothing: T, timeoutMs: Int = AXWatchdog.defaultTimeoutMs,
    _ work: @escaping () -> (AXError, T)
  ) -> (AXError, T) {
    var pid: pid_t = 0
    _ = AXUIElementGetPid(element, &pid)
    let result = AXWatchdog.shared.call(pid: pid, op: op, timeoutMs: timeoutMs) { () -> (AXError, T) in
      limitMessaging(element, timeoutMs: timeoutMs)
      return work()
    }
    switch result {
    case .success(let answer): return answer
    case .failure: return (.cannotComplete, nothing)
    }
  }

  static func limitMessaging(_ element: AXUIElement, timeoutMs: Int = AXWatchdog.defaultTimeoutMs) {
    _ = AXUIElementSetMessagingTimeout(
      element, Float(Double(AXWatchdog.clampedTimeout(timeoutMs)) * messagingShare / 1_000))
  }

  static func copy(
    _ element: AXUIElement, _ name: String, _ value: inout CFTypeRef?,
    timeoutMs: Int = AXWatchdog.defaultTimeoutMs
  ) -> AXError {
    let (error, read) = run(element, name, CFTypeRef?.none, timeoutMs: timeoutMs) {
      var out: CFTypeRef?
      let error = AXUIElementCopyAttributeValue(element, name as CFString, &out)
      return (error, out)
    }
    value = read
    return error
  }

  static func isSettable(
    _ element: AXUIElement, _ name: String, timeoutMs: Int = AXWatchdog.defaultTimeoutMs
  ) -> Bool {
    let (error, settable) = run(element, name, false, timeoutMs: timeoutMs) {
      var out: DarwinBoolean = false
      let error = AXUIElementIsAttributeSettable(element, name as CFString, &out)
      return (error, out.boolValue)
    }
    return error == .success && settable
  }

  static func set(
    _ element: AXUIElement, _ name: String, _ value: CFTypeRef,
    timeoutMs: Int = AXWatchdog.defaultTimeoutMs
  ) -> AXError {
    run(element, name, (), timeoutMs: timeoutMs) {
      (AXUIElementSetAttributeValue(element, name as CFString, value), ())
    }.0
  }

  static func copyParameterized(
    _ element: AXUIElement, _ name: String, _ parameter: CFTypeRef, _ value: inout CFTypeRef?
  ) -> AXError {
    let (error, read) = run(element, name, CFTypeRef?.none) {
      var out: CFTypeRef?
      let error = AXUIElementCopyParameterizedAttributeValue(
        element, name as CFString, parameter, &out)
      return (error, out)
    }
    value = read
    return error
  }

  static func count(_ element: AXUIElement, _ name: String, _ count: inout CFIndex) -> AXError {
    let (error, read) = run(element, name, CFIndex(0)) {
      var out: CFIndex = 0
      let error = AXUIElementGetAttributeValueCount(element, name as CFString, &out)
      return (error, out)
    }
    count = read
    return error
  }

  static func copyValues(
    _ element: AXUIElement, _ name: String, max: Int, _ values: inout CFArray?
  ) -> AXError {
    let (error, read) = run(element, name, CFArray?.none) {
      var out: CFArray?
      let error = AXUIElementCopyAttributeValues(element, name as CFString, 0, max, &out)
      return (error, out)
    }
    values = read
    return error
  }

  static func element(_ app: AXUIElement, at point: CGPoint, _ found: inout AXUIElement?) -> AXError {
    let (error, read) = run(app, "AXElementAtPosition", AXUIElement?.none) {
      var out: AXUIElement?
      let error = AXUIElementCopyElementAtPosition(app, Float(point.x), Float(point.y), &out)
      return (error, out)
    }
    found = read
    return error
  }

  static func perform(_ element: AXUIElement, _ action: String) -> AXError {
    run(element, action, ()) { (AXUIElementPerformAction(element, action as CFString), ()) }.0
  }
}
