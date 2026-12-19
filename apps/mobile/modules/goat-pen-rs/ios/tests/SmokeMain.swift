import Foundation

// Swift 6 smoke test of the generated bindings and GoatClientCoreBridge against the real library
// (scripts/generate-bindings.sh --check). Exits non-zero on the first failed expectation.

func expect(_ condition: Bool, _ message: String) {
  if !condition {
    FileHandle.standardError.write(Data("smoke: \(message)\n".utf8))
    exit(1)
  }
}

final class Collected: @unchecked Sendable {
  private let lock = NSLock()
  private var texts: [String: String] = [:]
  private var beats: [TransportActivity] = []
  private var errors: [String] = []

  func apply(_ batch: ChangeBatch) {
    lock.lock()
    defer { lock.unlock() }
    for change in batch.changes {
      switch change {
      case let .textReplaced(_, item, _, _, _, text, _):
        texts[item.itemId] = text
      case let .textAppended(_, item, _, _, _, text, _, _):
        texts[item.itemId, default: ""] += text
      default:
        break
      }
    }
  }

  func beat(_ activity: TransportActivity) { lock.lock(); beats.append(activity); lock.unlock() }
  func fail(_ error: Error) { lock.lock(); errors.append(String(describing: error)); lock.unlock() }
  func text(_ item: String) -> String? { lock.lock(); defer { lock.unlock() }; return texts[item] }
  var beatCount: Int { lock.lock(); defer { lock.unlock() }; return beats.count }
  var errorCount: Int { lock.lock(); defer { lock.unlock() }; return errors.count }
}

func thread(_ id: String) -> StreamScope {
  .thread(key: ThreadKey(accountGeneration: 1, environmentId: "env", machineId: nil, threadId: id))
}

func append(_ item: String, _ offset: UInt64, _ text: String) -> IngestFrame {
  .textAppend(frame: TextAppendInput(
    sourceThread: "t", itemId: item, offset: offset, text: text, replace: false, streamKind: nil))
}

@main
struct SmokeMain {
  static func main() throws {
    let engine = try ClientCoreEngine(config: defaultEngineConfig())
    let collected = Collected()
    let drained = DispatchSemaphore(value: 0)
    let bridge = GoatClientCoreBridge(
      engine: engine,
      onBatch: { batch in
        collected.apply(batch)
        drained.signal()
      },
      onActivity: { collected.beat($0) },
      onError: { collected.fail($0) }
    )
    try bridge.start()

    let scope = thread("t")
    expect(try engine.openScope(scope: scope), "scope opens")
    let report = try engine.ingestBatch(scope: scope, frames: [
      .cursor(sourceThread: "t", cursor: ThreadCursor(epoch: "e1", seq: 1)),
      .log(sourceThread: "t", event: .runStarted(seq: 2, runId: "r1")),
      append("a", 0, "안녕하세요 "),
      append("a", 6, "😀!"),
    ])
    expect(report.applied == 4 && report.ignored == 0, "all frames applied: \(report)")
    expect(drained.wait(timeout: .now() + 10) == .success, "the bridge drained after the wake")
    expect(collected.text("a") == "안녕하세요 😀!", "UTF-16 offsets across Korean and emoji: \(String(describing: collected.text("a")))")
    expect(collected.beatCount == 1, "one coalesced heartbeat")

    // Errors cross the boundary as thrown Swift errors.
    let tight = EngineConfig(
      lineWindow: 600, maxIngestFrames: 1, maxDrainBytes: 1024, maxSnapshotBytes: 1024,
      activityIntervalMs: 1000, maxListeners: 1)
    let small = try ClientCoreEngine(config: tight)
    do {
      _ = try small.ingestBatch(scope: scope, frames: [append("a", 0, "1"), append("a", 1, "2")])
      expect(false, "an oversized batch throws")
    } catch let error as ClientCoreError {
      expect(error == .BatchTooLarge(frames: 2, max: 1), "BatchTooLarge: \(error)")
    }

    // The engine is Sendable: drive it from a detached task while the bridge drains on its queue.
    let done = DispatchSemaphore(value: 0)
    Task.detached {
      do {
        _ = try engine.ingestBatch(scope: scope, frames: [append("a", 9, " 끝")])
      } catch {
        collected.fail(error)
      }
      done.signal()
    }
    expect(done.wait(timeout: .now() + 10) == .success, "the detached ingest finished")
    expect(drained.wait(timeout: .now() + 10) == .success, "the second wake drained")
    expect(collected.text("a") == "안녕하세요 😀! 끝", "appended from another task")

    let window = try engine.snapshotWindow(
      scope: scope, request: WindowRequest(sourceThread: nil, after: nil, byteBudget: 4096))
    expect(window.sources.first?.newestRunId == "r1", "window sources")
    if case let .text(snapshot)? = window.entries.first {
      expect(snapshot.text == "안녕하세요 😀! 끝", "window text")
    } else {
      expect(false, "window holds the text entry")
    }

    // One drainer per engine: a second change listener is refused; a heartbeat-only bridge is fine.
    let observer = GoatClientCoreBridge(
      engine: engine, onBatch: nil, onActivity: { collected.beat($0) }, onError: { collected.fail($0) })
    try observer.start()
    do {
      _ = try engine.subscribe(listener: observer)
      expect(false, "a second change listener is refused")
    } catch let error as ClientCoreError {
      expect(error == .ChangeListenerTaken, "ChangeListenerTaken: \(error)")
    }
    observer.close()

    bridge.close()
    let stats = try engine.stats()
    expect(!stats.changeListener && stats.activityListeners == 0, "close unsubscribes: \(stats)")

    // close() racing start() never leaves a closed bridge installed as the engine's change listener.
    for round in 0..<500 {
      let racer = GoatClientCoreBridge(
        engine: engine, onBatch: { _ in }, onActivity: { _ in }, onError: { collected.fail($0) })
      DispatchQueue.concurrentPerform(iterations: 2) { lane in
        if lane == 0 { try? racer.start() } else { racer.close() }
      }
      let after = try engine.stats()
      if after.changeListener || after.activityListeners != 0 {
        // start() won the race after close(): a later close() must still clean up.
        racer.close()
        let cleaned = try engine.stats()
        expect(!cleaned.changeListener && cleaned.activityListeners == 0, "round \(round): close after a lost race")
        expect(false, "round \(round): start() published a subscription after close()")
      }
    }
    // A closed bridge refuses a wake, so the engine re-arms it instead of losing it.
    expect((try? bridge.onChangesAvailable(signal: ChangeSignal(revision: 0, pendingChanges: 1))) == nil, "closed bridge throws")
    expect(collected.errorCount == 0, "no bridge errors")
    try socketIngress()
    try conversationCache()
    try boardSmoke()
    try feedReducerConformance()
    compiledRelays()
    try wave2BatcherAndFleetSmoke()
    try PairingSmoke.run()
    try sleepIngressSmoke()
    try outboxSmoke()
    try memoryTrimSmoke()
    print("smoke: ok")
  }

