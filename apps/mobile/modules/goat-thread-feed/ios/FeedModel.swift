import Foundation

/// UTF-8 byte-exact row identifier so Swift `Dictionary`/`Set`/`UICollectionViewDiffableDataSource`
/// never collapse canonically-equivalent strings (e.g. "caf\u{00E9}" vs "cafe\u{0301}") that Rust
/// and JS treat as distinct row IDs.
public struct ExactRowID: Hashable, Sendable {
  public let raw: String

  public init(_ raw: String) {
    self.raw = raw
  }

  public static func == (lhs: ExactRowID, rhs: ExactRowID) -> Bool {
    let lUtf8 = lhs.raw.utf8
    let rUtf8 = rhs.raw.utf8
    let count = lUtf8.count
    if count != rUtf8.count { return false }
    if count == 0 { return true }
    let fast = lUtf8.withContiguousStorageIfAvailable { lBuf -> Bool? in
      rUtf8.withContiguousStorageIfAvailable { rBuf -> Bool in
        guard let lb = lBuf.baseAddress, let rb = rBuf.baseAddress else { return true }
        return lb == rb || memcmp(lb, rb, count) == 0
      }
    }
    if let matched = fast ?? nil { return matched }
    return lUtf8.elementsEqual(rUtf8)
  }

  public func hash(into hasher: inout Hasher) {
    let utf8 = raw.utf8
    let hashed = utf8.withContiguousStorageIfAvailable { buf -> Bool in
      hasher.combine(bytes: UnsafeRawBufferPointer(buf))
      return true
    }
    if hashed == nil {
      // Bridged NSString fallback: feed the exact same combine(bytes:) path so Hashable stays invariant.
      let bytes = Array(utf8)
      bytes.withUnsafeBytes { hasher.combine(bytes: $0) }
    }
  }
}

/// JSON-shaped value held in `FeedRow.fields` for native cell rendering and theme decoding.
public enum JSONValue: Equatable, Sendable {
  case null
  case bool(Bool)
  case number(Double)
  case string(String)
  case array([JSONValue])
  case object([String: JSONValue])

  public static func parse(_ data: Data) -> JSONValue? {
    guard let raw = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else { return nil }
    return from(raw)
  }

  public static func from(_ raw: Any) -> JSONValue? {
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

  public var string: String? { if case .string(let value) = self { return value }; return nil }
  public var bool: Bool? { if case .bool(let value) = self { return value }; return nil }
  public var number: Double? { if case .number(let value) = self { return value }; return nil }
  public var array: [JSONValue]? { if case .array(let value) = self { return value }; return nil }
  public var object: [String: JSONValue]? { if case .object(let value) = self { return value }; return nil }

  /// A non-negative integer that a JS number represents exactly.
  public var count: Int? {
    guard case .number(let value) = self, value >= 0, value <= 9_007_199_254_740_991,
          value.rounded(.towardZero) == value else { return nil }
    return Int(value)
  }

  public subscript(key: String) -> JSONValue? { object?[key] }

  public func toFoundation() -> Any {
    switch self {
    case .null: return NSNull()
    case .bool(let v): return v
    case .number(let v): return v
    case .string(let v): return v
    case .array(let items): return items.map { $0.toFoundation() }
    case .object(let dict): return dict.mapValues { $0.toFoundation() }
    }
  }
}

public enum FeedKind: String, CaseIterable, Sendable {
  case user, assistant, reasoning, tool, diff, plan, approval, subagent, artifact, media, status, separator,
       botActivity, htmlRender, mcpApp

  public var lanes: [FeedLaneName] {
    switch self {
    case .user, .assistant, .reasoning, .status: return [.text]
    case .tool: return [.output]
    default: return []
    }
  }

  public var isWebView: Bool { self == .htmlRender || self == .mcpApp }
}

public enum FeedLaneName: String, CaseIterable, Sendable {
  case text, output
}

/// `{ base, value }` projected by Rust `goat2-client-core`.
public struct TextLane: Equatable, Sendable {
  public var base: Int
  public var value: String

