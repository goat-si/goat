import Foundation

@main
enum AXWatchdogTests {
  static var failed = false

  static func check(_ name: String, _ condition: Bool) {
    print(condition ? "ok   \(name)" : "FAIL \(name)")
    if !condition { failed = true }
  }

  /// Starts a request that hangs until gate opens, and proves its worker had started before the limit ends.
  static func hang(_ dog: AXWatchdog, pid: Int32, gate: DispatchSemaphore) -> Bool {
    let started = DispatchSemaphore(value: 0)
    let result = dog.call(pid: pid, op: "AXValue", timeoutMs: 40) { () -> Int in
      started.signal()
      gate.wait()
      return 1
    }
    return started.wait(timeout: .now() + 10) == .success
      && result == .failure(.axIpcTimeout(op: "AXValue", timeoutMs: 40))
  }

  static func settles(_ dog: AXWatchdog, abandoned: Int) -> Bool {
    let end = Date().addingTimeInterval(10)
    while dog.stats().inFlightAbandoned != abandoned {
      if Date() > end { return false }
      usleep(2_000)
    }
    return true
  }

  static func main() {
    let dog = AXWatchdog()
    check("a quick request returns its value", dog.call(pid: 1, op: "a") { 7 } == .success(7))
    check("a quick request abandons nothing", dog.stats().inFlightAbandoned == 0)
    check("the limit is capped", AXWatchdog.clampedTimeout(60_000) == AXWatchdog.maxTimeoutMs)

    let gate = DispatchSemaphore(value: 0)
    for n in 1...3 { check("hung request \(n) times out", hang(dog, pid: 5, gate: gate)) }
    check(
      "three abandoned requests saturate one app",
      dog.stats() == .init(timedOutCalls: 3, inFlightAbandoned: 3, saturatedPidCount: 1))
    var ran = false
    check(
      "a saturated app is refused without running",
      dog.call(pid: 5, op: "b") { ran = true } .isSaturated && !ran)
    check("another app still answers", dog.call(pid: 6, op: "c") { 2 } == .success(2))
    gate.signal()
    check("a late return is counted back", settles(dog, abandoned: 2))
    check("the app answers again", dog.call(pid: 5, op: "d") { 3 } == .success(3))
    gate.signal()
    gate.signal()
    check("all late returns are counted back", settles(dog, abandoned: 0))
    check("no app stays saturated", dog.stats().saturatedPidCount == 0)

    let full = AXWatchdog()
    let all = DispatchSemaphore(value: 0)
    var hung = true
    for n in 0..<16 { hung = hang(full, pid: Int32(100 + n), gate: all) && hung }
    check("sixteen apps can hang", hung)
    check("sixteen abandoned requests refuse every app", full.call(pid: 1, op: "e") { 1 }.isSaturated)
    for _ in 0..<16 { all.signal() }
    check("the total drains", settles(full, abandoned: 0))
    exit(failed ? 1 : 0)
  }
}

extension Result where Failure == AXWatchdogError {
  var isSaturated: Bool {
    if case .failure(.axWorkerSaturated) = self { return true }
    return false
  }
}
