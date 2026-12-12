import Foundation
import Network

// Standalone tests for InboundBatcher, NativeFrameIngress and PenLANDiscovery (compiled with swiftc by run.sh; no Expo,
// no device).

var failures = 0
func check(_ cond: @autoclosure () -> Bool, _ message: String, file: StaticString = #file, line: UInt = #line) {
  if !cond() {
    failures += 1
    print("FAIL \(line): \(message)")
  }
}

/// A fake clock and a manual scheduler: nothing runs until the test fires it.
final class Manual {
  var now: UInt64 = 1_000_000_000
  var scheduled: [(delay: UInt64, work: () -> Void, cancelled: Bool)] = []
  var delivered: [(key: String, frames: [String])] = []
  lazy var batcher = InboundBatcher<String, String>(
    now: { [unowned self] in self.now },
    schedule: { [unowned self] delay, work in
      self.scheduled.append((delay, work, false))
      let i = self.scheduled.count - 1
      return { [unowned self] in self.scheduled[i].cancelled = true }
    },
    deliver: { [unowned self] key, frames in self.delivered.append((key, frames)) }
  )
  func fire() {
    let due = scheduled.enumerated().filter { !$0.element.cancelled }
    scheduled = scheduled.map { ($0.delay, $0.work, true) }
    for (_, s) in due { s.work() }
  }
  func pendingTimers() -> [UInt64] { scheduled.filter { !$0.cancelled }.map { $0.delay } }
  var flat: [String] { delivered.flatMap { $0.frames } }
}

func testDefaults() {
  let m = Manual()
  // The Android twin (InboundBatcher.kt) and GoatPenModule's comments say 2 ms; a 16 ms default held every burst frame
  // after the first for up to 16 ms.
  check(m.batcher.windowNs == 2_000_000, "window is 2 ms, got \(m.batcher.windowNs)")
  check(m.batcher.maxFrames == 64, "frame cap 64")
  check(m.batcher.maxBytes == 256 * 1024, "byte cap 256 KiB")
}

func testIdleFrameGoesAtOnce() {
  let m = Manual()
  m.batcher.enqueue("s", "a", bytes: 1)
  check(m.delivered.count == 1 && m.delivered[0].frames == ["a"], "first frame delivered at once")
  check(m.pendingTimers().isEmpty, "no timer for an idle frame")
  m.now += 2_000_000
  m.batcher.enqueue("s", "b", bytes: 1)
  check(m.delivered.count == 2 && m.delivered[1].frames == ["b"], "a frame after a full idle window goes at once")
}

func testBurstWaitsTheWindowAndKeepsOrder() {
  let m = Manual()
  m.batcher.enqueue("s", "a", bytes: 1)
  m.now += 500_000
  m.batcher.enqueue("s", "b", bytes: 1)
  m.now += 500_000
  m.batcher.enqueue("s", "c", bytes: 1)
  check(m.delivered.count == 1, "burst frames are held")
  check(m.pendingTimers() == [2_000_000], "one 2 ms timer for the burst, got \(m.pendingTimers())")
  m.fire()
  check(m.delivered.count == 2 && m.delivered[1].frames == ["b", "c"], "burst delivered together in order")
  // Within the window of that delivery, the next frame is held again.
  m.now += 100_000
  m.batcher.enqueue("s", "d", bytes: 1)
  check(m.delivered.count == 2, "a frame right after a burst delivery is held")
  m.fire()
  check(m.flat == ["a", "b", "c", "d"], "order kept across deliveries: \(m.flat)")
}

func testCaps() {
  let m = Manual()
  m.batcher.enqueue("s", "first", bytes: 1)
  for i in 0..<64 { m.batcher.enqueue("s", "f\(i)", bytes: 1) }
  check(m.delivered.count == 2 && m.delivered[1].frames.count == 64, "64 held frames go at once")
  check(m.pendingTimers().isEmpty, "the cap flush cancels the timer")
  let n = Manual()
  n.batcher.enqueue("s", "first", bytes: 1)
  n.batcher.enqueue("s", "big1", bytes: 200 * 1024)
  check(n.delivered.count == 1, "under 256 KiB is held")
  n.batcher.enqueue("s", "big2", bytes: 56 * 1024)
  check(n.delivered.count == 2 && n.delivered[1].frames == ["big1", "big2"], "256 KiB held goes at once")
  // A long burst: no delivery exceeds the frame cap and the order holds.
  let o = Manual()
  var sent: [String] = []
  for i in 0..<300 {
    let f = "x\(i)"
    sent.append(f)
    o.batcher.enqueue("s", f, bytes: 10)
    o.now += 1_000
  }
  o.fire()
  check(o.flat == sent, "300-frame burst keeps order")
  check(o.delivered.allSatisfy { $0.frames.count <= 64 }, "no delivery over 64 frames")
}

