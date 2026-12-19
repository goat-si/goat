import Foundation
import Network

/// Finds Pen nodes on the LAN that run a direct listener (mDNS `_pen._tcp`, contract "LAN discovery") and resolves
/// each to one reachable `ip:port`, which the phone races beside the node's relays (mobile PRD Phase 0). A result is
/// only a hint: the Noise handshake with the paired node's key decides who answered, and Go drops a hint that is not a
/// private LAN or overlay address.
///
/// Browsing runs in bounded windows (browseWindow), never continuously: each dial (start), a return to the foreground
/// and a network path change open a window, and pause() ends it when the app goes to the background. Resolved
/// addresses outlive a window and are dropped when the network path changes (they belong to the old network).
///
/// The first browse shows iOS's local network prompt (Info.plist NSLocalNetworkUsageDescription, NSBonjourServices
/// `_pen._tcp`). When the person denies it the browser waits with PolicyDenied: status(for:) reports
/// permission "denied" so the Direct connection screen can say why no direct path was found, and every session uses
/// the relays as before.
public final class PenLANDiscovery {
  static let serviceType = "_pen._tcp"
  /// Set once the phone has browsed, so later launches browse at module creation, before the first session.
  static let usedKey = "si.goat.mobile.pen.lanDiscovery"
  /// kDNSServiceErr_PolicyDenied: iOS Local Network access is off for this app.
  static let dnsPolicyDenied: Int32 = -65570
  private static let resolveTimeout: DispatchTimeInterval = .seconds(3)
  private static let maxNodes = 32
  /// At most this many resolutions run at once; up to maxQueued more wait (latest endpoint per node).
  private static let maxResolving = 4
  private static let maxQueued = 32

  private let queue = DispatchQueue(label: "si.goat.mobile.pen.lan", qos: .utility)
  private let defaults: UserDefaults
  private let browseWindow: DispatchTimeInterval
  private let candidateDebounce: DispatchTimeInterval
  /// Called on a background queue with a node id when a new address resolved for it (debounced per node).
  var onCandidate: ((String) -> Void)?
  // Only touched on `queue`.
  private var browser: NWBrowser?
  private var browseGeneration = 0
  private var addressByNode: [String: String] = [:]
  private var resolving: [String: NWConnection] = [:]
  private var queued: [String: NWEndpoint] = [:]
  private var queueOrder: [String] = []
  private var advertised: Set<String> = []
  private var lastResult: [String: String] = [:]
  private var pendingEvents: Set<String> = []
  private var permission = "unknown"
  private var pathSummary: String?
  /// Set by pause() (the app is in the background), cleared by start(): no browse opens while paused.
  private var paused = false
  private var stopped = false

  init(
    defaults: UserDefaults = .standard,
    browseWindow: DispatchTimeInterval = .seconds(15),
    candidateDebounce: DispatchTimeInterval = .milliseconds(500)
  ) {
    self.defaults = defaults
    self.browseWindow = browseWindow
    self.candidateDebounce = candidateDebounce
  }

  /// Opens a browse window if an earlier launch browsed.
  func startIfUsedBefore() {
    if defaults.bool(forKey: Self.usedKey) { start() }
  }

  /// Opens a browse window, or extends the one that runs.
  func start() {
    queue.async { [weak self] in
      self?.paused = false
      self?.startOnQueue()
    }
  }

  /// The app went to the background: ends the browse window and the resolutions in flight. Addresses stay. Called on
  /// the main thread, so it only queues the work: the serial queue runs it before any later start, status or read.
  func pause() {
    queue.async { [weak self] in
      guard let self else { return }
      self.paused = true
      self.endBrowse()
    }
  }

  /// The network path changed (PenNetworkPath's summary). The first summary only seeds. A new path drops the addresses
  /// and results of the old one and, unless the app is in the background, browses the new network at once when a
  /// window runs or the phone browsed before. Queued like pause(), so the path monitor never waits for discovery work.
  public func networkChanged(summary: String) {
    queue.async { [weak self] in
      guard let self, !self.stopped else { return }
      self.applyPath(summary)
    }
  }

  // On `queue`.
  private func applyPath(_ summary: String) {
    let previous = pathSummary
    pathSummary = summary
    guard let previous, previous != summary else { return }
    let wasBrowsing = browser != nil
    endBrowse()
    addressByNode.removeAll()
    advertised.removeAll()
    lastResult.removeAll()
    pendingEvents.removeAll()
    if !paused && (wasBrowsing || defaults.bool(forKey: Self.usedKey)) { startOnQueue() }
  }

  /// Runs body on the discovery queue (tests and the module's own calls).
  func onQueue(_ body: () -> Void) {
    queue.sync(execute: body)
  }

  // On `queue`.
  private func startOnQueue() {
    guard !stopped else { return }
    browseGeneration += 1
    let generation = browseGeneration
    queue.asyncAfter(deadline: .now() + browseWindow) { [weak self] in
      guard let self, self.browseGeneration == generation else { return }
      self.endBrowse()
    }
    guard browser == nil else { return }
    defaults.set(true, forKey: Self.usedKey)
    let browser = NWBrowser(for: .bonjourWithTXTRecord(type: Self.serviceType, domain: "local."), using: NWParameters())
    browser.browseResultsChangedHandler = { [weak self] _, changes in self?.apply(changes) }
    browser.stateUpdateHandler = { [weak self, weak browser] state in
      guard let self, let browser, self.browser === browser else { return }
      switch state {
      case .ready:
        // A browser that became ready has Local Network access (granted again after a denial, too).
        self.permission = "granted"
      case .waiting(let error):
        // A denied Local Network prompt leaves the browser waiting with PolicyDenied; other waits are transient.
        if Self.isPolicyDenied(error) { self.permission = "denied" }
      case .failed:
        // A failed browser is dropped; the next start() makes a new one.
        browser.cancel()
        self.browser = nil
      default:
        break
      }
    }
    self.browser = browser
    browser.start(queue: queue)
  }

