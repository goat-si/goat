import Foundation

/// Connects a `ClientCoreEngine` (crates/goat2-client-ffi) to the app.
///
/// The engine calls this bridge on whatever thread ingested the frames, with no Rust lock held, and the bridge never
/// blocks there: a wake schedules a drain on its own serial queue (until `hasMore` is false, each batch to
/// `onBatch`), and each heartbeat is handed to `onActivity` on that queue (the JS side touches its silence watchdog
/// and socket governor lease with it). With `onBatch` nil the bridge takes only the heartbeat and leaves the change
/// queue to its one drainer. Once closed it throws from every engine call, so a wake it can no longer serve is re-armed
/// for the next listener. The engine holds the bridge strongly while subscribed: call `close()` when done.
public final class GoatClientCoreBridge: ChangeListener, ActivityListener, @unchecked Sendable {
  public let engine: ClientCoreEngine
  private let drainBudget: UInt64
  private let queue: DispatchQueue
  private let onBatch: (@Sendable (ChangeBatch) -> Void)?
  private let onActivity: @Sendable (TransportActivity) -> Void
  private let onError: @Sendable (Error) -> Void
  // Serializes start() and close(), so a close() racing start() always sees the ids start() publishes. Held across
  // engine.subscribe, which may call onChangesAvailable synchronously: that path takes only `stateLock`.
  private let lifecycleLock = NSLock()
  // Guards `closed` and the subscription ids.
  private let stateLock = NSLock()
  private var closed = false
  private var changeId: UInt64?
  private var activityId: UInt64?

  public init(
    engine: ClientCoreEngine,
    drainBudget: UInt64 = 64 * 1024,
    queue: DispatchQueue = DispatchQueue(label: "goat.client-core", qos: .userInitiated),
    onBatch: (@Sendable (ChangeBatch) -> Void)?,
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

  private var isClosed: Bool {
    stateLock.lock()
    defer { stateLock.unlock() }
    return closed
  }

  /// Subscribe for the heartbeat and, with `onBatch`, as the engine's change listener (pending changes drain at once).
  public func start() throws {
    lifecycleLock.lock()
    defer { lifecycleLock.unlock() }
    stateLock.lock()
    let startable = !closed && activityId == nil
    stateLock.unlock()
    guard startable else { return }
    let activity = try engine.subscribeActivity(listener: self)
    stateLock.lock()
    activityId = activity
    stateLock.unlock()
    guard onBatch != nil else { return }
    do {
      let change = try engine.subscribe(listener: self)
      stateLock.lock()
      changeId = change
      stateLock.unlock()
    } catch {
      shutdown()
      throw error
    }
  }

  /// Unsubscribe and stop. A drain already queued finds the bridge closed and does nothing.
  public func close() {
    lifecycleLock.lock()
    defer { lifecycleLock.unlock() }
    shutdown()
  }

  /// Flush, then close, on the bridge queue: the heartbeat not yet signalled and every queued change reach their
  /// handlers first (a socket that closed hands over what it read before its engine goes). The change listener is
  /// unsubscribed before the last drain, so the engine takes no frame that drain would miss.
  public func finish() {
    queue.async {
      if !self.isClosed {
        do {
          if let tail = try self.engine.takeTransportActivity() { self.onActivity(tail) }
        } catch {
          self.onError(error)
        }
        self.stateLock.lock()
        let change = self.changeId
        self.changeId = nil
        self.stateLock.unlock()
        if let change {
          do { _ = try self.engine.unsubscribe(id: change) } catch { self.onError(error) }
        }
        self.drain()
      }
      self.close()
    }
  }

  /// close() with `lifecycleLock` already held.
  private func shutdown() {
    stateLock.lock()
    closed = true
    let ids = [changeId, activityId].compactMap { $0 }
    changeId = nil
    activityId = nil
    stateLock.unlock()
    for id in ids {
      do { _ = try engine.unsubscribe(id: id) } catch { onError(error) }
    }
  }

  public func onChangesAvailable(signal: ChangeSignal) throws {
    guard !isClosed else { throw ListenerError.Failed(reason: "bridge closed") }
    queue.async { self.drain() }
  }

  public func onTransportActivity(activity: TransportActivity) throws {
    guard !isClosed else { throw ListenerError.Failed(reason: "bridge closed") }
    queue.async {
      guard !self.isClosed else { return }
      self.onActivity(activity)
    }
  }

  private func drain() {
    guard let onBatch else { return }
    do {
      while !isClosed {
        let batch = try engine.drainChanges(byteBudget: drainBudget)
        if !batch.changes.isEmpty { onBatch(batch) }
        if !batch.hasMore { return }
      }
    } catch {
      onError(error)
    }
  }
}
