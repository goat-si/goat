#if !SWIFT_PACKAGE || canImport(GoatClientCore)
#if canImport(GoatClientCore)
import GoatClientCore
#endif
import Foundation
#if canImport(GoatNativeControls)
import GoatNativeControls
#elseif canImport(GoatPlatformCore)
import GoatPlatformCore
#endif

/// Synchronous native inbound frame pipeline for Rust Pen sockets:
/// 1. Suppresses unchanged `fleet_delta` heartbeat chatter and filters partial multi-machine deltas
///    in Rust (`FleetProjectorHandle`, scoped per `(socketId, generation)`).
/// 2. Coalesces inbound JS-bound text frames in Rust (`FrameBatcherHandle`, idle-first 0 ms fast path,
///    48 ms / 64 frames / 256 KiB burst window, immediate FIFO barrier flush, adjacent same-item
///    `text_append` / `terminal_output` folded into one frame) and emits batched
///    `"onPenSocketMessages"` events. With an active scope (`setActiveScope`), other threads and
///    background sockets wait 250 ms and keep only their latest status snapshots.
/// 3. Participates in `NativeSuspension` so entering background immediately flushes pending batches
///    and cancels any pending timer before iOS suspends the process.
///
/// No Expo import: compiled directly by `scripts/generate-bindings.sh --check` in the Swift 6 smoke test.
public final class GoatPenFramePipeline: SuspensionParticipant, @unchecked Sendable {
  public typealias BatchEmitter = @Sendable (_ socketId: String, _ generation: UInt64, _ frames: [String]) -> Void

  private static let maxProjectors = 64

  private let queue = DispatchQueue(label: "goat.pen-rs.frame-pipeline", qos: .userInitiated)
  private let batcher: FrameBatcherHandle
  private let nowMs: @Sendable () -> UInt64
  private let emitBatch: BatchEmitter
  private weak var suspension: NativeSuspension?

  // All mutable state below is owned exclusively by `queue`.
  private var fleetProjectors: [String: FleetProjectorHandle] = [:]
  private var projectorOrder: [String] = []
  private var pendingFlushItem: DispatchWorkItem?
  private var scheduledDeadlineMs: UInt64?
  private var fleetFramesSuppressed: UInt64 = 0
  private var inBackground = false
  private var destroyed = false

  public init(
    config: FfiBatcherConfig = defaultFrameBatcherConfig(),
    nowMs: @escaping @Sendable () -> UInt64 = { DispatchTime.now().uptimeNanoseconds / 1_000_000 },
    suspension: NativeSuspension? = .shared,
    emitBatch: @escaping BatchEmitter
  ) {
    self.batcher = FrameBatcherHandle(config: config)
    self.nowMs = nowMs
    self.emitBatch = emitBatch
    self.suspension = suspension
    suspension?.register(self)
  }

  /// Processes one text frame destined for JS on `(socketId, generation)`, preserving FIFO order.
  public func enqueueText(socketId: String, generation: UInt64, text: String) {
    queue.sync {
      guard !destroyed else { return }
      let outbound: String
      let key = Self.projectorKey(socketId: socketId, generation: generation)
      let mayBeFleet =
        text.contains("\"fleet_delta\"")
        || text.contains("\"fleet_summary\"")
        || text.contains("\\u")
      if mayBeFleet {
        let projector = projectorOnQueue(key: key)
        let outcome = projector.applyFrameJson(frameJson: text)
        if outcome.handled && outcome.suppressed {
          fleetFramesSuppressed &+= 1
          return
        }
        outbound = outcome.filteredJson ?? text
      } else {
        outbound = text
      }
      let now = nowMs()
      let batches = batcher.pushFrame(socketId: socketId, generation: generation, text: outbound, nowMs: now)
      for batch in batches where !batch.frames.isEmpty {
        emitBatch(batch.socketId, batch.generation, batch.frames)
      }
      if inBackground {
        // While backgrounded, never arm a delayed timer; flush immediately so no timer survives suspension.
        flushAllOnQueue()
      } else {
        syncTimerOnQueue(now: now)
      }
    }
  }

  /// Flushes any buffered text frames for `(socketId, generation)` immediately (e.g. before emitting
  /// a binary frame on the same socket so binary frames cannot overtake queued text).
  public func flushSocket(socketId: String, generation: UInt64) {
    queue.sync {
      guard !destroyed else { return }
      if let batch = batcher.flushSocket(socketId: socketId, generation: generation), !batch.frames.isEmpty {
        emitBatch(batch.socketId, batch.generation, batch.frames)
      }
      syncTimerOnQueue(now: nowMs())
    }
  }

  /// Flushes any buffered tail frames for `(socketId, generation)` and runs `onClosed` strictly AFTER
  /// those frames are emitted so `onPenSocketClose` can never overtake buffered data.
  public func finishSocket(socketId: String, generation: UInt64, onClosed: () -> Void) {
    queue.sync {
      let key = Self.projectorKey(socketId: socketId, generation: generation)
      if fleetProjectors.removeValue(forKey: key) != nil {
        projectorOrder.removeAll { $0 == key }
      }
      if !destroyed, let tail = batcher.finishSocket(socketId: socketId, generation: generation), !tail.frames.isEmpty {
        emitBatch(tail.socketId, tail.generation, tail.frames)
      } else if destroyed {
        batcher.dropSocket(socketId: socketId, generation: generation)
      }
      syncTimerOnQueue(now: nowMs())
      onClosed()
    }
  }