func testStreamsAreSeparate() {
  let m = Manual()
  m.batcher.enqueue("a", "a1", bytes: 1)
  m.batcher.enqueue("b", "b1", bytes: 1)
  check(m.delivered.count == 2, "each stream's first frame goes at once")
  m.batcher.enqueue("a", "a2", bytes: 1)
  m.batcher.enqueue("b", "b2", bytes: 1)
  check(m.pendingTimers().count == 2, "one timer per stream")
  m.fire()
  check(m.delivered.map { $0.frames }.contains(["a2"]) && m.delivered.map { $0.frames }.contains(["b2"]), "streams flush separately")
}

func testFinishDropReset() {
  let m = Manual()
  m.batcher.enqueue("s", "a", bytes: 1)
  m.batcher.enqueue("s", "b", bytes: 1)
  m.batcher.finish("s")
  check(m.flat == ["a", "b"], "finish delivers what is held")
  check(m.pendingTimers().isEmpty, "finish cancels the timer")
  m.batcher.enqueue("s", "c", bytes: 1)
  check(m.flat == ["a", "b", "c"], "after finish the stream starts idle")
  m.batcher.enqueue("s", "d", bytes: 1)
  m.batcher.drop("s")
  check(m.flat == ["a", "b", "c"] && m.pendingTimers().isEmpty, "drop discards and cancels")
  m.batcher.enqueue("t", "e", bytes: 1)
  m.batcher.enqueue("t", "f", bytes: 1)
  m.batcher.reset()
  m.fire()
  check(m.flat == ["a", "b", "c", "e"], "reset discards every stream: \(m.flat)")
}

/// A sink that records what it saw and answers with `decide`.
final class RecordingSink: NativeFrameSink, @unchecked Sendable {
  let decide: (String) -> NativeFrameDecision
  var seen: [String] = []
  var closed: [String] = []
  init(_ decide: @escaping (String) -> NativeFrameDecision) { self.decide = decide }
  func ingest(socketId: String, text: String) -> NativeFrameDecision {
    seen.append("\(socketId):\(text)")
    return decide(text)
  }
  func socketClosed(socketId: String) { closed.append(socketId) }
}

func testNativeFrameIngress() {
  let ingress = NativeFrameIngress()
  check(ingress.route(socketId: "s", text: "frame") == .passthrough, "no sink: every frame goes to JS")
  ingress.closed(socketId: "s")

  let a = RecordingSink { _ in NativeFrameDecision(deliverToJS: false, reply: "resync") }
  let b = RecordingSink { _ in .passthrough }
  check(!ingress.register(socketId: "a", sink: a), "a socket that never opened takes no sink")
  ingress.opened(socketId: "a")
  ingress.opened(socketId: "b")
  check(ingress.register(socketId: "a", sink: a) && ingress.register(socketId: "b", sink: b), "two sockets register")
  check(ingress.register(socketId: "a", sink: a), "the same sink again is fine")
  check(!ingress.register(socketId: "a", sink: b), "another sink for a held socket is refused")
  check(ingress.route(socketId: "a", text: "1") == NativeFrameDecision(deliverToJS: false, reply: "resync"), "a's sink decides a's frame")
  check(ingress.route(socketId: "b", text: "2") == .passthrough, "b's sink decides b's frame")
  check(ingress.route(socketId: "c", text: "3") == .passthrough, "a socket without a sink delivers")
  check(a.seen == ["a:1"] && b.seen == ["b:2"], "each socket asks only its own sink: \(a.seen) \(b.seen)")

  ingress.closed(socketId: "a")
  ingress.closed(socketId: "a")
  check(a.closed == ["a"], "close tells the sink once: \(a.closed)")
  check(ingress.route(socketId: "a", text: "late") == .passthrough && a.seen == ["a:1"], "a closed socket's sink is gone")
  check(!ingress.register(socketId: "a", sink: a), "a closed socket takes no sink (nothing would release it)")
  check(ingress.unregister(socketId: "b") && !ingress.unregister(socketId: "b") && ingress.count == 0, "unregister")
}

