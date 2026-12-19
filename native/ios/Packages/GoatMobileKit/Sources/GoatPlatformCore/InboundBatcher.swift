import Foundation

/// Coalesces each stream's inbound frames before they cross to JS (mobile PRD Phase 0). A frame that arrives when its
/// stream has delivered nothing for `windowNs` goes out at once, alone; frames that follow a delivery within the
/// window are held and go out together `windowNs` after the first of them, or at once when they reach `maxFrames`
/// or `maxBytes`. Frames keep their order. Not thread-safe: call every method from one serial queue, the one
/// `schedule` runs its work on.
///
/// Coalesces inbound socket frames for goat-pen (tested by tests/swift/run.sh). The default window is 2 ms, as in the
/// Android twin (InboundBatcher.kt): a burst's second frame reaches JS at most 2 ms after it arrived.
public final class InboundBatcher<Key: Hashable, Frame> {
  public typealias Cancel = () -> Void

  public let windowNs: UInt64
  public let maxFrames: Int
  public let maxBytes: Int
  private let now: () -> UInt64
  private let schedule: (_ delayNs: UInt64, _ work: @escaping () -> Void) -> Cancel
  private let deliver: (_ key: Key, _ frames: [Frame]) -> Void

  private var pending: [Key: [Frame]] = [:]
  private var pendingBytes: [Key: Int] = [:]
  private var cancelFlush: [Key: Cancel] = [:]
  private var lastDeliveryNs: [Key: UInt64] = [:]

  public init(
    windowNs: UInt64 = 2_000_000,
    maxFrames: Int = 64,
    maxBytes: Int = 256 * 1024,
    now: @escaping () -> UInt64 = { DispatchTime.now().uptimeNanoseconds },
    schedule: @escaping (_ delayNs: UInt64, _ work: @escaping () -> Void) -> Cancel,
    deliver: @escaping (_ key: Key, _ frames: [Frame]) -> Void
  ) {
    self.windowNs = windowNs
    self.maxFrames = maxFrames
    self.maxBytes = maxBytes
    self.now = now
    self.schedule = schedule
    self.deliver = deliver
  }

  /// A scheduler on a serial dispatch queue (the batcher's queue).
  public static func dispatch(on queue: DispatchQueue) -> (_ delayNs: UInt64, _ work: @escaping () -> Void) -> Cancel {
    return { delayNs, work in
      let item = DispatchWorkItem(block: work)
      queue.asyncAfter(deadline: .now() + .nanoseconds(Int(clamping: delayNs)), execute: item)
      return { item.cancel() }
    }
  }

  public func enqueue(_ key: Key, _ frame: Frame, bytes: Int) {
    let t = now()
    if pending[key] == nil, lastDeliveryNs[key].map({ t &- $0 >= windowNs }) ?? true {
      lastDeliveryNs[key] = t
      deliver(key, [frame])
      return
    }
    var frames = pending[key] ?? []
    frames.append(frame)
    let total = (pendingBytes[key] ?? 0) + bytes
    pending[key] = frames
    pendingBytes[key] = total
    if frames.count >= maxFrames || total >= maxBytes {
      flush(key)
      return
    }
    if cancelFlush[key] == nil {
      cancelFlush[key] = schedule(windowNs) { [weak self] in self?.flush(key) }
    }
  }

  /// Delivers what the stream holds now, if anything.
  public func flush(_ key: Key) {
    cancelFlush.removeValue(forKey: key)?()
    pendingBytes.removeValue(forKey: key)
    guard let frames = pending.removeValue(forKey: key), !frames.isEmpty else { return }
    lastDeliveryNs[key] = now()
    deliver(key, frames)
  }

  /// Delivers what the stream holds and forgets it (the stream ended).
  public func finish(_ key: Key) {
    flush(key)
    lastDeliveryNs.removeValue(forKey: key)
  }

  /// Forgets the stream without delivering what it holds.
  public func drop(_ key: Key) {
    cancelFlush.removeValue(forKey: key)?()
    pending.removeValue(forKey: key)
    pendingBytes.removeValue(forKey: key)
    lastDeliveryNs.removeValue(forKey: key)
  }

  /// Forgets every stream without delivering.
  public func reset() {
    for cancel in cancelFlush.values { cancel() }
    cancelFlush.removeAll()
    pending.removeAll()
    pendingBytes.removeAll()
    lastDeliveryNs.removeAll()
  }
}