  /// Marks what the person is looking at: frames of `threadId`, and frames without a thread on
  /// `socketIds`, keep the active window. Queued frames that come into view are emitted at once.
  public func setActiveScope(socketIds: [String], threadId: String?) {
    queue.sync {
      guard !destroyed else { return }
      let now = nowMs()
      let shown = batcher.setActiveScope(socketIds: socketIds, threadId: threadId, nowMs: now)
      for batch in shown where !batch.frames.isEmpty {
        emitBatch(batch.socketId, batch.generation, batch.frames)
      }
      if inBackground {
        flushAllOnQueue()
      } else {
        syncTimerOnQueue(now: now)
      }
    }
  }

  /// Nothing is focused: every socket returns to the active window.
  public func clearActiveScope() {
    queue.sync {
      guard !destroyed else { return }
      let now = nowMs()
      let due = batcher.clearActiveScope(nowMs: now)
      for batch in due where !batch.frames.isEmpty {
        emitBatch(batch.socketId, batch.generation, batch.frames)
      }
      if inBackground {
        flushAllOnQueue()
      } else {
        syncTimerOnQueue(now: now)
      }
    }
  }

  /// Immediately drains every pending batch and cancels the flush timer (used on background quiesce and tests).
  public func flushAllNow() {
    queue.sync {
      flushAllOnQueue()
    }
  }

  public func stats() -> [String: Double] {
    queue.sync {
      let s = batcher.stats()
      return [
        "framesIn": Double(s.framesIn),
        "batchesOut": Double(s.batchesOut),
        "barrierFlushes": Double(s.barrierFlushes),
        "sizeFlushes": Double(s.sizeFlushes),
        "windowFlushes": Double(s.windowFlushes),
        "mergedFrames": Double(s.mergedFrames),
        "supersededFrames": Double(s.supersededFrames),
        "scopeFlushes": Double(s.scopeFlushes),
        "fleetFramesSuppressed": Double(fleetFramesSuppressed),
      ]
    }
  }

  public func destroy() {
    suspension?.unregister(self)
    queue.sync {
      destroyed = true
      cancelTimerOnQueue()
      fleetProjectors.removeAll()
      projectorOrder.removeAll()
      _ = batcher.flushAll()
    }
  }

  // MARK: SuspensionParticipant

  public func willResignActive() {
    // Keep foreground interactive cadence; flush only on actual background entry.
  }

  public func didEnterBackground() {
    queue.sync {
      inBackground = true
      flushAllOnQueue()
    }
  }

  public func backgroundTimeExpiring() {
    queue.sync {
      inBackground = true
      flushAllOnQueue()
    }
  }

  public func willEnterForeground() {
    queue.sync {
      inBackground = false
    }
  }

  public func didBecomeActive() {
    queue.sync {
      inBackground = false
    }
  }

  /// The pipeline holds only in-memory buffers (no file handles or SQLite locks), so it never needs
  /// to hold the iOS background task open past its synchronous `didEnterBackground` drain.
  public var isQuiescent: Bool { true }

  /// Exposed for smoke tests to verify no delayed timer remains armed after background entry.
  public var hasPendingTimer: Bool {
    queue.sync {
      pendingFlushItem != nil || batcher.nextDeadlineMs() != nil
    }
  }

  // MARK: Queue-private helpers

  private static func projectorKey(socketId: String, generation: UInt64) -> String {
    "\(socketId)#\(generation)"
  }

  private func projectorOnQueue(key: String) -> FleetProjectorHandle {
    if let existing = fleetProjectors[key] {
      return existing
    }
    while projectorOrder.count >= Self.maxProjectors {
      let oldest = projectorOrder.removeFirst()
      fleetProjectors.removeValue(forKey: oldest)
    }
    let created = FleetProjectorHandle()
    fleetProjectors[key] = created
    projectorOrder.append(key)
    return created
  }

  private func flushAllOnQueue() {
    cancelTimerOnQueue()
    guard !destroyed else { return }
    let batches = batcher.flushAll()
    for batch in batches where !batch.frames.isEmpty {
      emitBatch(batch.socketId, batch.generation, batch.frames)
    }
  }

  private func cancelTimerOnQueue() {
    pendingFlushItem?.cancel()
    pendingFlushItem = nil
    scheduledDeadlineMs = nil
  }

  private func syncTimerOnQueue(now: UInt64) {
    guard !destroyed else {
      cancelTimerOnQueue()
      return
    }
    guard let deadline = batcher.nextDeadlineMs() else {
      cancelTimerOnQueue()
      return
    }
    if scheduledDeadlineMs == deadline && pendingFlushItem != nil {
      return
    }
    cancelTimerOnQueue()
    scheduledDeadlineMs = deadline
    let delayMs = deadline > now ? (deadline - now) : 1
    let item = DispatchWorkItem { [weak self] in
      self?.onTimerFiredOnQueue()
    }
    pendingFlushItem = item
    queue.asyncAfter(deadline: .now() + .milliseconds(Int(min(delayMs, UInt64(Int.max)))), execute: item)
  }

  private func onTimerFiredOnQueue() {
    pendingFlushItem = nil
    scheduledDeadlineMs = nil
    guard !destroyed else { return }
    let now = nowMs()
    let due = batcher.flushDue(nowMs: now)
    for batch in due where !batch.frames.isEmpty {
      emitBatch(batch.socketId, batch.generation, batch.frames)
    }
    syncTimerOnQueue(now: now)
  }
}
#endif