func testDiscoveryHelpers() {
  let node = "abcdefghijklmnopqrstuvwxyz"
  check(PenLANDiscovery.directNode(serviceName: node, txt: ["node": node, "caps": "direct,relay"]) == node, "direct node accepted")
  check(PenLANDiscovery.directNode(serviceName: node, txt: ["node": node, "caps": "relay"]) == nil, "relay-only node ignored")
  check(PenLANDiscovery.directNode(serviceName: node, txt: ["node": "other", "caps": "direct"]) == nil, "mismatched node ignored")
  check(PenLANDiscovery.directNode(serviceName: node, txt: [:]) == nil, "no TXT ignored")
  let v4 = NWEndpoint.hostPort(host: .ipv4(IPv4Address("192.168.1.20")!), port: 47021)
  check(PenLANDiscovery.hostPort(v4) == "192.168.1.20:47021", "IPv4 endpoint: \(PenLANDiscovery.hostPort(v4) ?? "nil")")
  let v6 = NWEndpoint.hostPort(host: .ipv6(IPv6Address("fd7a:115c:a1e0::1")!), port: 47022)
  check(PenLANDiscovery.hostPort(v6) == "[fd7a:115c:a1e0::1]:47022", "IPv6 endpoint: \(PenLANDiscovery.hostPort(v6) ?? "nil")")
  check(PenLANDiscovery.hostPort(.hostPort(host: .name("mac.local", nil), port: 1)) == nil, "a name is not an address")
  check(PenLANDiscovery.hostPort(nil) == nil, "no endpoint")
}

func testDiscoveryPermissionAndAddresses() {
  check(PenLANDiscovery.isPolicyDenied(.dns(-65570)), "PolicyDenied (-65570) is the Local Network permission")
  check(!PenLANDiscovery.isPolicyDenied(.dns(-65555)), "NoAuth (-65555) is not the permission")
  check(!PenLANDiscovery.isPolicyDenied(.posix(.ECONNREFUSED)), "a refused connection is not the permission")
  func endpoint(_ host: NWEndpoint.Host, _ port: UInt16) -> NWEndpoint { .hostPort(host: host, port: NWEndpoint.Port(rawValue: port)!) }
  check(PenLANDiscovery.usableHostPort(endpoint(.ipv4(IPv4Address("192.168.1.20")!), 47021)) == "192.168.1.20:47021", "a private IPv4 address is usable")
  check(PenLANDiscovery.usableHostPort(endpoint(.ipv4(IPv4Address("169.254.3.4")!), 47021)) == nil, "IPv4 link-local is not")
  check(PenLANDiscovery.usableHostPort(endpoint(.ipv6(IPv6Address("fe80::1")!), 47021)) == nil, "IPv6 link-local is not")
  check(PenLANDiscovery.usableHostPort(endpoint(.ipv6(IPv6Address("fd7a:115c:a1e0::1")!), 47022)) == "[fd7a:115c:a1e0::1]:47022", "an IPv6 ULA is usable")
  check(PenLANDiscovery.usableHostPort(endpoint(.ipv6(IPv6Address("2001:db8::1")!), 47021)) == nil, "a global IPv6 address is dropped by Go, so it is not usable")
  if let zoned = IPv6Address("fd00::1%lo0") {
    check(zoned.interface == nil || PenLANDiscovery.usableHostPort(endpoint(.ipv6(zoned), 1)) == nil, "a zoned address is not usable")
  }
}

