import Foundation

/// JSON as decoded from a row batch. Decoding runs off the main thread; the model applies on main.
enum JSONValue: Equatable, Sendable {
  case null
  case bool(Bool)
  case number(Double)
  case string(String)
  case array([JSONValue])
  case object([String: JSONValue])

  static func parse(_ data: Data) -> JSONValue? {
    guard let raw = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else { return nil }
    return from(raw)
  }

  static func from(_ raw: Any) -> JSONValue? {
    switch raw {
    case is NSNull: return .null
    case let number as NSNumber:
      if CFGetTypeID(number) == CFBooleanGetTypeID() { return .bool(number.boolValue) }
      return .number(number.doubleValue)
    case let string as String: return .string(string)
    case let array as [Any]:
      var values: [JSONValue] = []
      values.reserveCapacity(array.count)
      for item in array {
        guard let value = from(item) else { return nil }
        values.append(value)
      }
      return .array(values)
    case let dict as [String: Any]:
      var values: [String: JSONValue] = [:]
      for (key, item) in dict {
        guard let value = from(item) else { return nil }
        values[key] = value
      }
      return .object(values)
    default: return nil
    }
  }

  var string: String? { if case .string(let value) = self { return value }; return nil }
  var bool: Bool? { if case .bool(let value) = self { return value }; return nil }
  var number: Double? { if case .number(let value) = self { return value }; return nil }
  var array: [JSONValue]? { if case .array(let value) = self { return value }; return nil }
  var object: [String: JSONValue]? { if case .object(let value) = self { return value }; return nil }

  /// A non-negative integer that a JS number represents exactly.
  var count: Int? {
    guard case .number(let value) = self, value >= 0, value <= 9_007_199_254_740_991,
          value.rounded(.towardZero) == value else { return nil }
    return Int(value)
  }

  subscript(key: String) -> JSONValue? { object?[key] }
}

enum FeedKind: String, CaseIterable, Sendable {
  case user, assistant, reasoning, tool, diff, plan, approval, subagent, artifact, media, status, separator,
       botActivity, htmlRender, mcpApp

  var lanes: [FeedLaneName] {
    switch self {
    case .user, .assistant, .reasoning, .status: return [.text]
    case .tool: return [.output]
    default: return []
    }
  }

  var isWebView: Bool { self == .htmlRender || self == .mcpApp }
}

enum FeedLaneName: String, CaseIterable, Sendable {
  case text, output
}

/// `{ base, value }` of `goat2-client-core` `ChangeBatch`; `units` caches `value.utf16.count`.
struct TextLane: Equatable, Sendable {
  var base: Int
  var value: String
  var units: Int

  init(base: Int, value: String) {
    self.init(base: base, value: value, units: value.utf16.count)
  }

  init(base: Int, value: String, units: Int) {
    self.base = base
    self.value = value
    self.units = units
  }

  var end: Int { base + units }
}

struct FeedRow: Equatable, Sendable {
  let id: String
  let kind: FeedKind
  var text: TextLane?
  var output: TextLane?
  /// Every field as sent (kind-specific fields are read by the cells).
  var fields: [String: JSONValue]

  func lane(_ name: FeedLaneName) -> TextLane? { name == .text ? text : output }

  mutating func setLane(_ name: FeedLaneName, _ lane: TextLane?) {
    if name == .text { text = lane } else { output = lane }
  }
}

struct FeedDiff: Equatable, Sendable {
  var reset = false
  var inserted: [String] = []
  var removed: [String] = []
  var reloaded: [String] = []
  var updated: [String] = []
  /// `id:lane` keys whose text changed in place.
  var text: [String] = []
}

enum FeedRejection: String, Error, Sendable {
  case revisionGap = "revision_gap"
  case offsetMismatch = "offset_mismatch"
  case unknownId = "unknown_id"
  case duplicateId = "duplicate_id"
  case invalid
}

enum FeedBatchOutcome: Equatable, Sendable {
  case applied(revision: Int, diff: FeedDiff)
  case rejected(revision: Int, reason: FeedRejection, opIndex: Int)
}

private enum FieldType {
  case string, bool, count, height, status, tone, url, strings, decisions, planItems, mediaItems, actions
}

