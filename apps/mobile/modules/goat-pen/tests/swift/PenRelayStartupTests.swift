import Foundation

@main
struct PenRelayStartupTests {
  static func main() {
    preloadOnlyWithoutRust()
    deferredAndOnce()
    emptyThenRetry()
    demandDuringLaunch()
    measure()
    print("PenRelayStartup tests passed")
  }

  /// No launch preloads Go's list (mobile Pen L3-A: goat-pen-rs is required).
  static func preloadOnlyWithoutRust() {
    // Mobile Pen L3-A: no launch preloads Go's list, whatever the link flag says or lacks.
    precondition(!PenRelayStartup.shouldPreloadGoRelays(nil))
    precondition(!PenRelayStartup.shouldPreloadGoRelays([:]))
    precondition(!PenRelayStartup.shouldPreloadGoRelays(["GoatPenRsLinked": false]))
    precondition(!PenRelayStartup.shouldPreloadGoRelays(["GoatPenRsLinked": true]))
  }

  static func deferredAndOnce() {
    var reads = 0
    let startup = PenRelayStartup { reads += 1; return "second\n\nfirst\n" }
    var worker: (@Sendable () -> Void)?
    startup.schedule { worker = $0 }
    precondition(startup.peek() == nil && reads == 0)
    worker!()
    startup.schedule { _ in preconditionFailure("duplicate launch work") }
    var copy = startup.peek()!
    copy.removeAll()
    precondition(startup.read() == ["second", "first"] && reads == 1)
  }

  static func emptyThenRetry() {
    var value = ""
    let startup = PenRelayStartup { value }
    startup.schedule { $0() }
    precondition(startup.peek() == nil && startup.read().isEmpty)
    value = "relay"
    precondition(startup.read() == ["relay"] && startup.peek() == ["relay"])
  }

  static func demandDuringLaunch() {
    let entered = DispatchSemaphore(value: 0)
    let release = DispatchSemaphore(value: 0)
    let completed = DispatchSemaphore(value: 0)
    let startup = PenRelayStartup {
      if !Thread.isMainThread {
        entered.signal()
        precondition(release.wait(timeout: .now() + 10) == .success)
      }
      return "relay"
    }
    startup.schedule { work in
      DispatchQueue.global(qos: .utility).async {
        work()
        completed.signal()
      }
    }
    precondition(entered.wait(timeout: .now() + 5) == .success)
    precondition(startup.peek() == nil && startup.read() == ["relay"])
    release.signal()
    precondition(completed.wait(timeout: .now() + 5) == .success)
    precondition(startup.peek() == ["relay"])
  }

  // Measure the cost of the helper itself and a separate idle serial-queue round trip.
  // This three-entry fixture excludes Go initialization, Hermes, Expo bridging and the network.
  static func measure() {
    let queue = DispatchQueue(label: "test.pen.relay")
    let done = DispatchSemaphore(value: 0)
    let startup = PenRelayStartup { "one\ntwo\nthree" }
    startup.schedule { work in queue.async { work(); done.signal() } }
    precondition(done.wait(timeout: .now() + 5) == .success)
    var peek = [UInt64](), roundTrip = [UInt64]()
    for _ in 0..<1000 {
      let start = DispatchTime.now().uptimeNanoseconds
      precondition(startup.peek()?.count == 3)
      let read = DispatchTime.now().uptimeNanoseconds
      queue.async {
        precondition(startup.read().count == 3)
        done.signal()
      }
      precondition(done.wait(timeout: .now() + 5) == .success)
      peek.append(read - start)
      roundTrip.append(DispatchTime.now().uptimeNanoseconds - read)
    }
    for (name, values) in [("peek", peek), ("queued read", roundTrip)] {
      let times = values.sorted()
      print("Swift \(name) n=1000 p50=\(times[499])ns p95=\(times[949])ns")
    }
  }
}