func testDiscoveryStatusEventsAndPathChange() {
  /// Polls cond for at most seconds (the run loop turns between reads); no fixed wait stands in for an event.
  func waitUntil(_ seconds: Double, _ cond: () -> Bool) -> Bool {
    let deadline = Date().addingTimeInterval(seconds)
    while Date() < deadline {
      if cond() { return true }
      RunLoop.current.run(until: Date().addingTimeInterval(0.01))
    }
    return cond()
  }
  let discovery = PenLANDiscovery(defaults: UserDefaults(suiteName: "pen-lan-test-status")!, browseWindow: .milliseconds(300), candidateDebounce: .milliseconds(200))
  let initial = discovery.status(for: "n1")
  check(initial["permission"] as? String == "unknown" && initial["browsing"] as? Bool == false && initial["resolved"] as? Bool == false && initial["lastResult"] as? String == "", "a fresh discovery knows nothing: \(initial)")
  let lock = NSLock()
  var emitted: [String] = []
  discovery.onCandidate = { node in lock.lock(); emitted.append(node); lock.unlock() }
  discovery.onQueue {
    discovery.recordAddress("n1", "192.168.1.20:47021")
    discovery.recordAddress("n1", "192.168.1.21:47021")
    discovery.recordAddress("n2", "192.168.1.30:47021")
  }
  let snapshot = { () -> [String] in lock.lock(); defer { lock.unlock() }; return emitted }
  check(waitUntil(3) { snapshot().count >= 2 }, "the debounced events arrived")
  check(snapshot().sorted() == ["n1", "n2"], "one debounced event per node with a new address: \(snapshot())")
  // The same address for n1 schedules nothing; a new node's event, scheduled after it on the same serial queue with the
  // same debounce, marks the point by which an n1 event would have arrived.
  discovery.onQueue {
    discovery.recordAddress("n1", "192.168.1.21:47021")
    discovery.recordAddress("n3", "192.168.1.40:47021")
  }
  check(waitUntil(3) { snapshot().contains("n3") }, "the marker event arrived")
  check(snapshot().filter { $0 == "n1" }.count == 1, "the same address again sends nothing: \(snapshot())")
  let resolved = discovery.status(for: "n1")
  check(resolved["resolved"] as? Bool == true && resolved["lastResult"] as? String == "resolved", "status after a resolution: \(resolved)")

  // The first path only seeds; the same path keeps the addresses; a new path drops them.
  discovery.networkChanged(summary: "satisfied|wifi|wifi:en0")
  discovery.networkChanged(summary: "satisfied|wifi|wifi:en0")
  check(discovery.candidates(for: "n1") == "192.168.1.21:47021", "the same path keeps the address")
  discovery.networkChanged(summary: "satisfied|cellular|cellular:pdp_ip0")
  check(discovery.candidates(for: "n1") == "", "a new path drops the addresses")
  check(discovery.status(for: "n1")["lastResult"] as? String == "", "and what the last resolution found")

  // A browse runs for a bounded window, then stops; pause stops it at once.
  discovery.start()
  check(waitUntil(3) { discovery.status(for: "n1")["browsing"] as? Bool == true }, "browsing after start")
  check(waitUntil(3) { discovery.status(for: "n1")["browsing"] as? Bool == false }, "the browse window ended")
  discovery.start()
  check(waitUntil(3) { discovery.status(for: "n1")["browsing"] as? Bool == true }, "browsing again")
  discovery.pause()
  check(discovery.status(for: "n1")["browsing"] as? Bool == false, "paused in the background")
  // Paused: a path change drops the addresses but does not browse in the background.
  discovery.networkChanged(summary: "satisfied|wifi|wifi:en1")
  check(discovery.status(for: "n1")["browsing"] as? Bool == false, "no browse while paused")
  // In the foreground with the window over, a path change still browses the new network.
  discovery.start()
  check(waitUntil(3) { discovery.status(for: "n1")["browsing"] as? Bool == false }, "the window ended again")
  discovery.networkChanged(summary: "satisfied|wifi|wifi:en0")
  check(discovery.status(for: "n1")["browsing"] as? Bool == true, "a path change after the window browses the new network")
  discovery.stop()
}

/// pause() and networkChanged(summary:) are called on the main thread (app lifecycle, path monitor): they must hand
/// their work to the discovery queue and return while that queue is busy, and a later call on the queue sees it.
func testPauseAndPathChangeDoNotWaitForTheQueue() {
  func waitUntil(_ seconds: Double, _ cond: () -> Bool) -> Bool {
    let deadline = Date().addingTimeInterval(seconds)
    while Date() < deadline {
      if cond() { return true }
      RunLoop.current.run(until: Date().addingTimeInterval(0.01))
    }
    return cond()
  }
  /// Holds the discovery queue with a work item, proves it runs, then times call on another thread. Returns whether
  /// call returned before the queue was released (bounded at 2 s; a queue.sync waits for the release instead).
  func returnsWhileQueueBusy(_ discovery: PenLANDiscovery, _ call: @escaping () -> Void) -> Bool {
    let blockerRunning = DispatchSemaphore(value: 0)
    let release = DispatchSemaphore(value: 0)
    let returned = DispatchSemaphore(value: 0)
    DispatchQueue.global().async {
      discovery.onQueue {
        blockerRunning.signal()
        release.wait()
      }
    }
    guard blockerRunning.wait(timeout: .now() + 10) == .success else {
      release.signal()
      return false
    }
    DispatchQueue.global().async {
      call()
      returned.signal()
    }
    let prompt = returned.wait(timeout: .now() + 2) == .success
    release.signal()
    if !prompt { _ = returned.wait(timeout: .now() + 10) }
    discovery.onQueue {}
    return prompt
  }

  let discovery = PenLANDiscovery(defaults: UserDefaults(suiteName: "pen-lan-test-async")!, browseWindow: .seconds(30))
  discovery.networkChanged(summary: "satisfied|wifi|wifi:en0")
  discovery.onQueue { discovery.recordAddress("n1", "192.168.1.20:47021") }
  check(returnsWhileQueueBusy(discovery) { discovery.networkChanged(summary: "satisfied|cellular|cellular:pdp_ip0") },
    "networkChanged returns while the discovery queue is busy")
  check(discovery.candidates(for: "n1") == "", "the path change applied once the queue ran it")

  discovery.start()
  check(waitUntil(3) { discovery.status(for: "n1")["browsing"] as? Bool == true }, "browsing after start")
  check(returnsWhileQueueBusy(discovery) { discovery.pause() }, "pause returns while the discovery queue is busy")
  check(discovery.status(for: "n1")["browsing"] as? Bool == false, "the pause applied once the queue ran it")
  // Queue order holds: a path change right after pause still finds the discovery paused and does not browse.
  discovery.networkChanged(summary: "satisfied|wifi|wifi:en1")
  check(discovery.status(for: "n1")["browsing"] as? Bool == false, "no browse after pause and a path change")
  discovery.stop()
}