private let schemas: [FeedKind: (required: [String: FieldType], optional: [String: FieldType])] = [
  .user: ([:], ["pending": .bool, "timestamp": .string, "meta": .string, "actions": .actions]),
  .assistant: ([:], ["streaming": .bool, "model": .string, "meta": .string, "actions": .actions]),
  .reasoning: ([:], ["collapsed": .bool, "label": .string]),
  .tool: (["title": .string, "status": .status], ["summary": .string, "collapsed": .bool, "finished": .bool]),
  .diff: (["path": .string, "additions": .count, "deletions": .count], ["turnId": .string]),
  .plan: (["title": .string, "items": .planItems], [:]),
  .approval: (["requestId": .string, "title": .string, "decisions": .decisions, "labels": .strings],
              ["detail": .string, "command": .string, "resolved": .bool]),
  .subagent: (["threadId": .string, "title": .string, "status": .status], ["detail": .string, "canSteer": .bool, "steerLabel": .string]),
  .artifact: (["artifactId": .string, "title": .string], ["subtitle": .string, "templateId": .string, "templateLabel": .string]),
  .media: (["items": .mediaItems], [:]),
  .status: (["tone": .tone], [:]),
  .separator: (["label": .string], [:]),
  .botActivity: (["threadId": .string, "title": .string, "status": .status], ["machine": .string, "detail": .string]),
  .htmlRender: (["uri": .url, "title": .string, "height": .height], ["preloadScript": .string, "themeScript": .string, "restoreLabel": .string]),
  .mcpApp: (["title": .string, "appUri": .url, "document": .string, "frameDomains": .strings, "height": .height], ["restoreLabel": .string]),
]

let feedApprovalDecisions = ["accept", "acceptForSession", "decline", "cancel"]
private let workStatuses: Set<String> = ["running", "waiting", "done", "failed"]
private let statusTones: Set<String> = ["info", "warning", "danger"]

/// An http(s) URL with a host and no user info, control characters or whitespace.
func feedIsHttpUrl(_ value: String) -> Bool {
  let lower = value.lowercased()
  let rest: Substring
  if lower.hasPrefix("https://") { rest = value.dropFirst(8) } else if lower.hasPrefix("http://") { rest = value.dropFirst(7) } else { return false }
  if value.utf16.contains(where: { $0 <= 0x20 || $0 == 0x7f }) { return false }
  let authority = rest.prefix { $0 != "/" && $0 != "?" && $0 != "#" }
  return !authority.isEmpty && !authority.contains("@")
}

private func fieldIsValid(_ type: FieldType, _ value: JSONValue?) -> Bool {
  guard let value else { return false }
  switch type {
  case .string: return value.string != nil
  case .bool: return value.bool != nil
  case .count: return value.count != nil
  case .height: if let number = value.number { return number.isFinite && number > 0 }; return false
  case .status: return value.string.map(workStatuses.contains) ?? false
  case .tone: return value.string.map(statusTones.contains) ?? false
  case .url: return value.string.map(feedIsHttpUrl) ?? false
  case .strings: return value.array?.allSatisfy { $0.string != nil } ?? false
  case .decisions:
    guard let items = value.array, !items.isEmpty else { return false }
    let names = items.compactMap(\.string)
    return names.count == items.count && Set(names).count == names.count && names.allSatisfy(feedApprovalDecisions.contains)
  case .planItems:
    return value.array?.allSatisfy { item in
      item["text"]?.string != nil && ["pending", "active", "done"].contains(item["state"]?.string ?? "")
    } ?? false
  case .mediaItems:
    return value.array?.allSatisfy { item in
      item["id"]?.string != nil && item["label"]?.string != nil
        && ["image", "video", "file"].contains(item["kind"]?.string ?? "")
    } ?? false
  case .actions:
    return value.array?.allSatisfy { item in
      !(item["id"]?.string ?? "").isEmpty && item["label"]?.string != nil
        && (item["symbol"] == nil || item["symbol"]?.string != nil)
    } ?? false
  }
}

/// The row if it satisfies its kind's schema (same rules as the TS reference `validateRow`).
func feedValidateRow(_ value: JSONValue?) -> FeedRow? {
  guard let object = value?.object, let id = object["id"]?.string, !id.isEmpty,
        let kind = object["kind"]?.string.flatMap(FeedKind.init(rawValue:)),
        let schema = schemas[kind] else { return nil }
  var lanes: [FeedLaneName: TextLane] = [:]
  for name in FeedLaneName.allCases {
    guard let raw = object[name.rawValue] else { continue }
    guard kind.lanes.contains(name), let base = raw["base"]?.count, let text = raw["value"]?.string else { return nil }
    lanes[name] = TextLane(base: base, value: text)
  }
  for (field, type) in schema.required where !fieldIsValid(type, object[field]) { return nil }
  for (field, type) in schema.optional where object[field] != nil && !fieldIsValid(type, object[field]) { return nil }
  // Every approval button has a localized title.
  if kind == .approval, object["labels"]?.array?.count != object["decisions"]?.array?.count { return nil }
  return FeedRow(id: id, kind: kind, text: lanes[.text], output: lanes[.output], fields: object)
}

