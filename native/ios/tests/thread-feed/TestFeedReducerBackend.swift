import Foundation

/// Strictly test-only in-memory `FeedReducerBackend` for isolated UIKit layout tests (`tests/run-ios.sh`)
/// compiled without `GoatPenRs` / Rust. Real Rust↔Swift conformance is verified by `FeedReducerConformanceSmoke.swift`.
final class TestFeedReducerBackend: FeedReducerBackend, @unchecked Sendable {
  private let lock = NSLock()
  private var revision = 0
  private var rows: [FeedRow] = []

  @Sendable static func make() -> any FeedReducerBackend { TestFeedReducerBackend() }

  func reset() throws {
    lock.lock()
    revision = 0
    rows = []
    lock.unlock()
  }

  func applyBatchStructured(_ batch: [String: Any]) throws -> FeedBackendOutcome {
    guard let json = JSONValue.from(batch) else {
      return .rejected(revision: currentRev(), reason: .invalid, opIndex: -1)
    }
    return apply(json)
  }

  func applyBatchJson(_ rawJson: String) throws -> FeedBackendOutcome {
    guard let json = JSONValue.parse(Data(rawJson.utf8)) else {
      return .rejected(revision: currentRev(), reason: .invalid, opIndex: -1)
    }
    return apply(json)
  }

  private func currentRev() -> Int {
    lock.lock()
    defer { lock.unlock() }
    return revision
  }

