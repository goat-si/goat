import Foundation

/// An http(s) URL with a host and no user info, control characters or whitespace.
/// Kept in `FeedPolicies.swift` so WebView popup guards work even when Rust is unlinked.
public func feedIsHttpUrl(_ value: String) -> Bool {
  let lower = value.lowercased()
  let rest: Substring
  if lower.hasPrefix("https://") {
    rest = value.dropFirst(8)
  } else if lower.hasPrefix("http://") {
    rest = value.dropFirst(7)
  } else {
    return false
  }
  if value.utf16.contains(where: { $0 <= 0x20 || $0 == 0x7f }) { return false }
  let authority = rest.prefix { $0 != "/" && $0 != "?" && $0 != "#" }
  return !authority.isEmpty && !authority.contains("@")
}

/// WebView navigation rules, the same as the TS reference and the current RN WebViews.
enum FeedNavigationPolicy {
  static func withoutFragment(_ url: String) -> Substring {
    url.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false).first ?? ""
  }

  /// An html render loads only its own host URL (fragment ignored).
  static func htmlRenderAllows(url: String, uri: String) -> Bool {
    !url.isEmpty && withoutFragment(url) == withoutFragment(uri)
  }

  private struct HttpUrl {
    let scheme: String
    let host: String
    let port: String
    let href: String
  }

  private static func parseHttpUrl(_ raw: String) -> HttpUrl? {
    if raw.isEmpty || raw.utf16.contains(where: { $0 <= 0x1f || $0 == 0x7f }) { return nil }
    guard let components = URLComponents(string: raw), let scheme = components.scheme?.lowercased(),
          scheme == "http" || scheme == "https", let host = components.host?.lowercased(), !host.isEmpty,
          components.user == nil, components.password == nil else { return nil }
    let defaultPort = scheme == "https" ? 443 : 80
    let port = components.port.map { $0 == defaultPort ? "" : String($0) } ?? ""
    let path = components.percentEncodedPath.isEmpty ? "/" : components.percentEncodedPath
    let query = components.percentEncodedQuery.map { "?" + $0 } ?? ""
    let href = scheme + "://" + host + (port.isEmpty ? "" : ":" + port) + path + query
    return HttpUrl(scheme: scheme, host: host, port: port, href: href)
  }

  private static func matchesHttpsFrameDomain(_ target: HttpUrl, _ frameDomains: [String]) -> Bool {
    guard target.scheme == "https", !frameDomains.isEmpty else { return false }
    let targetPort = target.port.isEmpty ? "443" : target.port
    for domain in frameDomains {
      guard domain.lowercased().hasPrefix("https://") else { continue }
      var rest = Substring(domain.dropFirst(8))
      let wildcard = rest.hasPrefix("*.")
      if wildcard { rest = rest.dropFirst(2) }
      var port = "443"
      if let colon = rest.lastIndex(of: ":") {
        let digits = rest[rest.index(after: colon)...]
        guard (1...5).contains(digits.count), digits.allSatisfy(\.isASCII), digits.allSatisfy(\.isNumber) else { continue }
        port = String(digits)
        rest = rest[..<colon]
      }
      let labels = rest.split(separator: ".", omittingEmptySubsequences: false)
      let validLabel: (Substring) -> Bool = { label in
        !label.isEmpty && label.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
      }
      guard !labels.isEmpty, labels.allSatisfy(validLabel) else { continue }
      let host = rest.lowercased()
      if targetPort != port { continue }
      if wildcard ? target.host.hasSuffix("." + host) : target.host == host { return true }
    }
    return false
  }

  /// Same rule as `shouldAllowMcpAppNavigation`.
  static func mcpAppAllows(url: String, isTopFrame: Bool?, appUri: String, frameDomains: [String],
                           platform: String = "ios") -> Bool {
    if url.isEmpty { return false }
    if withoutFragment(url) == "about:blank" { return true }
    guard let initial = parseHttpUrl(appUri), let target = parseHttpUrl(url) else { return false }
    if withoutFragment(target.href) == withoutFragment(initial.href) { return true }
    return (isTopFrame == false || platform == "android") && matchesHttpsFrameDomain(target, frameDomains)
  }
}

