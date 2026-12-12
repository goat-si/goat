import Foundation

/// Connects a `ClientCoreEngine` (crates/goat2-client-ffi) to the app's native feed.
///
/// The engine calls `onChangesAvailable` and `onTransportActivity` on whatever thread ingested the frames, with no
/// Rust lock held. This bridge never blocks there: a wake only schedules a drain on its own serial queue, which
/// drains until `hasMore` is false and hands each batch to `onBatch`; the heartbeat goes straight to `onActivity`
/// (the JS side touches its silence watchdog and socket governor lease with it). The engine holds this bridge
/// strongly while subscribed, so call `close()` when the feed goes away.
public final class GoatClientCoreBridge: ChangeListener, @unchecked Sendable {
  public let engine: ClientCoreEngine
  private let drainBudget: UInt64
  private let queue: DispatchQueue
  private let onBatch: @Sendable (ChangeBatch) -> Void
  private let onActivity: @Sendable (TransportActivity) -> Void
  private let onError: @Sendable (Error) -> Void
  // Guards `subscription` (the only mutable state).
  private let lock = NSLock()
  private var subscription: UInt64?

  public init(
    engine: ClientCoreEngine,
    drainBudget: UInt64 = 64 * 1024,
    queue: DispatchQueue = DispatchQueue(label: "goat.client-core.drain", qos: .userInitiated),
    onBatch: @escaping @Sendable (ChangeBatch) -> Void,
    onActivity: @escaping @Sendable (TransportActivity) -> Void,
    onError: @escaping @Sendable (Error) -> Void
  ) {
    self.engine = engine
    self.drainBudget = drainBudget
    self.queue = queue
    self.onBatch = onBatch
    self.onActivity = onActivity
    self.onError = onError
  }

  /// Subscribe to the engine. Pending changes are drained right away.
  public func start() throws {
    let id = try engine.subscribe(listener: self)
    lock.lock()
    let duplicate = subscription != nil
    if !duplicate { subscription = id }
    lock.unlock()
    if duplicate { _ = try engine.unsubscribe(id: id) }
  }

  /// Unsubscribe. A wake already in flight can still drain once.
  public func close() {
    lock.lock()
    let id = subscription
    subscription = nil
    lock.unlock()
    guard let id else { return }
    do { _ = try engine.unsubscribe(id: id) } catch { onError(error) }
  }

  public func onChangesAvailable(signal: ChangeSignal) throws {
    queue.async { [weak self] in self?.drain() }
  }

  public func onTransportActivity(activity: TransportActivity) throws {
    onActivity(activity)
  }

  private func drain() {
    do {
      while true {
        let batch = try engine.drainChanges(byteBudget: drainBudget)
        if !batch.changes.isEmpty { onBatch(batch) }
        if !batch.hasMore { return }
      }
    } catch {
      onError(error)
    }
  }
}