  private func apply(_ batch: JSONValue) -> FeedBackendOutcome {
    lock.lock()
    defer { lock.unlock() }
    guard let from = batch["fromRevision"]?.count, let to = batch["revision"]?.count,
          let ops = batch["ops"]?.array else {
      return .rejected(revision: revision, reason: .invalid, opIndex: -1)
    }
    if from != revision { return .rejected(revision: revision, reason: .revisionGap, opIndex: -1) }
    if to <= from { return .rejected(revision: revision, reason: .invalid, opIndex: -1) }

    let oldRows = rows
    var next = rows
    var isReset = false
    var removedSet: Set<ExactRowID> = []
    var updatedSet: Set<ExactRowID> = []
    struct ExactLaneKey: Hashable {
      let id: ExactRowID
      let lane: FeedLaneName
    }
    var textTouched: [(ExactRowID, FeedLaneName)] = []
    var pureAppends: [ExactLaneKey: (text: String, base: Int)] = [:]
    var replacedLanes: Set<ExactLaneKey> = []

    func parseRow(_ raw: JSONValue) -> FeedRow? {
      guard let obj = raw.object, let id = obj["id"]?.string, !id.isEmpty,
            let kind = obj["kind"]?.string.flatMap(FeedKind.init(rawValue:)) else { return nil }
      let text = obj["text"].flatMap { v -> TextLane? in
        guard let b = v["base"]?.count, let s = v["value"]?.string else { return nil }
        return TextLane(base: b, value: s)
      }
      let output = obj["output"].flatMap { v -> TextLane? in
        guard let b = v["base"]?.count, let s = v["value"]?.string else { return nil }
        return TextLane(base: b, value: s)
      }
      return FeedRow(id: id, kind: kind, text: text, output: output, fields: obj)
    }

    for (idx, op) in ops.enumerated() {
      switch op["op"]?.string {
      case "resetWindow":
        guard let rawRows = op["rows"]?.array else { return .rejected(revision: revision, reason: .invalid, opIndex: idx) }
        var parsed: [FeedRow] = []
        var seen: Set<ExactRowID> = []
        for raw in rawRows {
          guard let row = parseRow(raw) else { return .rejected(revision: revision, reason: .invalid, opIndex: idx) }
          if !seen.insert(ExactRowID(row.id)).inserted { return .rejected(revision: revision, reason: .duplicateId, opIndex: idx) }
          parsed.append(row)
        }
        next = parsed
        isReset = true
        removedSet.removeAll()
        updatedSet.removeAll()
        textTouched.removeAll()
        pureAppends.removeAll()
        replacedLanes.removeAll()

      case "insert":
        guard let rawRows = op["rows"]?.array, let afterVal = op["afterId"] else {
          return .rejected(revision: revision, reason: .invalid, opIndex: idx)
        }
        let insertAt: Int
        if afterVal == .null {
          insertAt = 0
        } else if let afterId = afterVal.string {
          guard let pos = next.firstIndex(where: { ExactRowID($0.id) == ExactRowID(afterId) }) else {
            return .rejected(revision: revision, reason: .unknownId, opIndex: idx)
          }
          insertAt = pos + 1
        } else {
          return .rejected(revision: revision, reason: .invalid, opIndex: idx)
        }
        var parsed: [FeedRow] = []
        for raw in rawRows {
          guard let row = parseRow(raw) else { return .rejected(revision: revision, reason: .invalid, opIndex: idx) }
          if next.contains(where: { ExactRowID($0.id) == ExactRowID(row.id) }) || parsed.contains(where: { ExactRowID($0.id) == ExactRowID(row.id) }) {
            return .rejected(revision: revision, reason: .duplicateId, opIndex: idx)
          }
          parsed.append(row)
        }
        next.insert(contentsOf: parsed, at: insertAt)

      case "remove":
        guard let rawIds = op["ids"]?.array else { return .rejected(revision: revision, reason: .invalid, opIndex: idx) }
        for rawId in rawIds {
          guard let id = rawId.string,
                let pos = next.firstIndex(where: { ExactRowID($0.id) == ExactRowID(id) }) else {
            return .rejected(revision: revision, reason: .unknownId, opIndex: idx)
          }
          next.remove(at: pos)
          removedSet.insert(ExactRowID(id))
        }

      case "updateItem":
        guard let rawRow = op["row"], var row = parseRow(rawRow),
              let pos = next.firstIndex(where: { ExactRowID($0.id) == ExactRowID(row.id) }) else {
          return .rejected(revision: revision, reason: .unknownId, opIndex: idx)
        }
        if next[pos].kind != row.kind { return .rejected(revision: revision, reason: .invalid, opIndex: idx) }
        if row.text == nil { row.text = next[pos].text }
        if row.output == nil { row.output = next[pos].output }
        next[pos] = row
        updatedSet.insert(ExactRowID(row.id))

      case "appendText":
        guard let id = op["id"]?.string, let lane = op["lane"]?.string.flatMap(FeedLaneName.init(rawValue:)),
              let offset = op["offset"]?.count, let text = op["text"]?.string, let base = op["base"]?.count,
              let pos = next.firstIndex(where: { ExactRowID($0.id) == ExactRowID(id) }) else {
          return .rejected(revision: revision, reason: .invalid, opIndex: idx)
        }
        var current = next[pos].lane(lane) ?? TextLane(base: 0, value: "")
        let end = current.base + current.value.utf16.count
        if offset != end { return .rejected(revision: revision, reason: .offsetMismatch, opIndex: idx) }
        current.value += text
        let laneKey = ExactLaneKey(id: ExactRowID(id), lane: lane)
        let trimmed = base > current.base
        if trimmed {
          let drop = base - current.base
          let utf16 = current.value.utf16
          if let cut = utf16.index(utf16.startIndex, offsetBy: drop, limitedBy: utf16.endIndex) {
            current.value = String(current.value[cut...])
            current.base = base
          }
          replacedLanes.insert(laneKey)
          pureAppends.removeValue(forKey: laneKey)
        } else if !replacedLanes.contains(laneKey) {
          if var existing = pureAppends[laneKey] {
            existing.text += text
            existing.base = current.base
            pureAppends[laneKey] = existing
          } else {
            pureAppends[laneKey] = (text, current.base)
          }
        }
        next[pos].setLane(lane, current)
        textTouched.append((ExactRowID(id), lane))

      case "replaceText":
        guard let id = op["id"]?.string, let lane = op["lane"]?.string.flatMap(FeedLaneName.init(rawValue:)),
              let base = op["base"]?.count, let text = op["text"]?.string,
              let pos = next.firstIndex(where: { ExactRowID($0.id) == ExactRowID(id) }) else {
          return .rejected(revision: revision, reason: .invalid, opIndex: idx)
        }
        next[pos].setLane(lane, TextLane(base: base, value: text))
        let laneKey = ExactLaneKey(id: ExactRowID(id), lane: lane)
        replacedLanes.insert(laneKey)
        pureAppends.removeValue(forKey: laneKey)
        textTouched.append((ExactRowID(id), lane))

      default:
        return .rejected(revision: revision, reason: .invalid, opIndex: idx)
      }
    }

    rows = next
    let prevRev = revision
    revision = to

    let prepended = oldRows.first.flatMap { first in next.firstIndex(where: { ExactRowID($0.id) == ExactRowID(first.id) }) }.map { $0 > 0 } ?? false

    if isReset {
      let newById = Dictionary(uniqueKeysWithValues: next.map { (ExactRowID($0.id), $0) })
      var forgotten: [String] = []
      var kindChanged: [String] = []
      var keptSame = 0
      for old in oldRows {
        let key = ExactRowID(old.id)
        if let after = newById[key] {
          if after.kind != old.kind {
            forgotten.append(old.id)
            kindChanged.append(old.id)
          } else {
            keptSame += 1
          }
        } else {
          forgotten.append(old.id)
        }
      }
      return .applied(FeedAppliedDelta(
        fromRevision: prevRev,
        revision: to,
        diff: FeedDiff(reset: true),
        commands: FeedViewCommands(
          reset: true,
          structural: true,
          resetForgottenIds: forgotten,
          resetKindChangedIds: kindChanged,
          resetKeptSameKindCount: keptSame,
          prepended: prepended,
          changesContentSize: true
        ),
        resetRows: next
      ))
    }

    let oldById = Dictionary(uniqueKeysWithValues: oldRows.enumerated().map { (ExactRowID($1.id), ($0, $1)) })
    let newById = Dictionary(uniqueKeysWithValues: next.enumerated().map { (ExactRowID($1.id), ($0, $1)) })
    var inserted: [String] = []
    var reloaded: [String] = []
    var updated: [String] = []
    var removed: [String] = []
    var insertedPos: [FeedRowPosition] = []
    var updatedPos: [FeedRowPosition] = []
    var removedPos: [Int] = []
    var changedRows: [FeedRow] = []

    for (pos, row) in next.enumerated() {
      let key = ExactRowID(row.id)
      if oldById[key] == nil {
        inserted.append(row.id)
        insertedPos.append(FeedRowPosition(id: row.id, position: pos))
        changedRows.append(row)
      } else if removedSet.contains(key) {
        reloaded.append(row.id)
        insertedPos.append(FeedRowPosition(id: row.id, position: pos))
        changedRows.append(row)
      } else if updatedSet.contains(key) {
        updated.append(row.id)
        updatedPos.append(FeedRowPosition(id: row.id, position: pos))
        changedRows.append(row)
      }
    }
    for (pos, old) in oldRows.enumerated().reversed() {
      let key = ExactRowID(old.id)
      if newById[key] == nil {
        removed.append(old.id)
        removedPos.append(pos)
      } else if removedSet.contains(key) {
        removedPos.append(pos)
      }
    }
    removed.reverse()

    let excludedText = Set((inserted + reloaded + updated).map(ExactRowID.init))
    var seenText: Set<ExactLaneKey> = []
    var textKeys: [String] = []
    var textUpdates: [FeedTextLaneUpdate] = []
    var textDeltas: [FeedTextLaneDelta] = []
    for (key, lane) in textTouched {
      guard !excludedText.contains(key), let (pos, row) = newById[key], let laneVal = row.lane(lane) else { continue }
      let laneKey = ExactLaneKey(id: key, lane: lane)
      if seenText.insert(laneKey).inserted {
        textKeys.append("\(row.id):\(lane.rawValue)")
        textUpdates.append(FeedTextLaneUpdate(id: row.id, lane: lane, position: pos))
        if let appended = pureAppends[laneKey] {
          textDeltas.append(.append(id: row.id, lane: lane, position: pos, text: appended.text, base: appended.base))
        } else {
          textDeltas.append(.replace(id: row.id, lane: lane, position: pos, base: laneVal.base, value: laneVal.value))
        }
      }
    }

    let structural = !(inserted.isEmpty && removed.isEmpty && reloaded.isEmpty)
    return .applied(FeedAppliedDelta(
      fromRevision: prevRev,
      revision: to,
      diff: FeedDiff(reset: false, inserted: inserted, removed: removed, reloaded: reloaded, updated: updated, text: textKeys),
      commands: FeedViewCommands(
        reset: false,
        structural: structural,
        removedPositionsDesc: removedPos,
        insertedPositionsAsc: insertedPos,
        updatedPositions: updatedPos,
        textUpdates: textUpdates,
        prepended: prepended,
        changesContentSize: structural || !updated.isEmpty || !textUpdates.isEmpty
      ),
      orderedIds: structural ? next.map(\.id) : [],
      changedRows: changedRows,
      textDeltas: textDeltas
    ))
  }
}
