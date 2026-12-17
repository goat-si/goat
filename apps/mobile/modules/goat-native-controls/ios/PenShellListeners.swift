import Foundation

/// Listeners of one process-wide shell event, by token. Each Expo module instance adds its own and removes them in
/// OnDestroy, so recreating a module never stops the shared monitors or leaves a dead emitter behind.
public final class PenShellListeners<Event>: @unchecked Sendable {
  private let lock = NSLock()
  private var next = 0
  private var listeners: [Int: (Event) -> Void] = [:]

  public init() {}

  public func add(_ listener: @escaping (Event) -> Void) -> Int {
    lock.withLock {
      next += 1
      listeners[next] = listener
      return next
    }
  }

  public func remove(_ token: Int) {
    lock.withLock { _ = listeners.removeValue(forKey: token) }
  }

  public var count: Int { lock.withLock { listeners.count } }

  /// Calls every listener outside the lock, so a listener may add or remove listeners.
  public func emit(_ event: Event) {
    let current = lock.withLock { listeners.sorted { $0.key < $1.key }.map(\.value) }
    for listener in current { listener(event) }
  }
}