private func isHighSurrogate(_ unit: UInt16) -> Bool { unit >= 0xD800 && unit <= 0xDBFF }
private func isLowSurrogate(_ unit: UInt16) -> Bool { unit >= 0xDC00 && unit <= 0xDFFF }

/// The feed's rows and revision. `apply` is all-or-nothing and returns the exact list diff.
struct FeedModel: Sendable {
  private(set) var revision = 0
  private(set) var rows: [FeedRow] = []
  private var positions: [String: Int] = [:]

  func row(id: String) -> FeedRow? { positions[id].map { rows[$0] } }

  func position(of id: String) -> Int? { positions[id] }

  mutating func apply(_ batch: JSONValue) -> FeedBatchOutcome {
    guard let from = batch["fromRevision"]?.count, let to = batch["revision"]?.count,
          let ops = batch["ops"]?.array else {
      return .rejected(revision: revision, reason: .invalid, opIndex: -1)
    }
    if from != revision { return .rejected(revision: revision, reason: .revisionGap, opIndex: -1) }
    if to <= from { return .rejected(revision: revision, reason: .invalid, opIndex: -1) }
    var work = Work(rows: rows, positions: positions)
    for (index, op) in ops.enumerated() {
      do { try work.apply(op) } catch let reason as FeedRejection {
        return .rejected(revision: revision, reason: reason, opIndex: index)
      } catch {
        return .rejected(revision: revision, reason: .invalid, opIndex: index)
      }
    }
    work.finish()
    let diff = work.diff(from: rows)
    rows = work.rows
    positions = work.positions
    revision = to
    return .applied(revision: to, diff: diff)
  }

  /// The rows' order as links between ids, for a batch's structural ops: an insert or remove costs the rows it names,
  /// where moving them in an array and indexing every position again cost O(rows) per op (O(rows x ops) on the main
  /// thread for a catch-up batch after a return from the background).
  private struct LinkedRows {
    var rowById: [String: FeedRow] = [:]
    var next: [String: String] = [:]
    var prev: [String: String] = [:]
    var head: String?
    var tail: String?

    init(_ rows: [FeedRow]) {
      rowById.reserveCapacity(rows.count)
      for row in rows { link(row, after: tail) }
    }

    mutating func link(_ row: FeedRow, after: String?) {
      let following: String?
      if let after { following = next[after] } else { following = head }
      rowById[row.id] = row
      prev[row.id] = after
      next[row.id] = following
      if let after { next[after] = row.id } else { head = row.id }
      if let following { prev[following] = row.id } else { tail = row.id }
    }

    mutating func unlink(_ id: String) {
      let before = prev.removeValue(forKey: id)
      let after = next.removeValue(forKey: id)
      rowById[id] = nil
      if let before { next[before] = after } else { head = after }
      if let after { prev[after] = before } else { tail = before }
    }

    var ordered: [FeedRow] {
      var out: [FeedRow] = []
      out.reserveCapacity(rowById.count)
      var cursor = head
      while let id = cursor, let row = rowById[id] {
        out.append(row)
        cursor = next[id]
      }
      return out
    }
  }

  private struct Work {
    var rows: [FeedRow]
    var positions: [String: Int]
    /// Set by the batch's first insert or remove; `finish` lays it back out as `rows`.
    var linked: LinkedRows?
    var removedDuringBatch = Set<String>()
    var updated = Set<String>()
    var textKeys = Set<String>()
    var reset = false

    mutating func reindex() {
      positions.removeAll(keepingCapacity: true)
      for (index, row) in rows.enumerated() { positions[row.id] = index }
    }

    mutating func finish() {
      guard let linked else { return }
      rows = linked.ordered
      self.linked = nil
      reindex()
    }

    func contains(_ id: String) -> Bool {
      if let linked { return linked.rowById[id] != nil }
      return positions[id] != nil
    }

    func row(_ id: String) -> FeedRow? {
      if let linked { return linked.rowById[id] }
      return positions[id].map { rows[$0] }
    }

    mutating func setRow(_ row: FeedRow) {
      if linked != nil { linked?.rowById[row.id] = row } else if let position = positions[row.id] { rows[position] = row }
    }

    mutating func linkedRows() -> LinkedRows {
      if let linked { return linked }
      let made = LinkedRows(rows)
      linked = made
      return made
    }

