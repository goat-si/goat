import CoreFoundation
import Foundation

/// What one look at an app's accessibility state found, taken on the observer's own thread.
struct AXRevisionProbe {
  let count: UInt64
  /// Names the focused element. The same element keeps its number while the observer lives.
  let focus: Int
}

/// Counts accessibility notifications of one process. The count proves nothing about changes an
/// app does not report, so every user of it also limits the age of the tree it stands for.
protocol AXRevisionSource: AnyObject {
  /// Unique per observer, so a revision from an ended one never matches a new one.
  var id: String { get }
  func start(ended: @escaping () -> Void)
  /// Nil when the observer is not ready, or anything about the window or its focus is in doubt.
  func probe(window: UInt32, _ done: @escaping (AXRevisionProbe?) -> Void)
  func stop()
}

let axRevisionParameter = "if_ax_revision"

struct DeltaWindow: Hashable {
  let pid: Int32
  let window: UInt32
}

/// A get_window_state request that may be answered without the driver.
struct DeltaRequest {
  let target: DeltaWindow
  let revision: String
  let since: String?
  let session: Data?
  /// The request asks for the whole tree and nothing else, so its answer may be a base.
  let whole: Bool
}

/// What was known just before a forwarded read was written to the driver.
struct DeltaCandidate {
  let request: DeltaRequest
  let source: String
  let probe: AXRevisionProbe
  let sentAt: Int64
  let inputs: UInt64
  let reads: UInt64
}

/// The driver's answer to a read, as far as a base needs it.
struct DeltaReply {
  let snapshot: String?
  let whole: Bool
  let status: String?
  let invalidated: [String]
}

/// Decides when a repeated read may be answered from notifications. Pure state: the session calls
/// it under its own lock, and every doubt means the driver reads the window.
struct DeltaReads {
  static let maxAgeMs: Int64 = 1_000
  static let probeLimitMs: Int64 = 8
  static let idleMs: Int64 = 30_000
  static let admissionRetryMs: Int64 = 5_000
  static let maxObservers = 4
  static let maxBasesPerObserver = 4

  struct Base {
    let session: Data?
    let snapshot: String
    let source: String
    let count: UInt64
    let focus: Int
    let sentAt: Int64
    var usedAt: Int64
  }

  final class Observer {
    let pid: Int32
    let app: Data
    let source: AXRevisionSource
    var usedAt: Int64
    /// Windows whose full privacy check passed under this observer.
    var admitted = Set<UInt32>()
    var checks: [UInt32: SettleWatch] = [:]
    var refusedAt: [UInt32: Int64] = [:]
    init(pid: Int32, app: Data, source: AXRevisionSource, now: Int64) {
      self.pid = pid; self.app = app; self.source = source; usedAt = now
    }
  }

  private(set) var observers: [Int32: Observer] = [:]
  private(set) var bases: [DeltaWindow: Base] = [:]
  /// Windows that changed without a notification. Never answered from notifications again.
  private(set) var silent = Set<DeltaWindow>()
  private(set) var inputs: UInt64 = 0
  private(set) var reads: UInt64 = 0

  static func revision(_ source: String, _ count: UInt64) -> String { source + "." + String(count) }

  /// Adds an observer and returns those that had to make room.
  mutating func insert(_ observer: Observer) -> [Observer] {
    var removed: [Observer] = []
    if let old = remove(observer.pid) { removed.append(old) }
    while observers.count >= Self.maxObservers,
      let oldest = observers.values.min(by: { $0.usedAt < $1.usedAt }), let old = remove(oldest.pid) {
      removed.append(old)
    }
    observers[observer.pid] = observer
    return removed
  }

  mutating func remove(_ pid: Int32) -> Observer? {
    bases = bases.filter { $0.key.pid != pid }
    return observers.removeValue(forKey: pid)
  }

  mutating func removeAll() -> [Observer] {
    let all = Array(observers.values)
    observers.removeAll(); bases.removeAll()
    return all
  }

  mutating func removeIdle(now: Int64) -> [Observer] {
    let idle = observers.values.filter { now - $0.usedAt >= Self.idleMs }.map(\.pid)
    return idle.compactMap { remove($0) }
  }

  /// A call that may change an app was relayed, or its reply arrived.
  mutating func noteInput() { inputs += 1; bases.removeAll() }
  mutating func noteRead(_ target: DeltaWindow?) {
    reads += 1
    if let target { bases.removeValue(forKey: target) } else { bases.removeAll() }
  }
  /// A read sent with its own candidate keeps the base until its answer, to notice silent changes.
  mutating func noteCandidateRead() { reads += 1 }

  /// The age of the tree the request already has, when nothing speaks against it.
  func unchangedAge(_ request: DeltaRequest, probe: AXRevisionProbe, now: Int64) -> Int64? {
    guard request.whole, !silent.contains(request.target),
      let observer = observers[request.target.pid], observer.admitted.contains(request.target.window),
      let base = bases[request.target], base.source == observer.source.id,
      base.count == probe.count, base.focus == probe.focus,
      request.revision == Self.revision(base.source, base.count),
      base.session == request.session, base.snapshot == request.since
    else { return nil }
    let age = now - base.sentAt
    return age >= 0 && age <= Self.maxAgeMs ? age : nil
  }

  mutating func touch(_ target: DeltaWindow, now: Int64) { bases[target]?.usedAt = now }

