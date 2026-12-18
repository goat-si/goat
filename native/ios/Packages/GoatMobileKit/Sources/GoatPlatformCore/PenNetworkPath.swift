import Foundation
import Network

/// Reports the phone's network path for the direct-versus-relay re-race (Part 8 TS-4). NWPathMonitor sees VPN tunnels
/// (Tailscale's utun) as "other" interfaces, which expo-network's connection type does not change for. The summary names
/// the path's status, the interface types in use and the available interfaces' types and names: never an address.
public final class PenNetworkPath {
  private let queue = DispatchQueue(label: "si.goat.mobile.pen.path", qos: .utility)
  private let lock = NSLock()
  private var monitor: NWPathMonitor?
  private var last: String?

  /// Starts the monitor; onChange runs on a background queue with the new summary when it differs from the last one.
  public init() {}

  public func start(onChange: @escaping (_ summary: String, _ satisfied: Bool) -> Void) {
    lock.lock(); defer { lock.unlock() }
    guard monitor == nil else { return }
    let monitor = NWPathMonitor()
    monitor.pathUpdateHandler = { [weak self] path in
      guard let self else { return }
      let summary = PenNetworkPath.summary(path)
      self.lock.lock()
      let changed = summary != self.last
      self.last = summary
      self.lock.unlock()
      if changed { onChange(summary, path.status == .satisfied) }
    }
    monitor.start(queue: queue)
    self.monitor = monitor
  }

  public func stop() {
    lock.lock(); let monitor = self.monitor; self.monitor = nil; last = nil; lock.unlock()
    monitor?.cancel()
  }

  /// The latest summary, or nil before the first path.
  public func current() -> String? {
    lock.lock(); defer { lock.unlock() }
    return last
  }

  public static func summary(_ path: NWPath) -> String {
    let status: String
    switch path.status {
    case .satisfied: status = "satisfied"
    case .unsatisfied: status = "unsatisfied"
    case .requiresConnection: status = "requires-connection"
    @unknown default: status = "unknown"
    }
    let kinds: [(NWInterface.InterfaceType, String)] = [
      (.wifi, "wifi"), (.cellular, "cellular"), (.wiredEthernet, "wired"), (.loopback, "loopback"), (.other, "other"),
    ]
    let used = kinds.filter { path.usesInterfaceType($0.0) }.map { $0.1 }
    let available = path.availableInterfaces
      .map { iface -> String in
        let kind = kinds.first { $0.0 == iface.type }?.1 ?? "other"
        return "\(kind):\(iface.name)"
      }
      .sorted()
    return ([status, used.joined(separator: ","), available.joined(separator: ",")]).joined(separator: "|")
  }
}