  public init(base: Int, value: String) {
    self.base = base
    self.value = value
  }
}

public struct FeedRow: Equatable, Sendable {
  public let id: String
  public let kind: FeedKind
  public var text: TextLane?
  public var output: TextLane?
  /// Kind-specific fields projected from Rust for native cell rendering.
  public var fields: [String: JSONValue]

  public init(id: String, kind: FeedKind, text: TextLane?, output: TextLane?, fields: [String: JSONValue]) {
    self.id = id
    self.kind = kind
    self.text = text
    self.output = output
    self.fields = fields
  }

  public func lane(_ name: FeedLaneName) -> TextLane? { name == .text ? text : output }

  public mutating func setLane(_ name: FeedLaneName, _ lane: TextLane?) {
    if name == .text { text = lane } else { output = lane }
  }
}

public struct FeedDiff: Equatable, Sendable {
  public var reset: Bool
  public var inserted: [String]
  public var removed: [String]
  public var reloaded: [String]
  public var updated: [String]
  /// `id:lane` keys whose text changed in place.
  public var text: [String]

  public init(
    reset: Bool = false,
    inserted: [String] = [],
    removed: [String] = [],
    reloaded: [String] = [],
    updated: [String] = [],
    text: [String] = []
  ) {
    self.reset = reset
    self.inserted = inserted
    self.removed = removed
    self.reloaded = reloaded
    self.updated = updated
    self.text = text
  }
}

public enum FeedRejection: String, Error, Sendable {
  case revisionGap = "revision_gap"
  case offsetMismatch = "offset_mismatch"
  case unknownId = "unknown_id"
  case duplicateId = "duplicate_id"
  case invalid
}

public struct FeedRowPosition: Equatable, Sendable {
  public let id: String
  public let position: Int

  public init(id: String, position: Int) {
    self.id = id
    self.position = position
  }
}

public struct FeedTextLaneUpdate: Equatable, Sendable {
  public let id: String
  public let lane: FeedLaneName
  public let position: Int

  public init(id: String, lane: FeedLaneName, position: Int) {
    self.id = id
    self.lane = lane
    self.position = position
  }
}

public enum FeedTextLaneDelta: Equatable, Sendable {
  case append(id: String, lane: FeedLaneName, position: Int, text: String, base: Int)
  case replace(id: String, lane: FeedLaneName, position: Int, base: Int, value: String)
}

/// Precomputed native view commands projected by Rust `goat2-client-core::FeedReducer`.
public struct FeedViewCommands: Equatable, Sendable {
  public let reset: Bool
  public let structural: Bool
  public let resetForgottenIds: [String]
  public let resetKindChangedIds: [String]
  public let resetKeptSameKindCount: Int
  public let resetRemovedPositionsDesc: [Int]
  public let resetInsertedPositionsAsc: [FeedRowPosition]
  public let resetReboundPositionsAsc: [Int]
  public let removedPositionsDesc: [Int]
  public let insertedPositionsAsc: [FeedRowPosition]
  public let updatedPositions: [FeedRowPosition]
  public let textUpdates: [FeedTextLaneUpdate]
  public let prepended: Bool
  public let changesContentSize: Bool