  // On `queue`. Ends the browse window and cancels resolutions in flight; keeps resolved addresses.
  private func endBrowse() {
    browseGeneration += 1
    browser?.cancel()
    browser = nil
    for connection in resolving.values {
      connection.stateUpdateHandler = nil
      connection.cancel()
    }
    resolving.removeAll()
    queued.removeAll()
    queueOrder.removeAll()
  }

  /// The node's discovered direct address (`ip:port`), or "" when none is known.
  public func candidates(for nodeId: String) -> String {
    queue.sync { addressByNode[nodeId] ?? "" }
  }

  /// What discovery knows of one node, for the Direct connection diagnosis.
  public func status(for nodeId: String) -> [String: Any] {
    queue.sync {
      [
        "permission": permission,
        "browsing": browser != nil,
        "advertised": advertised.contains(nodeId),
        "resolved": addressByNode[nodeId] != nil,
        "lastResult": lastResult[nodeId] ?? "",
      ]
    }
  }

  public func stop() {
    queue.sync {
      self.stopped = true
      self.endBrowse()
      self.addressByNode.removeAll()
      self.advertised.removeAll()
      self.lastResult.removeAll()
      self.pendingEvents.removeAll()
      self.onCandidate = nil
    }
  }

  /// Whether a browse or connection wait is iOS refusing Local Network access.
  static func isPolicyDenied(_ error: NWError) -> Bool {
    if case .dns(let code) = error { return code == dnsPolicyDenied }
    return false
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

  /// hostPort for an address Go would dial: IPv4 that is not link-local, or an IPv6 unique local address (fc00::/7,
  /// Tailscale's included) without a zone. A link-local, zoned or global IPv6 address is not a usable hint.
  static func usableHostPort(_ endpoint: NWEndpoint?) -> String? {
    guard case .hostPort(let host, _)? = endpoint else { return nil }
    switch host {
    case .ipv4(let address):
      if address.isLinkLocal || address.isLoopback { return nil }
    case .ipv6(let address):
      let first = address.rawValue.first ?? 0
      if address.isLinkLocal || address.interface != nil || (first & 0xfe) != 0xfc { return nil }
    default:
      return nil
    }
    return hostPort(endpoint)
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
    if advertised.count < Self.maxNodes || advertised.contains(node) { advertised.insert(node) }
    resolve(node, result.endpoint, ipv4Only: false)
  }

  // On `queue`.
  private func forget(_ node: String) {
    addressByNode.removeValue(forKey: node)
    advertised.remove(node)
    if queued.removeValue(forKey: node) != nil { queueOrder.removeAll { $0 == node } }
    if let connection = resolving.removeValue(forKey: node) {
      connection.stateUpdateHandler = nil
      connection.cancel()
      startQueued()
    }
  }

  /// On `queue`. Keeps a node's resolved address; a new one sends one debounced onCandidate for the node.
  func recordAddress(_ node: String, _ address: String) {
    lastResult[node] = "resolved"
    guard addressByNode[node] != address else { return }
    addressByNode[node] = address
    guard pendingEvents.insert(node).inserted else { return }
    queue.asyncAfter(deadline: .now() + candidateDebounce) { [weak self] in
      guard let self, self.pendingEvents.remove(node) != nil, self.addressByNode[node] != nil else { return }
      self.onCandidate?(node)
    }
  }

  // On `queue`. Connects once to the advertised service and keeps the address it reached: the address that answers is
  // one this phone can reach. The connection closes at once; the listener drops it unanswered. Any address family may
  // answer first; when it is one Go would not dial (link-local or global IPv6), it tries once more over IPv4 only.
  private func resolve(_ node: String, _ endpoint: NWEndpoint, ipv4Only: Bool) {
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
    if ipv4Only, let ip = parameters.defaultProtocolStack.internetProtocol as? NWProtocolIP.Options {
      ip.version = .v4
    }
    let connection = NWConnection(to: endpoint, using: parameters)
    resolving[node] = connection
    connection.stateUpdateHandler = { [weak self, weak connection] state in
      guard let self, let connection else { return }
      switch state {
      case .ready:
        let address = Self.usableHostPort(connection.currentPath?.remoteEndpoint)
        self.finish(node, connection)
        if let address {
          self.recordAddress(node, address)
        } else if !ipv4Only {
          self.resolve(node, endpoint, ipv4Only: true)
        } else {
          self.lastResult[node] = "unusable"
        }
      case .waiting(let error):
        // Waiting is often brief (the interface is still coming up): the resolve timeout bounds it. Only iOS refusing
        // Local Network access ends it at once.
        if Self.isPolicyDenied(error) {
          self.permission = "denied"
          self.lastResult[node] = "denied"
          self.finish(node, connection)
        }
      case .failed:
        self.lastResult[node] = "timeout"
        self.finish(node, connection)
      default:
        break
      }
    }
    connection.start(queue: queue)
    queue.asyncAfter(deadline: .now() + Self.resolveTimeout) { [weak self, weak connection] in
      guard let self, let connection, self.resolving[node] === connection else { return }
      self.lastResult[node] = "timeout"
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
      if let endpoint = queued.removeValue(forKey: next) { resolve(next, endpoint, ipv4Only: false) }
    }
  }
}