    mutating func apply(_ op: JSONValue) throws {
      guard let object = op.object else { throw FeedRejection.invalid }
      switch object["op"]?.string {
      case "insert":
        guard let afterRaw = object["afterId"], let rawRows = object["rows"]?.array,
              afterRaw == .null || afterRaw.string != nil else { throw FeedRejection.invalid }
        var incoming: [FeedRow] = []
        for raw in rawRows {
          guard let row = feedValidateRow(raw) else { throw FeedRejection.invalid }
          incoming.append(row)
        }
        var seen = Set<String>()
        for row in incoming {
          if seen.contains(row.id) || contains(row.id) { throw FeedRejection.duplicateId }
          seen.insert(row.id)
        }
        let after = afterRaw.string
        if let after, !contains(after) { throw FeedRejection.unknownId }
        var order = linkedRows()
        linked = nil
        var anchor = after
        for row in incoming {
          order.link(row, after: anchor)
          anchor = row.id
        }
        linked = order
      case "appendText":
        guard let id = object["id"]?.string, let lane = object["lane"]?.string.flatMap(FeedLaneName.init(rawValue:)),
              let offset = object["offset"]?.count, let base = object["base"]?.count,
              let text = object["text"]?.string else { throw FeedRejection.invalid }
        guard var row = row(id) else { throw FeedRejection.unknownId }
        guard row.kind.lanes.contains(lane) else { throw FeedRejection.invalid }
        let held = row.lane(lane) ?? TextLane(base: 0, value: "")
        if offset != held.end { throw FeedRejection.offsetMismatch }
        if base < held.base { throw FeedRejection.invalid }
        let joined = held.value + text
        let joinedUnits = held.units + text.utf16.count
        let drop = base - held.base
        if drop > joinedUnits { throw FeedRejection.invalid }
        var next = TextLane(base: base, value: joined, units: joinedUnits)
        if drop > 0 {
          let utf16 = joined.utf16
          let cut = utf16.index(utf16.startIndex, offsetBy: drop)
          if drop < joinedUnits, isHighSurrogate(utf16[utf16.index(before: cut)]), isLowSurrogate(utf16[cut]) {
            throw FeedRejection.invalid
          }
          guard let start = cut.samePosition(in: joined.unicodeScalars) else { throw FeedRejection.invalid }
          next.value = String(joined.unicodeScalars[start...])
          next.units = joinedUnits - drop
        }
        row.setLane(lane, next)
        setRow(row)
        textKeys.insert(id + ":" + lane.rawValue)
      case "replaceText":
        guard let id = object["id"]?.string, let lane = object["lane"]?.string.flatMap(FeedLaneName.init(rawValue:)),
              let base = object["base"]?.count, let text = object["text"]?.string else { throw FeedRejection.invalid }
        guard var row = row(id) else { throw FeedRejection.unknownId }
        guard row.kind.lanes.contains(lane) else { throw FeedRejection.invalid }
        row.setLane(lane, TextLane(base: base, value: text))
        setRow(row)
        textKeys.insert(id + ":" + lane.rawValue)
      case "updateItem":
        guard var incoming = feedValidateRow(object["row"]) else { throw FeedRejection.invalid }
        guard let held = row(incoming.id) else { throw FeedRejection.unknownId }
        guard held.kind == incoming.kind else { throw FeedRejection.invalid }
        if incoming.text == nil { incoming.text = held.text }
        if incoming.output == nil { incoming.output = held.output }
        setRow(incoming)
        updated.insert(incoming.id)
      case "remove":
        guard let raw = object["ids"]?.array else { throw FeedRejection.invalid }
        let ids = raw.compactMap(\.string)
        guard ids.count == raw.count, Set(ids).count == ids.count else { throw FeedRejection.invalid }
        for id in ids where !contains(id) { throw FeedRejection.unknownId }
        var order = linkedRows()
        linked = nil
        for id in ids { order.unlink(id) }
        linked = order
        removedDuringBatch.formUnion(ids)
      case "resetWindow":
        guard let rawRows = object["rows"]?.array else { throw FeedRejection.invalid }
        var incoming: [FeedRow] = []
        for raw in rawRows {
          guard let row = feedValidateRow(raw) else { throw FeedRejection.invalid }
          incoming.append(row)
        }
        if Set(incoming.map(\.id)).count != incoming.count { throw FeedRejection.duplicateId }
        rows = incoming
        linked = nil
        reindex()
        reset = true
      default:
        throw FeedRejection.invalid
      }
    }

    func diff(from old: [FeedRow]) -> FeedDiff {
      var diff = FeedDiff()
      if reset { diff.reset = true; return diff }
      let oldIds = Set(old.map(\.id))
      for row in rows {
        if !oldIds.contains(row.id) { diff.inserted.append(row.id) }
        else if removedDuringBatch.contains(row.id) { diff.reloaded.append(row.id) }
        else if updated.contains(row.id) { diff.updated.append(row.id) }
        else {
          for lane in FeedLaneName.allCases where textKeys.contains(row.id + ":" + lane.rawValue) {
            diff.text.append(row.id + ":" + lane.rawValue)
          }
        }
      }
      diff.removed = old.filter { positions[$0.id] == nil }.map(\.id)
      return diff
    }
  }
}