  /// Records a driver answer. Returns the revision it may carry.
  mutating func receive(_ reply: DeltaReply, target: DeltaWindow?, candidate: DeltaCandidate?) -> String? {
    if !reply.invalidated.isEmpty {
      bases = bases.filter { !reply.invalidated.contains($0.value.snapshot) || $0.key == target }
    }
    guard let target else { bases.removeAll(); return nil }
    let previous = bases.removeValue(forKey: target)
    guard let candidate, candidate.request.target == target, candidate.request.whole, reply.whole,
      let snapshot = reply.snapshot, candidate.inputs == inputs, candidate.reads == reads,
      let observer = observers[target.pid], observer.source.id == candidate.source
    else { return nil }
    if reply.status == "diff", let previous, previous.source == candidate.source,
      previous.count == candidate.probe.count, previous.snapshot == candidate.request.since {
      silent.insert(target)
    }
    guard observer.admitted.contains(target.window) else { return nil }
    let kept = bases.filter { $0.key.pid == target.pid }
    if kept.count >= Self.maxBasesPerObserver,
      let oldest = kept.min(by: { $0.value.usedAt < $1.value.usedAt }) {
      bases.removeValue(forKey: oldest.key)
    }
    bases[target] = Base(session: candidate.request.session, snapshot: snapshot, source: candidate.source,
      count: candidate.probe.count, focus: candidate.probe.focus, sentAt: candidate.sentAt,
      usedAt: candidate.sentAt)
    return Self.revision(candidate.source, candidate.probe.count)
  }
}

func deltaTarget(_ args: [String: Any]) -> DeltaWindow? {
  func integer(_ name: String) -> Int64? {
    guard let number = args[name] as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(),
      number.doubleValue.isFinite, number.doubleValue.rounded() == number.doubleValue,
      number.doubleValue >= 1, number.doubleValue <= Double(UInt32.max)
    else { return nil }
    return number.int64Value
  }
  guard let pid = integer("pid").flatMap({ Int32(exactly: $0) }),
    let window = integer("window_id").flatMap({ UInt32(exactly: $0) })
  else { return nil }
  return DeltaWindow(pid: pid, window: window)
}

/// Reads the parameter and removes it, so the driver never sees it. A malformed one is only removed.
func takeDeltaRequest(_ args: inout [String: Any]) -> DeltaRequest? {
  let value = args.removeValue(forKey: axRevisionParameter)
  for name in ["since", "session"] {
    if let given = args[name] {
      guard let text = given as? String, !text.isEmpty, text.utf8.count <= 512 else { return nil }
    }
  }
  guard let revision = value as? String, (1...64).contains(revision.utf8.count),
    let target = deltaTarget(args)
  else { return nil }
  let whole = args["include_accessibility_tree"] as? Bool == true
    && args["include_screenshot"] as? Bool != true
    && ["query", "query_role", "within", "after"].allSatisfy { args[$0] == nil }
  return DeltaRequest(target: target, revision: revision, since: args["since"] as? String,
    session: (args["session"] as? String).map { Data($0.utf8) }, whole: whole)
}

/// Adds the parameter to get_window_state's listed schema in place. Every other byte is kept.
func advertiseAXRevision(_ frame: Data) -> Data {
  guard let tools = McpObject(frame)?.object("result")?.span("tools") else { return frame }
  for span in McpObject.objects(in: frame, array: tools) {
    guard let tool = McpObject(frame, range: span), tool.string("name") == "get_window_state" else { continue }
    guard let properties = tool.object("inputSchema")?.object("properties"),
      properties.count("since") == 1, properties.count(axRevisionParameter) == 0
    else { return frame }
    return properties.inserting(axRevisionParameter,
      value: Data(#"{"type":"string","minLength":1,"maxLength":64}"#.utf8))
  }
  return frame
}

func deltaReply(_ result: McpObject?, target: DeltaWindow?) -> DeltaReply {
  let structured = result?.object("structuredContent")
  func isTrue(_ object: McpObject?, _ key: String) -> Bool { object?.raw(key) == Data("true".utf8) }
  func number(_ key: String) -> Int64? {
    structured?.raw(key).flatMap { Int64(String(decoding: $0, as: UTF8.self)) }
  }
  let invalidated = structured?.raw("invalidated_snapshot_ids")
    .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String] } ?? []
  let same = target.map {
    number("pid") == Int64($0.pid) && number("window_id") == Int64($0.window)
  } ?? false
  let reason = structured?.raw("degraded_reason")
  let whole = same && !isTrue(result, "isError") && !isTrue(structured, "degraded")
    && !isTrue(structured, "truncated") && (reason == nil || reason == Data("null".utf8))
  return DeltaReply(snapshot: structured?.string("snapshot_id"), whole: whole,
    status: structured?.string("since_status"), invalidated: invalidated)
}

func unchangedResult(_ request: DeltaRequest, snapshot: String, ageMs: Int64) -> [String: Any] {
  let structured: [String: Any] = [
    "pid": Int(request.target.pid), "window_id": Int(request.target.window), "snapshot_id": snapshot,
    "since_status": "no_change", "ax_revision": request.revision,
    "ax_unchanged": ["basis": "notifications", "tree_age_ms": ageMs] as [String: Any],
  ]
  let text = "No accessibility change was reported since the tree read \(ageMs) ms ago."
  return ["content": [["type": "text", "text": text]], "structuredContent": structured]
}
