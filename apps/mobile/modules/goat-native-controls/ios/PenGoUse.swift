import Foundation

/// Which Go Pen entries this process ran (mobile Pen L1-E). GoatPen, the Go-linked module, records each one: a dial
/// (socket, pairing, HTTP, media, account admission) or the media proxy as transport use, the startup relay preload and
/// the direct-hint owner install as plain entries. The shell keeps the record because the shell is Go-free: JS asks
/// whether Go holds transport state (relay winners, MagicDNS answers, tunnel sessions) without loading or calling Go,
/// and the record lives as long as the process, so a JS reload still sees it. The Go-blocked diagnostic build reports
/// the entries before and after JS starts.
public final class PenGoUse: @unchecked Sendable {
  public static let shared = PenGoUse()

  private let lock = NSLock()
  private var counts: [String: Int] = [:]
  private var order: [String] = []
  private var transport = false

  public init() {}

  public func note(_ entry: String, transport: Bool) {
    lock.withLock {
      if counts[entry] == nil { order.append(entry) }
      counts[entry, default: 0] += 1
      if transport { self.transport = true }
    }
  }

  /// Whether this process made a Go Pen dial: only then can Go hold state a network change must clear.
  public var transportUsed: Bool { lock.withLock { transport } }

  /// Each entry once, in first-use order, with its count when above one ("dial x3").
  public var entries: [String] {
    lock.withLock {
      order.map { name in
        let count = counts[name] ?? 0
        return count > 1 ? "\(name) x\(count)" : name
      }
    }
  }
}