  /// The engine holds the bridge only through `WeakBridgeListener`: a bridge its owner drops without close() is freed
  /// and unsubscribes in deinit (before, the engine's strong reference kept bridge and engine alive together). Memory
  /// trims reach the engine, every attached socket and the conversation cache, and change nothing a reader sees.
  static func memoryTrimSmoke() throws {
    let engine = try ClientCoreEngine(config: defaultEngineConfig())
    weak var released: GoatClientCoreBridge?
    do {
      let bridge = GoatClientCoreBridge(engine: engine, onBatch: { _ in }, onActivity: { _ in }, onError: { _ in })
      try bridge.start()
      released = bridge
      let subscribed = try engine.stats()
      expect(subscribed.changeListener && subscribed.activityListeners == 1, "bridge subscribed: \(subscribed)")
    }
    expect(released == nil, "a bridge dropped without close() is freed: the engine holds no strong reference to it")
    let unsubscribed = try engine.stats()
    expect(!unsubscribed.changeListener && unsubscribed.activityListeners == 0, "deinit unsubscribes: \(unsubscribed)")

    // The proxy forwards while the bridge lives and throws once it is gone (the engine then re-arms the wake).
    let drained = DispatchSemaphore(value: 0)
    var proxy: WeakBridgeListener?
    do {
      let bridge = GoatClientCoreBridge(
        engine: engine, onBatch: { _ in drained.signal() }, onActivity: { _ in }, onError: { _ in })
      try bridge.start()
      let forwarding = WeakBridgeListener(bridge)
      expect(forwarding.isAttached, "proxy attached")
      let scope = thread("t")
      _ = try engine.openScope(scope: scope)
      _ = try engine.ingestBatch(scope: scope, frames: [append("x", 0, "held text")])
      expect(drained.wait(timeout: .now() + 10) == .success, "the bridge drained through the proxy")
      try forwarding.onChangesAvailable(signal: ChangeSignal(revision: 0, pendingChanges: 0))
      let report = try engine.trimMemory()
      expect(report.scopes == 1 && report.pendingChanges == 0, "engine trim: \(report)")
      expect(bridge.trimMemory() != nil, "bridge trim reaches the engine")
      bridge.close()
      expect(bridge.trimMemory() == nil, "a closed bridge trims nothing")
      proxy = forwarding
    }
    expect(proxy?.isAttached == false, "the proxy never kept the bridge")
    expect((try? proxy?.onChangesAvailable(signal: ChangeSignal(revision: 0, pendingChanges: 1))) == nil, "a released bridge's proxy throws")

    // Every attached socket's engine is trimmed; a detached one is not.
    let trimIngress = NativeFrameIngress()
    for id in ["a", "b"] { trimIngress.opened(socketId: id) }
    let sockets = GoatClientCoreSockets(ingress: trimIngress, onActivity: { _, _ in }, onError: { _, _ in })
    expect(try sockets.attach(socketId: "a") && sockets.attach(socketId: "b"), "two sockets attach")
    expect(sockets.trimMemory() == 2, "both engines trimmed")
    sockets.detachAll()
    expect(sockets.trimMemory() == 0, "nothing trimmed after detach")

    // The conversation cache: nothing opened for a trim; an open cache closes idle readers and empties its -wal.
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent("goat-trim-smoke-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: directory) }
    let host = try GoatConversationCacheHost(directory: directory)
    expect(!host.trimMemory().ran, "a cache never opened is not opened by a trim")
    for i in 0..<20 {
      _ = try host.saveBaseline(scope: "s\(i)", seq: UInt64(i), payload: String(repeating: "x", count: 8192), essential: true)
    }
    _ = try host.loadBaseline(scope: "s1")
    let trim = host.trimMemory()
    expect(trim.ran && trim.closedReaders == 1 && trim.walBytesAfter == 0, "cache trim: \(trim)")
    expect((host.status()["walBytes"] as? Double) == 0, "status reports the emptied -wal")
    expect(try host.loadBaseline(scope: "s19")?.seq == 19, "data intact after the trim")
    _ = host.cache.shutdown()
  }

  /// GoatPenRs penCompiledRelays (mobile Pen L1-E): each channel answers its checked-in list, https origins in order.
  static func compiledRelays() {
    for channel in [PenChannel.release, PenChannel.dev] {
      let relays = penCompiledRelays(channel: channel)
      expect(!relays.isEmpty, "\(channel) relay list is empty")
      expect(relays.allSatisfy { $0.hasPrefix("https://") && !$0.contains("#") && !$0.contains(" ") }, "\(channel) relays: \(relays)")
    }
  }

  /// P12-9: GoatNativeControls' reader hands raw frames to one engine per socket (GoatClientCoreSockets through
  /// NativeFrameIngress); heartbeats name their socket, and nothing crosses between sockets.
  static func socketIngress() throws {
    let beats = Beats()
    let ingress = NativeFrameIngress()
    let sockets = GoatClientCoreSockets(
      ingress: ingress,
      onActivity: { socketId, activity in beats.add(socketId, activity) },
      onError: { socketId, error in beats.fail(socketId, error) }
    )
    let drainedA = Beats()
    let textA = Collected()
    expect(try !sockets.attach(socketId: "A"), "an unopened socket takes no engine")
    expect(ingress.count == 0 && sockets.engine(socketId: "A") == nil, "the refused attach left nothing behind")
    for id in ["A", "B", "C"] { ingress.opened(socketId: id) }
    expect(try sockets.attach(socketId: "A", onBatch: { batch in textA.apply(batch); drainedA.batch() }), "socket A attaches with its drainer")
    expect(try sockets.attach(socketId: "B", onBatch: { _ in }), "socket B attaches with its drainer")
    expect(try sockets.attach(socketId: "C"), "socket C attaches heartbeat-only")
    expect(try !sockets.attach(socketId: "A"), "a socket attaches once")
    expect(ingress.count == 3, "every socket registered its sink")
    let threadT = GoatClientCoreSockets.scope(from: ["accountGeneration": 1.0, "environmentId": "env", "threadId": "t"])
    let botScope = GoatClientCoreSockets.scope(from: ["accountGeneration": 1.0, "environmentId": "env", "botId": "bot"])
    expect(threadT != nil && botScope != nil, "scopes from JS dictionaries")
    expect(GoatClientCoreSockets.scope(from: ["accountGeneration": -1.0, "environmentId": "env", "threadId": "t"]) == nil, "a negative generation is refused")
    expect(GoatClientCoreSockets.scope(from: ["accountGeneration": 1.0, "environmentId": "env", "threadId": "t", "botId": "b"]) == nil, "thread or bot, not both")
    expect(try sockets.route(socketId: "A", subId: "sub-a", scope: threadT!), "A routes its subscription")
    expect(try sockets.route(socketId: "B", subId: "sub-b", scope: threadT!), "B routes its own")
    expect(try sockets.route(socketId: "C", subId: "sub-c", scope: threadT!), "C routes its own")

    func append(_ sub: String, _ offset: Int, _ text: String) -> String {
      "{\"type\":\"text_append\",\"subId\":\"\(sub)\",\"threadId\":\"t\",\"itemId\":\"a\",\"offset\":\(offset),\"text\":\"\(text)\"}"
    }
    // Host A streams: every delta stays in Rust and JS gets only A's heartbeat.
    for i in 0..<200 {
      let decision = ingress.route(socketId: "A", text: append("sub-a", i, "x"))
      expect(decision == NativeFrameDecision(deliverToJS: false, reply: nil), "A's delta \(i) is consumed: \(decision)")
    }
    expect(beats.wait { all, _ in all.contains { $0.0 == "A" } }, "A's heartbeat arrived")
    expect(!beats.all.contains { $0.0 != "A" }, "only socket A beat: \(beats.all.map { $0.0 })")
    expect(drainedA.wait { _, batches in batches > 0 }, "A's drainer got the deltas")

    // C has no drainer: nothing would draw what Rust kept, so its frames all go to JS.
    expect(ingress.route(socketId: "C", text: append("sub-c", 0, "x")) == .passthrough, "no drainer: passthrough")
    expect(try sockets.engine(socketId: "C")!.stats().rawConsumed == 0, "C consumed nothing")

    // B: handshake, negotiation and A's subscription id all pass to JS, and B's engine holds nothing of A's stream.
    let hello = "{\"type\":\"phone_hello\",\"environmentId\":\"env\",\"label\":\"Mac\",\"phoneId\":\"p\",\"hello\":{}}"
    let grant = "{\"type\":\"transport_negotiated\",\"reqId\":\"r\",\"granted\":[\"schema-binary/1\"]}"
    for frame in [hello, grant, append("sub-a", 0, "y")] {
      expect(ingress.route(socketId: "B", text: frame) == .passthrough, "B passes \(frame)")
    }
    expect(try sockets.engine(socketId: "B")!.stats().rawConsumed == 0, "B consumed nothing")
    expect(try sockets.engine(socketId: "A")!.stats().rawConsumed == 200, "A consumed its stream")

    // A gap: consumed, with the resync frame the reader sends back on A.
    let gap = ingress.route(socketId: "A", text: append("sub-a", 500, "z"))
    expect(!gap.deliverToJS && gap.reply == "{\"type\":\"resync_item\",\"subId\":\"sub-a\",\"itemId\":\"a\"}", "gap asks again: \(gap)")

    // A closes: its sink unregisters, its engine flushes and goes; B is untouched.
    ingress.closed(socketId: "A")
    expect(sockets.engine(socketId: "A") == nil && ingress.count == 2, "A released: \(ingress.count) sinks left")
    expect(drainedA.wait { _, _ in textA.text("a")?.count == 200 }, "A's last flush handed over every delta it took: \(textA.text("a")?.count ?? 0)")
    expect(ingress.route(socketId: "A", text: append("sub-a", 200, "late")) == .passthrough, "a closed socket delivers to JS")
    expect(try !sockets.attach(socketId: "A"), "a closed socket takes no new engine")
    expect(sockets.engine(socketId: "B") != nil, "B still attached")
    sockets.detachAll()
    expect(ingress.count == 0, "detachAll unregisters every socket")
    expect(beats.errors == 0, "no ingress errors")
  }
}

/// Heartbeats by socket id and drained batches, from any queue.
final class Beats: @unchecked Sendable {
  private let condition = NSCondition()
  private var beats: [(String, TransportActivity)] = []
  private var failures = 0
  private var drained = 0

  private func change(_ body: () -> Void) {
    condition.lock()
    body()
    condition.broadcast()
    condition.unlock()
  }

  func add(_ socketId: String, _ activity: TransportActivity) { change { beats.append((socketId, activity)) } }
  func fail(_ socketId: String, _ error: Error) { change { failures += 1 } }
  func batch() { change { drained += 1 } }
  var all: [(String, TransportActivity)] { condition.lock(); defer { condition.unlock() }; return beats }
  var errors: Int { condition.lock(); defer { condition.unlock() }; return failures }

  /// Waits at most 10 s for `ready` (heartbeats, drained batches) to hold; every add wakes it.
  func wait(_ ready: ([(String, TransportActivity)], Int) -> Bool) -> Bool {
    let deadline = Date().addingTimeInterval(10)
    condition.lock()
    defer { condition.unlock() }
    while !ready(beats, drained) {
      if !condition.wait(until: deadline) { return ready(beats, drained) }
    }
    return true
  }
}
