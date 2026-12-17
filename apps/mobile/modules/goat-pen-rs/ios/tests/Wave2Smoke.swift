import Foundation

/// Swift 6 smoke proof for Wave 2 native wiring (`FrameBatcherHandle`, `FleetProjectorHandle`,
/// `GoatFleetBridge`, and `GoatPenFramePipeline` + `NativeSuspension` background quiesce) against the
/// real compiled `libgoat2_client_ffi.dylib`.
extension SmokeMain {
  static func wave2BatcherAndFleetSmoke() throws {
    // 1. GoatPenFramePipeline end-to-end: 0 ms idle fast-path, 1,000 burst frames -> 17 batches,
    //    FIFO barrier flush, 50/50 unchanged fleet_delta heartbeats suppressed, partial 25 -> 2 delta
    //    filtering, tail flush strictly before close, and NativeSuspension background quiesce.
    final class Capture: @unchecked Sendable {
      private let lock = NSLock()
      var events: [(String, UInt64, [String])] = []
      var closes: [String] = []
      var order: [String] = []
      func push(_ sid: String, _ gen: UInt64, _ frames: [String]) {
        lock.lock()
        events.append((sid, gen, frames))
        order.append("batch:\(frames.count)")
        lock.unlock()
      }
      func close(_ sid: String) {
        lock.lock()
        closes.append(sid)
        order.append("close:\(sid)")
        lock.unlock()
      }
      func totalFrames() -> Int {
        lock.lock()
        defer { lock.unlock() }
        return events.reduce(0) { $0 + $1.2.count }
      }
      func batchCount() -> Int {
        lock.lock()
        defer { lock.unlock() }
        return events.count
      }
      func snapshotOrder() -> [String] {
        lock.lock()
        defer { lock.unlock() }
        return order
      }
    }

    final class FakeClock: @unchecked Sendable {
      private let lock = NSLock()
      private var ms: UInt64 = 1_000
      func now() -> UInt64 { lock.lock(); defer { lock.unlock() }; return ms }
      func advance(_ delta: UInt64) { lock.lock(); ms &+= delta; lock.unlock() }
    }

    let clock = FakeClock()
    let capture = Capture()
    let suspension = NativeSuspension()
    let pipeline = GoatPenFramePipeline(
      config: defaultFrameBatcherConfig(),
      nowMs: { clock.now() },
      suspension: suspension,
      emitBatch: { sid, gen, frames in capture.push(sid, gen, frames) }
    )
    expect(suspension.participantCount == 1, "pipeline registered with NativeSuspension")

    // Idle fast-path: first frame delivers immediately at 0 ms, then 999 burst frames coalesce.
    for i in 0..<1_000 {
      pipeline.enqueueText(
        socketId: "s-hub",
        generation: 1,
        text: "{\"type\":\"text_append\",\"seq\":\(i),\"text\":\"chunk\"}"
      )
    }
    pipeline.flushAllNow()
    expect(capture.totalFrames() == 1_000, "all 1000 frames delivered: \(capture.totalFrames())")
    expect(capture.batchCount() <= 17, "1000 frames coalesced into <=17 batches: \(capture.batchCount())")

    // Fleet filtering inside pipeline: 25-machine summary -> 50 lastSeenAt-only deltas suppressed ->
    // partial 25-machine delta with 2 real changes shrunk to 2 machines.
    func machineJson(_ idx: Int, running: Int, lastSeen: String) -> String {
      let id = String(format: "node-%02d", idx)
      return "{\"machine\":{\"nodeId\":\"\(id)\",\"name\":\"Node \(idx)\"},\"state\":\"online\",\"running\":\(running),\"waiting\":0,\"lastSeenAt\":\"\(lastSeen)\"}"
    }
    let all25 = (0..<25).map { machineJson($0, running: $0 < 12 ? 1 : 0, lastSeen: "2026-12-17T00:00:00Z") }.joined(separator: ",")
    let summaryFrame = "{\"type\":\"fleet_summary\",\"subId\":\"sub-f\",\"seq\":1,\"alertCount\":0,\"machines\":[\(all25)]}"
    clock.advance(100)
    let beforeFleetEvents = capture.batchCount()
    pipeline.enqueueText(socketId: "s-hub", generation: 1, text: summaryFrame)
    expect(capture.batchCount() == beforeFleetEvents + 1, "first fleet_summary forwarded immediately")

    let afterSummaryEvents = capture.batchCount()
    for tick in 0..<50 {
      let hb = machineJson(tick % 25, running: (tick % 25) < 12 ? 1 : 0, lastSeen: "2026-12-17T00:01:\(String(format: "%02d", tick))Z")
      pipeline.enqueueText(
        socketId: "s-hub",
        generation: 1,
        text: "{\"type\":\"fleet_delta\",\"subId\":\"sub-f\",\"seq\":\(tick + 2),\"updated\":[\(hb)]}"
      )
    }
    pipeline.flushAllNow()
    expect(capture.batchCount() == afterSummaryEvents, "50/50 unchanged heartbeat fleet_deltas suppressed")
    let stats = pipeline.stats()
    expect(stats["fleetFramesSuppressed"] == 50, "stats tracked 50 suppressed fleet frames: \(stats)")

    // Partial 25-machine delta where only 2 machines changed shrinks payload to 2 machines.
    clock.advance(100)
    let partial25 = (0..<25).map { idx in
      let run = (idx == 3 || idx == 7) ? 9 : (idx < 12 ? 1 : 0)
      return machineJson(idx, running: run, lastSeen: "2026-12-17T00:02:00Z")
    }.joined(separator: ",")
    let beforePartial = capture.batchCount()
    pipeline.enqueueText(
      socketId: "s-hub",
      generation: 1,
      text: "{\"type\":\"fleet_delta\",\"subId\":\"sub-f\",\"seq\":99,\"updated\":[\(partial25)]}"
    )
    expect(capture.batchCount() == beforePartial + 1, "partial fleet_delta emitted")
    let lastFrame = capture.events.last?.2.last ?? ""
    expect(lastFrame.contains("node-03") && lastFrame.contains("node-07"), "partial delta retained dirty nodes")
    expect(!lastFrame.contains("node-00"), "partial delta filtered out unchanged nodes")

    // Tail flush strictly before close: enqueue 2 frames within window (1 immediate + 1 buffered), then finishSocket.
    clock.advance(100)
    let orderBeforeClose = capture.snapshotOrder().count
    pipeline.enqueueText(socketId: "s-tail", generation: 2, text: "{\"type\":\"card_changed\",\"id\":1}")
    pipeline.enqueueText(socketId: "s-tail", generation: 2, text: "{\"type\":\"card_changed\",\"id\":2}")
    pipeline.finishSocket(socketId: "s-tail", generation: 2) {
      capture.close("s-tail")
    }
    let tailOrder = Array(capture.snapshotOrder().dropFirst(orderBeforeClose))
    expect(tailOrder == ["batch:1", "batch:1", "close:s-tail"], "tail batch flushed before close: \(tailOrder)")

    // Binary ordering: flushSocket delivers buffered text strictly before a binary frame can emit.
    clock.advance(100)
    let beforeBin = capture.batchCount()
    pipeline.enqueueText(socketId: "s-bin", generation: 4, text: "{\"type\":\"card_changed\",\"id\":20}")
    pipeline.enqueueText(socketId: "s-bin", generation: 4, text: "{\"type\":\"card_changed\",\"id\":21}")
    expect(capture.batchCount() == beforeBin + 1, "second text frame buffered before flushSocket")
    pipeline.flushSocket(socketId: "s-bin", generation: 4)
    expect(capture.batchCount() == beforeBin + 2, "flushSocket emitted buffered text before binary")

    // Mixed-escaped {"t\u0079pe":"\u0066leet_delta"} rename B -> plain restore A must NOT suppress A.
    clock.advance(100)
    let beforeEsc = capture.batchCount()
    let escapedRename = "{\"t\\u0079pe\":\"\\u0066leet_delta\",\"subId\":\"sub-f\",\"seq\":101,\"updated\":[{\"machine\":{\"nodeId\":\"node-00\",\"name\":\"Renamed B\"},\"state\":\"online\",\"running\":1,\"waiting\":0}]}"
    pipeline.enqueueText(socketId: "s-hub", generation: 1, text: escapedRename)
    pipeline.flushAllNow()
    expect(capture.batchCount() == beforeEsc + 1, "mixed-escaped fleet_delta rename forwarded")
    clock.advance(100)
    let beforeRestore = capture.batchCount()
    let restoreA = "{\"type\":\"fleet_delta\",\"subId\":\"sub-f\",\"seq\":102,\"updated\":[\(machineJson(0, running: 1, lastSeen: "2026-12-17T00:09:00Z"))]}"
    pipeline.enqueueText(socketId: "s-hub", generation: 1, text: restoreA)
    pipeline.flushAllNow()
    expect(capture.batchCount() == beforeRestore + 1, "restore A after mixed-escaped rename B was NOT suppressed")

    // NativeSuspension background entry flushes pending frames, stays quiescent, and never re-arms timers in background.
    clock.advance(100)
    pipeline.enqueueText(socketId: "s-bg", generation: 3, text: "{\"type\":\"card_changed\",\"id\":10}")
    pipeline.enqueueText(socketId: "s-bg", generation: 3, text: "{\"type\":\"card_changed\",\"id\":11}")
    expect(pipeline.hasPendingTimer, "pending timer armed while foregrounded")
    pipeline.didEnterBackground()
    expect(!pipeline.hasPendingTimer && pipeline.isQuiescent, "didEnterBackground flushed pending frames and cancelled timer")
    pipeline.enqueueText(socketId: "s-bg", generation: 3, text: "{\"type\":\"card_changed\",\"id\":12}")
    expect(!pipeline.hasPendingTimer && pipeline.isQuiescent, "background enqueue never re-arms delayed timer")
    pipeline.didBecomeActive()

    pipeline.destroy()
    expect(suspension.participantCount == 0, "destroy unregistered from NativeSuspension")
  }
}