/// Real dispatch queue, real clock: how long a burst's second frame waits for JS with an 8 ms and a 2 ms window.
func measureBurstLatency(windowNs: UInt64) -> (idle: Double, burstMax: Double) {
  let queue = DispatchQueue(label: "measure")
  var sentAt: [String: UInt64] = [:]
  var lat: [String: Double] = [:]
  let done = DispatchSemaphore(value: 0)
  var batcher: InboundBatcher<String, String>!
  queue.sync {
    batcher = InboundBatcher<String, String>(windowNs: windowNs, schedule: InboundBatcher<String, String>.dispatch(on: queue)) { _, frames in
      let t = DispatchTime.now().uptimeNanoseconds
      for f in frames { lat[f] = Double(t - sentAt[f]!) / 1e6 }
      if lat.count == 3 { done.signal() }
    }
  }
  for f in ["idle", "burst1", "burst2"] {
    queue.sync {
      sentAt[f] = DispatchTime.now().uptimeNanoseconds
      batcher.enqueue("s", f, bytes: 10)
    }
  }
  _ = done.wait(timeout: .now() + 5)
  return queue.sync { (lat["idle"] ?? -1, max(lat["burst1"] ?? -1, lat["burst2"] ?? -1)) }
}

func liveBrowse(node: String) {
  let discovery = PenLANDiscovery(defaults: UserDefaults(suiteName: "pen-lan-test")!)
  discovery.start()
  let deadline = Date().addingTimeInterval(8)
  var found = ""
  while Date() < deadline {
    found = discovery.candidates(for: node)
    if !found.isEmpty { break }
    Thread.sleep(forTimeInterval: 0.05)
  }
  check(!found.isEmpty, "live browse found no address for \(node)")
  print("live browse: \(node) -> \(found.isEmpty ? "(none)" : found)")
  discovery.stop()
}

testDefaults()
testIdleFrameGoesAtOnce()
testBurstWaitsTheWindowAndKeepsOrder()
testCaps()
testStreamsAreSeparate()
testFinishDropReset()
testNativeFrameIngress()
testDiscoveryHelpers()
testDiscoveryPermissionAndAddresses()
testDiscoveryStatusEventsAndPathChange()
testPauseAndPathChangeDoNotWaitForTheQueue()
if ProcessInfo.processInfo.environment["PEN_MEASURE"] == "1" {
  for window: UInt64 in [8_000_000, 2_000_000] {
    var idle: [Double] = [], burst: [Double] = []
    for _ in 0..<50 {
      let r = measureBurstLatency(windowNs: window)
      idle.append(r.idle)
      burst.append(r.burstMax)
    }
    idle.sort(); burst.sort()
    print(String(format: "window %.0f ms: idle frame median %.3f ms; burst frame median %.3f ms, p90 %.3f ms",
      Double(window) / 1e6, idle[25], burst[25], burst[45]))
  }
}
if let node = ProcessInfo.processInfo.environment["PEN_LIVE_NODE"] { liveBrowse(node: node) }
if failures > 0 {
  print("\(failures) failure(s)")
  exit(1)
}
print("ok")