enum WebViewPressure: String, Sendable {
  case normal, memoryWarning, background
}

/// Live WebViews, most recently used first. Evicted rows show a restore control (no snapshots).
struct WebViewLru: Sendable {
  static let NORMAL_CAP = 2
  static let MEMORY_WARNING_CAP = 1
  static let BACKGROUND_CAP = 0

  private var liveIds: [ExactRowID] = []
  var live: [String] { liveIds.map(\.raw) }
  private(set) var pressure = WebViewPressure.normal

  static func cap(_ pressure: WebViewPressure) -> Int {
    switch pressure {
    case .normal: return NORMAL_CAP
    case .memoryWarning: return MEMORY_WARNING_CAP
    case .background: return BACKGROUND_CAP
    }
  }

  mutating func touch(_ id: String) -> (granted: Bool, evicted: [String]) {
    let cap = Self.cap(pressure)
    if cap == 0 { return (false, []) }
    let key = ExactRowID(id)
    liveIds.removeAll { $0 == key }
    liveIds.insert(key, at: 0)
    return (true, trim(cap))
  }

  mutating func setPressure(_ next: WebViewPressure) -> [String] {
    pressure = next
    return trim(Self.cap(next))
  }

  mutating func remove(_ id: String) {
    let key = ExactRowID(id)
    liveIds.removeAll { $0 == key }
  }

  private mutating func trim(_ cap: Int) -> [String] {
    var evicted: [String] = []
    while liveIds.count > cap { evicted.append(liveIds.removeLast().raw) }
    return evicted
  }
}

struct ScrollPositionEvent: Equatable, Sendable {
  let pinned: Bool
  let nearBottom: Bool
}

enum KeyboardLiftMode: String, Sendable {
  case persistent, whenAtEnd
}

/// Keeps the newest row visible while the user stays at the bottom. Only user scrolls (drag or
/// deceleration) change the pin; programmatic moves and self-sizing never do.
struct PinnedTailAnchor: Sendable {
  let threshold: Double
  private(set) var pinned = true
  private(set) var nearBottom = true
  var liftMode = KeyboardLiftMode.whenAtEnd
  private var emitted = ScrollPositionEvent(pinned: true, nearBottom: true)

  init(threshold: Double = 24) { self.threshold = threshold }

  func contentChanged(contentHeight: Double, viewport: Double) -> Double? {
    pinned ? max(0, contentHeight - viewport) : nil
  }

  mutating func scrolled(offset: Double, contentHeight: Double, viewport: Double, user: Bool) -> ScrollPositionEvent? {
    let distance = max(0, contentHeight - (offset + viewport))
    nearBottom = distance <= threshold
    if user { pinned = nearBottom }
    return emit()
  }

  mutating func insetChanged(contentHeight: Double, viewport: Double) -> (target: Double?, emit: ScrollPositionEvent?) {
    if liftMode == .persistent { pinned = true }
    guard pinned else { return (nil, emit()) }
    nearBottom = true
    return (max(0, contentHeight - viewport), emit())
  }

  /// A send (or another explicit "go to the end"): pin again and scroll to the tail.
  mutating func repin(contentHeight: Double, viewport: Double) -> (target: Double?, emit: ScrollPositionEvent?) {
    pinned = true
    nearBottom = true
    return (max(0, contentHeight - viewport), emit())
  }

  /// A jump to a row: stop following the tail until the user returns to it or the caller re-pins.
  mutating func unpin() -> ScrollPositionEvent? {
    pinned = false
    return emit()
  }

  private mutating func emit() -> ScrollPositionEvent? {
    let current = ScrollPositionEvent(pinned: pinned, nearBottom: nearBottom)
    if current == emitted { return nil }
    emitted = current
    return current
  }
}
