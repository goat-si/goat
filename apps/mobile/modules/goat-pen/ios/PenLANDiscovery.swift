import Foundation
import Network

/// Finds Pen nodes on the LAN that run a direct listener (mDNS `_pen._tcp`, contract "LAN discovery") and resolves
/// each to one reachable IPv4 `ip:port`, which the phone races beside the node's relays (mobile PRD Phase 0). A result
/// is only a hint: the Noise handshake with the paired node's key decides who answered, and Go drops a hint that is
/// not a private LAN or overlay address.
///
/// The first browse shows iOS's local network prompt (Info.plist NSLocalNetworkUsageDescription, NSBonjourServices
/// `_pen._tcp`). When the person denies it the browser finds nothing, `candidates(for:)` stays empty and every
/// session uses the relays as before, with no error.
final class PenLANDiscovery {
  static let serviceType = "_pen._tcp"
  /// Set once the phone has browsed, so later launches start browsing at module creation, before the first session.
  static let usedKey = "si.goat.mobile.pen.lanDiscovery"
  private static let resolveTimeout: DispatchTimeInterval = .seconds(3)
  private static let maxNodes = 32
  /// At most this many resolutions run at once; up to maxQueued more wait (latest endpoint per node).
  private static let maxResolving = 4
  private static let maxQueued = 32

  private let queue = DispatchQueue(label: "si.goat.mobile.pen.lan", qos: .utility)
  private let defaults: UserDefaults
  // Only touched on `queue`.
  private var browser: NWBrowser?
  private var addressByNode: [String: String] = [:]
  private var resolving: [String: NWConnection] = [:]
  private var queued: [String: NWEndpoint] = [:]
  private var queueOrder: [String] = []
  private var stopped = false

  init(defaults: UserDefaults = .standard) {
    self.defaults = defaults
  }

  /// Starts browsing if an earlier launch browsed.
  func startIfUsedBefore() {
    if defaults.bool(forKey: Self.usedKey) { start() }
  }

  /// Starts browsing (once; again after the browser failed).
  func start() {
    queue.async { [weak self] in self?.startOnQueue() }
  }

  // On `queue`.
  private func startOnQueue() {
    guard browser == nil, !stopped else { return }
    defaults.set(true, forKey: Self.usedKey)
    let browser = NWBrowser(for: .bonjourWithTXTRecord(type: Self.serviceType, domain: "local."), using: NWParameters())
    browser.browseResultsChangedHandler = { [weak self] _, changes in self?.apply(changes) }
    browser.stateUpdateHandler = { [weak self, weak browser] state in
      // A failed browser is dropped; the next session's start() makes a new one. A denied prompt leaves it waiting.
      guard let self, case .failed = state, let browser, self.browser === browser else { return }
      browser.cancel()
      self.browser = nil
    }
    self.browser = browser
    browser.start(queue: queue)
  }

  /// The node's discovered direct address (`ip:port`), or "" when none is known.
  func candidates(for nodeId: String) -> String {
    queue.sync { addressByNode[nodeId] ?? "" }
  }

  func stop() {
    queue.async { [self] in
      self.stopped = true
      self.browser?.cancel()
      self.browser = nil
      for connection in self.resolving.values {
        connection.stateUpdateHandler = nil
        connection.cancel()
      }
      self.resolving.removeAll()
      self.queued.removeAll()
      self.queueOrder.removeAll()
      self.addressByNode.removeAll()
    }
  }

  /// The node id a browse result advertises a direct listener for: the service name, when the TXT record names the
  /// same node and lists the `direct` capability.
  static func directNode(serviceName: String, txt: [String: String]) -> String? {
    guard !serviceName.isEmpty, txt["node"] == serviceName,
      (txt["caps"] ?? "").split(separator: ",").contains("direct") else { return nil }
    return serviceName
  }