  public init(
    reset: Bool = false,
    structural: Bool = false,
    resetForgottenIds: [String] = [],
    resetKindChangedIds: [String] = [],
    resetKeptSameKindCount: Int = 0,
    resetRemovedPositionsDesc: [Int] = [],
    resetInsertedPositionsAsc: [FeedRowPosition] = [],
    resetReboundPositionsAsc: [Int] = [],
    removedPositionsDesc: [Int] = [],
    insertedPositionsAsc: [FeedRowPosition] = [],
    updatedPositions: [FeedRowPosition] = [],
    textUpdates: [FeedTextLaneUpdate] = [],
    prepended: Bool = false,
    changesContentSize: Bool = false
  ) {
    self.reset = reset
    self.structural = structural
    self.resetForgottenIds = resetForgottenIds
    self.resetKindChangedIds = resetKindChangedIds
    self.resetKeptSameKindCount = resetKeptSameKindCount
    self.resetRemovedPositionsDesc = resetRemovedPositionsDesc
    self.resetInsertedPositionsAsc = resetInsertedPositionsAsc
    self.resetReboundPositionsAsc = resetReboundPositionsAsc
    self.removedPositionsDesc = removedPositionsDesc
    self.insertedPositionsAsc = insertedPositionsAsc
    self.updatedPositions = updatedPositions
    self.textUpdates = textUpdates
    self.prepended = prepended
    self.changesContentSize = changesContentSize
  }
}

public struct FeedAppliedDelta: Equatable, Sendable {
  public let fromRevision: Int
  public let revision: Int
  public let diff: FeedDiff
  public let commands: FeedViewCommands
  public let resetRows: [FeedRow]
  public let orderedIds: [String]
  public let changedRows: [FeedRow]
  public let textDeltas: [FeedTextLaneDelta]

  public init(
    fromRevision: Int,
    revision: Int,
    diff: FeedDiff,
    commands: FeedViewCommands,
    resetRows: [FeedRow] = [],
    orderedIds: [String] = [],
    changedRows: [FeedRow] = [],
    textDeltas: [FeedTextLaneDelta] = []
  ) {
    self.fromRevision = fromRevision
    self.revision = revision
    self.diff = diff
    self.commands = commands
    self.resetRows = resetRows
    self.orderedIds = orderedIds
    self.changedRows = changedRows
    self.textDeltas = textDeltas
  }
}

public enum FeedBackendOutcome: Equatable, Sendable {
  case applied(FeedAppliedDelta)
  case rejected(revision: Int, reason: FeedRejection, opIndex: Int)
}

public enum FeedBackendError: Error, Sendable {
  case unavailable
  case batchTooLarge(String)
  case poisoned
  case bridge(String)

  public var code: String {
    switch self {
    case .unavailable: return "ERR_FEED_BACKEND_UNAVAILABLE"
    case .batchTooLarge: return "ERR_FEED_BATCH_TOO_LARGE"
    case .poisoned: return "ERR_FEED_POISONED"
    case .bridge: return "ERR_FEED_DECODE"
    }
  }
}

public protocol FeedReducerBackend: AnyObject, Sendable {
  func applyBatchStructured(_ batch: [String: Any]) throws -> FeedBackendOutcome
  func applyBatchJson(_ rawJson: String) throws -> FeedBackendOutcome
  func reset() throws
}

/// Process-wide registry populated lazily by `GoatPenRsModule.OnCreate` (never calls into Rust at registration).
public final class FeedReducerRegistry: @unchecked Sendable {
  public static let shared = FeedReducerRegistry()

  private let lock = NSLock()
  private var factory: (@Sendable () -> any FeedReducerBackend)?

  private init() {}

  public func register(_ factory: @escaping @Sendable () -> any FeedReducerBackend) {
    lock.lock()
    self.factory = factory
    lock.unlock()
  }

  public func clearForTesting() {
    lock.lock()
    self.factory = nil
    lock.unlock()
  }

  public var isAvailable: Bool {
    lock.lock()
    defer { lock.unlock() }
    return factory != nil
  }

  public func makeBackend() -> (any FeedReducerBackend)? {
    lock.lock()
    let current = factory
    lock.unlock()
    return current?()
  }
}

public let feedApprovalDecisions = ["accept", "acceptForSession", "decline", "cancel"]

/// Dumb view mirror of Rust's `FeedReducer` state: holds only projected rows and applies Rust deltas in O(touched)/O(N).
public struct FeedModel: Sendable {
  public private(set) var revision = 0
  public private(set) var rows: [FeedRow] = []
  private var positions: [ExactRowID: Int] = [:]

