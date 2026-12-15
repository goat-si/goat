import Foundation

/// Only the channel list compiled into this binary. Never a node's advertised relays or a network decision.
final class PenRelayStartup: @unchecked Sendable {
  private let load: () -> String
  private let scheduleLock = NSLock()
  private var scheduled = false
  private let snapshotLock = NSLock()
  private var snapshot: [String]?

  init(load: @escaping () -> String) {
    self.load = load
  }

  /// The subscriber only submits work. A late foreground callback cannot schedule it twice.
  func schedule(_ submit: (@escaping @Sendable () -> Void) -> Void) {
    scheduleLock.lock()
    let start = !scheduled
    scheduled = true
    scheduleLock.unlock()
    if start { submit { [self] in _ = read() } }
  }

  /// Synchronous Expo function. Never wait for a worker or call Go on the JS thread.
  func peek() -> [String]? {
    guard snapshotLock.try() else { return nil }
    defer { snapshotLock.unlock() }
    return snapshot
  }

  /// Workers only. It is safe to parse the immutable list twice if demand overtakes launch.
  func read() -> [String] {
    if let ready = peek() { return ready }
    let list = load().split(separator: "\n").map(String.init)
    if !list.isEmpty {
      snapshotLock.lock()
      snapshot = list
      snapshotLock.unlock()
    }
    return list
  }
}