  /// `ip:port` for an IP endpoint (IPv6 in brackets), nil for anything else.
  static func hostPort(_ endpoint: NWEndpoint?) -> String? {
    guard case .hostPort(let host, let port)? = endpoint else { return nil }
    switch host {
    case .ipv4(let address):
      return ipString(address.rawValue, family: AF_INET).map { "\($0):\(port.rawValue)" }
    case .ipv6(let address):
      return ipString(address.rawValue, family: AF_INET6).map { "[\($0)]:\(port.rawValue)" }
    default:
      return nil
    }
  }

  private static func ipString(_ raw: Data, family: Int32) -> String? {
    var buffer = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
    let ok = raw.withUnsafeBytes { bytes in
      inet_ntop(family, bytes.baseAddress, &buffer, socklen_t(buffer.count)) != nil
    }
    return ok ? String(cString: buffer) : nil
  }

  private static func serviceName(_ result: NWBrowser.Result) -> String? {
    guard case .service(let name, _, _, _) = result.endpoint else { return nil }
    return name
  }

  private static func txt(_ result: NWBrowser.Result) -> [String: String] {
    guard case .bonjour(let record) = result.metadata else { return [:] }
    return record.dictionary
  }

  // On `queue`.
  private func apply(_ changes: Set<NWBrowser.Result.Change>) {
    for change in changes {
      switch change {
      case .added(let result):
        consider(result)
      case .changed(old: _, new: let result, flags: _):
        consider(result)
      case .removed(let result):
        if let name = Self.serviceName(result) { forget(name) }
      default:
        break
      }
    }
  }

  // On `queue`.
  private func consider(_ result: NWBrowser.Result) {
    guard let name = Self.serviceName(result) else { return }
    guard let node = Self.directNode(serviceName: name, txt: Self.txt(result)) else {
      forget(name)
      return
    }
    resolve(node, result.endpoint)
  }

  // On `queue`.
  private func forget(_ node: String) {
    addressByNode.removeValue(forKey: node)
    if queued.removeValue(forKey: node) != nil { queueOrder.removeAll { $0 == node } }
    if let connection = resolving.removeValue(forKey: node) {
      connection.stateUpdateHandler = nil
      connection.cancel()
      startQueued()
    }
  }

  // On `queue`. Connects once to the advertised service over IPv4 and keeps the address it reached: the address that
  // answers is one this phone can reach. The connection closes at once; the listener drops it unanswered.
  private func resolve(_ node: String, _ endpoint: NWEndpoint) {
    guard resolving[node] == nil, addressByNode[node] != nil || addressByNode.count < Self.maxNodes else { return }
    if resolving.count >= Self.maxResolving {
      if queued[node] == nil {
        guard queued.count < Self.maxQueued else { return }
        queueOrder.append(node)
      }
      queued[node] = endpoint
      return
    }
    let parameters = NWParameters.tcp
    if let ip = parameters.defaultProtocolStack.internetProtocol as? NWProtocolIP.Options {
      ip.version = .v4
    }
    let connection = NWConnection(to: endpoint, using: parameters)
    resolving[node] = connection
    connection.stateUpdateHandler = { [weak self, weak connection] state in
      guard let self, let connection else { return }
      switch state {
      case .ready:
        if let address = Self.hostPort(connection.currentPath?.remoteEndpoint) {
          self.addressByNode[node] = address
        }
        self.finish(node, connection)
      case .waiting, .failed:
        self.finish(node, connection)
      default:
        break
      }
    }
    connection.start(queue: queue)
    queue.asyncAfter(deadline: .now() + Self.resolveTimeout) { [weak self, weak connection] in
      guard let self, let connection else { return }
      self.finish(node, connection)
    }
  }

  // On `queue`.
  private func finish(_ node: String, _ connection: NWConnection) {
    if resolving[node] === connection { resolving.removeValue(forKey: node) }
    connection.stateUpdateHandler = nil
    connection.cancel()
    startQueued()
  }

  // On `queue`. Fills freed resolution slots from the queue, oldest first.
  private func startQueued() {
    while resolving.count < Self.maxResolving, !queueOrder.isEmpty {
      let next = queueOrder.removeFirst()
      if let endpoint = queued.removeValue(forKey: next) { resolve(next, endpoint) }
    }
  }
}