  public init() {}

  public func row(id: String) -> FeedRow? { row(exactId: ExactRowID(id)) }

  public func row(exactId: ExactRowID) -> FeedRow? {
    positions[exactId].map { rows[$0] }
  }

  public func position(of id: String) -> Int? { positions[ExactRowID(id)] }

  public func position(of exactId: ExactRowID) -> Int? { positions[exactId] }

  public mutating func reset() {
    revision = 0
    rows = []
    positions = [:]
  }

  /// Commits a Rust-projected delta into the local view mirror. Returns `false` if `fromRevision` does not match.
  @discardableResult
  public mutating func commit(_ delta: FeedAppliedDelta) -> Bool {
    guard delta.fromRevision == revision else { return false }

    if delta.diff.reset {
      rows = delta.resetRows
      var nextPositions: [ExactRowID: Int] = [:]
      nextPositions.reserveCapacity(rows.count)
      for (index, row) in rows.enumerated() {
        nextPositions[ExactRowID(row.id)] = index
      }
      positions = nextPositions
      revision = delta.revision
      return true
    }

    if !delta.commands.structural {
      var changedById: [ExactRowID: FeedRow] = [:]
      changedById.reserveCapacity(delta.changedRows.count)
      for row in delta.changedRows {
        changedById[ExactRowID(row.id)] = row
      }
      for item in delta.commands.updatedPositions {
        guard item.position >= 0, item.position < rows.count,
              let updated = changedById[ExactRowID(item.id)] else { return false }
        rows[item.position] = updated
      }
      for laneDelta in delta.textDeltas {
        guard applyTextDelta(laneDelta, to: &rows) else { return false }
      }
      revision = delta.revision
      return true
    }

    var changedById: [ExactRowID: FeedRow] = [:]
    changedById.reserveCapacity(delta.changedRows.count)
    for row in delta.changedRows {
      changedById[ExactRowID(row.id)] = row
    }
    var nextRows: [FeedRow] = []
    nextRows.reserveCapacity(delta.orderedIds.count)
    var nextPositions: [ExactRowID: Int] = [:]
    nextPositions.reserveCapacity(delta.orderedIds.count)
    for (index, id) in delta.orderedIds.enumerated() {
      let key = ExactRowID(id)
      let resolved: FeedRow
      if let changed = changedById[key] {
        resolved = changed
      } else if let oldIndex = positions[key], oldIndex < rows.count {
        resolved = rows[oldIndex]
      } else {
        return false
      }
      nextRows.append(resolved)
      nextPositions[key] = index
    }
    for laneDelta in delta.textDeltas {
      guard applyTextDelta(laneDelta, to: &nextRows) else { return false }
    }
    rows = nextRows
    positions = nextPositions
    revision = delta.revision
    return true
  }

  private func applyTextDelta(_ laneDelta: FeedTextLaneDelta, to target: inout [FeedRow]) -> Bool {
    switch laneDelta {
    case let .append(id, lane, position, text, base):
      guard position >= 0, position < target.count, ExactRowID(target[position].id) == ExactRowID(id) else {
        return false
      }
      // Mutate stored lane in place (avoid copying TextLane out to a local var, which triggers Swift String COW copies).
      if lane == .text {
        if target[position].text != nil {
          target[position].text!.base = base
          target[position].text!.value.append(text)
        } else {
          target[position].text = TextLane(base: base, value: text)
        }
      } else {
        if target[position].output != nil {
          target[position].output!.base = base
          target[position].output!.value.append(text)
        } else {
          target[position].output = TextLane(base: base, value: text)
        }
      }
      return true
    case let .replace(id, lane, position, base, value):
      guard position >= 0, position < target.count, ExactRowID(target[position].id) == ExactRowID(id) else {
        return false
      }
      target[position].setLane(lane, TextLane(base: base, value: value))
      return true
    }
  }
}
