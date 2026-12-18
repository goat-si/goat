#if !SWIFT_PACKAGE || canImport(GoatClientCore)
#if canImport(GoatClientCore)
import GoatClientCore
#endif
import Foundation
#if canImport(GoatThreadFeedNative)
import GoatThreadFeedNative
#elseif canImport(GoatThreadFeedCore)
import GoatThreadFeedCore
#endif

/// Swift 6 bridge connecting `GoatThreadFeedNative`'s dumb view to the Rust SSOT `FeedReducerHandle`.
///
/// Registration via `GoatFeedReducerBridge.make` runs zero Rust code at app launch; the underlying
/// `FeedReducerHandle` is instantiated lazily on the first batch call.
public final class GoatFeedReducerBridge: FeedReducerBackend, @unchecked Sendable {
  private static let maxSafeInteger: Double = 9_007_199_254_740_991.0
  private static let maxOps = 65_536
  private static let maxRows = 65_536
  private static let maxBytes = 32 * 1024 * 1024
  private static let maxRemoveIds = 65_536
  private static let maxNestedItems = 4_096

  private let lock = NSLock()
  private var handle: FeedReducerHandle?

  public init() {}

  /// Named factory reference passed to `FeedReducerRegistry.shared.register(GoatFeedReducerBridge.make)`.
  public static func make() -> any FeedReducerBackend {
    GoatFeedReducerBridge()
  }

  private func ensureHandle() -> FeedReducerHandle {
    lock.lock()
    defer { lock.unlock() }
    if let existing = handle { return existing }
    let created = FeedReducerHandle()
    handle = created
    return created
  }

  public func applyBatchStructured(_ batch: [String: Any]) throws -> FeedBackendOutcome {
    let input = try Self.decodeBatchInput(batch)
    let reducer = ensureHandle()
    return try Self.translateResult { try reducer.applyBatchInput(batch: input) }
  }

  public func applyBatchJson(_ rawJson: String) throws -> FeedBackendOutcome {
    if rawJson.utf8.count > Self.maxBytes {
      throw FeedBackendError.batchTooLarge("raw JSON length exceeds \(Self.maxBytes) bytes")
    }
    let reducer = ensureHandle()
    return try Self.translateResult { try reducer.applyBatchJson(rawJson: rawJson) }
  }

  public func reset() throws {
    let reducer = ensureHandle()
    do {
      try reducer.reset()
    } catch let error as ClientCoreError {
      throw Self.mapCoreError(error)
    }
  }

  private static func translateResult(_ call: () throws -> FfiFeedApplyOutcome) throws -> FeedBackendOutcome {
    do {
      return fromFfiOutcome(try call())
    } catch let error as ClientCoreError {
      throw mapCoreError(error)
    }
  }

  private static func mapCoreError(_ error: ClientCoreError) -> FeedBackendError {
    switch error {
    case .BatchTooLarge(let frames, let max):
      return .batchTooLarge("batch payload \(frames) exceeds max \(max)")
    case .Poisoned:
      return .poisoned
    default:
      return .bridge(String(describing: error))
    }
  }

  // MARK: - Structured dictionary -> FfiRowBatchInput (exact first-error & type parity)

  private struct Budget {
    var rows = 0
    var bytes = 0

    mutating func addBytes(_ count: Int) throws {
      bytes += count
      if bytes > GoatFeedReducerBridge.maxBytes {
        throw FeedBackendError.batchTooLarge("structured batch exceeds \(GoatFeedReducerBridge.maxBytes) bytes")
      }
    }

    mutating func addRow() throws {
      rows += 1
      if rows > GoatFeedReducerBridge.maxRows {
        throw FeedBackendError.batchTooLarge("structured batch exceeds \(GoatFeedReducerBridge.maxRows) rows")
      }
    }

    func checkRemainingRows(_ incomingCount: Int) throws {
      if incomingCount > GoatFeedReducerBridge.maxRows - rows {
        throw FeedBackendError.batchTooLarge("structured batch exceeds \(GoatFeedReducerBridge.maxRows) rows")
      }
    }

    func checkNested(_ count: Int) throws {
      if count > GoatFeedReducerBridge.maxNestedItems {
        throw FeedBackendError.batchTooLarge("nested row items \(count) exceeds \(GoatFeedReducerBridge.maxNestedItems)")
      }
    }
  }

  private static func isBoolNumber(_ value: Any) -> Bool {
    guard let number = value as? NSNumber else { return false }
    return CFGetTypeID(number) == CFBooleanGetTypeID()
  }

  private static func exactBool(_ value: Any?) -> Bool? {
    guard let value, let number = value as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID() else {
      return nil
    }
    return number.boolValue
  }

  private static func exactDouble(_ value: Any?) -> Double? {
    guard let value, !isBoolNumber(value), let number = value as? NSNumber else { return nil }
    return number.doubleValue
  }

  private static func exactSafeCount(_ value: Any?) -> UInt64? {
    guard let d = exactDouble(value), d.isFinite, d >= 0, d <= maxSafeInteger, d.rounded(.towardZero) == d else {
      return nil
    }
    return UInt64(d)
  }

  private static func exactString(_ value: Any?, budget: inout Budget) throws -> String? {
    guard let s = value as? String else { return nil }
    try budget.addBytes(s.utf8.count)
    return s
  }

  private static func optionalString(_ dict: [String: Any], key: String, budget: inout Budget) throws -> (ok: Bool, value: String?) {
    guard let raw = dict[key] else { return (true, nil) }
    guard let s = try exactString(raw, budget: &budget) else { return (false, nil) }
    return (true, s)
  }

  private static func optionalBool(_ dict: [String: Any], key: String) -> (ok: Bool, value: Bool?) {
    guard let raw = dict[key] else { return (true, nil) }
    guard let b = exactBool(raw) else { return (false, nil) }
    return (true, b)
  }

  private static func decodeBatchInput(_ batch: [String: Any]) throws -> FfiRowBatchInput {
    guard let fromRev = exactSafeCount(batch["fromRevision"]),
          let rev = exactSafeCount(batch["revision"]),
          let rawOps = batch["ops"] as? [Any] else {
      return FfiRowBatchInput(headerValid: false, fromRevision: 0, revision: 0, ops: [], hasMore: false)
    }
    if rawOps.count > maxOps {
      throw FeedBackendError.batchTooLarge("ops \(rawOps.count) exceeds max \(maxOps)")
    }
    let hasMore = exactBool(batch["hasMore"]) ?? false
    var budget = Budget()
    var ops: [FfiRowOpInput] = []
    ops.reserveCapacity(rawOps.count)
    for rawOp in rawOps {
      ops.append(try decodeOp(rawOp, budget: &budget))
    }
    return FfiRowBatchInput(
      headerValid: true,
      fromRevision: fromRev,
      revision: rev,
      ops: ops,
      hasMore: hasMore
    )
  }

  private static func decodeOp(_ raw: Any, budget: inout Budget) throws -> FfiRowOpInput {
    guard let dict = raw as? [String: Any], let opName = dict["op"] as? String else {
      return .invalid
    }
    switch opName {
    case "insert":
      guard let rawAfter = dict["afterId"] else { return .invalid }
      let afterId: String?
      if rawAfter is NSNull {
        afterId = nil
      } else if let s = try exactString(rawAfter, budget: &budget) {
        afterId = s
      } else {
        return .invalid
      }
      guard let rawRows = dict["rows"] as? [Any] else { return .invalid }
      try budget.checkRemainingRows(rawRows.count)
      var rows: [FfiFeedRow] = []
      rows.reserveCapacity(rawRows.count)
      for rawRow in rawRows {
        guard let row = try decodeRow(rawRow, budget: &budget) else { return .invalid }
        rows.append(row)
      }
      return .valid(op: .insert(afterId: afterId, rows: rows))

    case "appendText":
      guard let id = try exactString(dict["id"], budget: &budget),
            let lane = decodeLaneName(dict["lane"]),
            let offset = exactSafeCount(dict["offset"]),
            let text = try exactString(dict["text"], budget: &budget),
            let base = exactSafeCount(dict["base"]) else {
        return .invalid
      }
      return .valid(op: .appendText(id: id, lane: lane, offset: offset, text: text, base: base))

    case "replaceText":
      guard let id = try exactString(dict["id"], budget: &budget),
            let lane = decodeLaneName(dict["lane"]),
            let base = exactSafeCount(dict["base"]),
            let text = try exactString(dict["text"], budget: &budget) else {
        return .invalid
      }
      return .valid(op: .replaceText(id: id, lane: lane, base: base, text: text))

    case "updateItem":
      guard let rawRow = dict["row"], let row = try decodeRow(rawRow, budget: &budget) else {
        return .invalid
      }
      return .valid(op: .updateItem(row: row))

    case "remove":
      guard let rawIds = dict["ids"] as? [Any] else { return .invalid }
      if rawIds.count > maxRemoveIds {
        throw FeedBackendError.batchTooLarge("remove ids \(rawIds.count) exceeds max \(maxRemoveIds)")
      }
      var ids: [String] = []
      ids.reserveCapacity(rawIds.count)
      for rawId in rawIds {
        guard let id = try exactString(rawId, budget: &budget) else { return .invalid }
        ids.append(id)
      }
      return .valid(op: .remove(ids: ids))

    case "resetWindow":
      guard let rawRows = dict["rows"] as? [Any] else { return .invalid }
      try budget.checkRemainingRows(rawRows.count)
      var rows: [FfiFeedRow] = []
      rows.reserveCapacity(rawRows.count)
      for rawRow in rawRows {
        guard let row = try decodeRow(rawRow, budget: &budget) else { return .invalid }
        rows.append(row)
      }
      return .valid(op: .resetWindow(rows: rows))

    default:
      return .invalid
    }
  }

  private static func decodeLaneName(_ raw: Any?) -> FfiTextLaneName? {
    guard let s = raw as? String else { return nil }
    switch s {
    case "text": return .text
    case "output": return .output
    default: return nil
    }
  }

  private static func decodeLane(_ raw: Any, budget: inout Budget) throws -> FfiTextLane? {
    guard let dict = raw as? [String: Any],
          let base = exactSafeCount(dict["base"]),
          let value = try exactString(dict["value"], budget: &budget) else {
      return nil
    }
    return FfiTextLane(base: base, value: value)
  }

  private static func decodeStatus(_ raw: Any?) -> FfiWorkStatus? {
    guard let s = raw as? String else { return nil }
    switch s {
    case "running": return .running
    case "waiting": return .waiting
    case "done": return .done
    case "failed": return .failed
    default: return nil
    }
  }

  private static func decodeTone(_ raw: Any?) -> FfiStatusTone? {
    guard let s = raw as? String else { return nil }
    switch s {
    case "info": return .info
    case "warning": return .warning
    case "danger": return .danger
    default: return nil
    }
  }

  private static func decodeStrings(_ raw: Any?, budget: inout Budget) throws -> [String]? {
    guard let arr = raw as? [Any] else { return nil }
    try budget.checkNested(arr.count)
    var out: [String] = []
    out.reserveCapacity(arr.count)
    for item in arr {
      guard let s = try exactString(item, budget: &budget) else { return nil }
      out.append(s)
    }
    return out
  }

  private static func decodeOptionalActions(_ dict: [String: Any], budget: inout Budget) throws -> (ok: Bool, value: [FfiMessageAction]?) {
    guard let raw = dict["actions"] else { return (true, nil) }
    guard let arr = raw as? [Any] else { return (false, nil) }
    try budget.checkNested(arr.count)
    var out: [FfiMessageAction] = []
    out.reserveCapacity(arr.count)
    for item in arr {
      guard let obj = item as? [String: Any],
            let id = try exactString(obj["id"], budget: &budget),
            let label = try exactString(obj["label"], budget: &budget) else {
        return (false, nil)
      }
      let symbol = try optionalString(obj, key: "symbol", budget: &budget)
      guard symbol.ok else { return (false, nil) }
      out.append(FfiMessageAction(id: id, label: label, symbol: symbol.value))
    }
    return (true, out)
  }

  private static func decodeRow(_ raw: Any, budget: inout Budget) throws -> FfiFeedRow? {
    try budget.addRow()
    guard let dict = raw as? [String: Any],
          let id = try exactString(dict["id"], budget: &budget),
          let kind = dict["kind"] as? String else {
      return nil
    }
    let textLane: FfiTextLane?
    if let rawText = dict["text"] {
      guard let parsed = try decodeLane(rawText, budget: &budget) else { return nil }
      textLane = parsed
    } else {
      textLane = nil
    }
    let outputLane: FfiTextLane?
    if let rawOutput = dict["output"] {
      guard let parsed = try decodeLane(rawOutput, budget: &budget) else { return nil }
      outputLane = parsed
    } else {
      outputLane = nil
    }

    let body: FfiRowBody
    switch kind {
    case "user":
      let pending = optionalBool(dict, key: "pending")
      let timestamp = try optionalString(dict, key: "timestamp", budget: &budget)
      let meta = try optionalString(dict, key: "meta", budget: &budget)
      let actions = try decodeOptionalActions(dict, budget: &budget)
      guard pending.ok && timestamp.ok && meta.ok && actions.ok else { return nil }
      body = .user(pending: pending.value, timestamp: timestamp.value, meta: meta.value, actions: actions.value)

    case "assistant":
      let streaming = optionalBool(dict, key: "streaming")
      let model = try optionalString(dict, key: "model", budget: &budget)
      let meta = try optionalString(dict, key: "meta", budget: &budget)
      let actions = try decodeOptionalActions(dict, budget: &budget)
      guard streaming.ok && model.ok && meta.ok && actions.ok else { return nil }
      body = .assistant(streaming: streaming.value, model: model.value, meta: meta.value, actions: actions.value)

    case "reasoning":
      let collapsed = optionalBool(dict, key: "collapsed")
      let label = try optionalString(dict, key: "label", budget: &budget)
      guard collapsed.ok && label.ok else { return nil }
      body = .reasoning(collapsed: collapsed.value, label: label.value)

    case "tool":
      guard let title = try exactString(dict["title"], budget: &budget),
            let status = decodeStatus(dict["status"]) else { return nil }
      let summary = try optionalString(dict, key: "summary", budget: &budget)
      let collapsed = optionalBool(dict, key: "collapsed")
      let finished = optionalBool(dict, key: "finished")
      guard summary.ok && collapsed.ok && finished.ok else { return nil }
      body = .tool(title: title, status: status, summary: summary.value, collapsed: collapsed.value, finished: finished.value)

    case "diff":
      guard let path = try exactString(dict["path"], budget: &budget),
            let additions = exactSafeCount(dict["additions"]),
            let deletions = exactSafeCount(dict["deletions"]) else { return nil }
      let turnId = try optionalString(dict, key: "turnId", budget: &budget)
      guard turnId.ok else { return nil }
      body = .diff(path: path, additions: additions, deletions: deletions, turnId: turnId.value)

    case "plan":
      guard let title = try exactString(dict["title"], budget: &budget),
            let rawItems = dict["items"] as? [Any] else { return nil }
      try budget.checkNested(rawItems.count)
      var items: [FfiPlanItem] = []
      items.reserveCapacity(rawItems.count)
      for rawItem in rawItems {
        guard let obj = rawItem as? [String: Any],
              let text = try exactString(obj["text"], budget: &budget),
              let stateStr = obj["state"] as? String else { return nil }
        let state: FfiPlanItemState
        switch stateStr {
        case "pending": state = .pending
        case "active": state = .active
        case "done": state = .done
        default: return nil
        }
        items.append(FfiPlanItem(text: text, state: state))
      }
      body = .plan(title: title, items: items)

    case "approval":
      guard let requestId = try exactString(dict["requestId"], budget: &budget),
            let title = try exactString(dict["title"], budget: &budget),
            let rawDecisions = dict["decisions"] as? [Any],
            let labels = try decodeStrings(dict["labels"], budget: &budget) else { return nil }
      try budget.checkNested(rawDecisions.count)
      var decisions: [FfiApprovalDecision] = []
      decisions.reserveCapacity(rawDecisions.count)
      for rawDecision in rawDecisions {
        guard let s = rawDecision as? String else { return nil }
        switch s {
        case "accept": decisions.append(.accept)
        case "acceptForSession": decisions.append(.acceptForSession)
        case "decline": decisions.append(.decline)
        case "cancel": decisions.append(.cancel)
        default: return nil
        }
      }
      let detail = try optionalString(dict, key: "detail", budget: &budget)
      let command = try optionalString(dict, key: "command", budget: &budget)
      let resolved = optionalBool(dict, key: "resolved")
      guard detail.ok && command.ok && resolved.ok else { return nil }
      body = .approval(
        requestId: requestId,
        title: title,
        detail: detail.value,
        command: command.value,
        decisions: decisions,
        labels: labels,
        resolved: resolved.value
      )

    case "subagent":
      guard let threadId = try exactString(dict["threadId"], budget: &budget),
            let title = try exactString(dict["title"], budget: &budget),
            let status = decodeStatus(dict["status"]) else { return nil }
      let detail = try optionalString(dict, key: "detail", budget: &budget)
      let canSteer = optionalBool(dict, key: "canSteer")
      let steerLabel = try optionalString(dict, key: "steerLabel", budget: &budget)
      guard detail.ok && canSteer.ok && steerLabel.ok else { return nil }
      body = .subagent(
        threadId: threadId,
        title: title,
        status: status,
        detail: detail.value,
        canSteer: canSteer.value,
        steerLabel: steerLabel.value
      )

    case "artifact":
      guard let artifactId = try exactString(dict["artifactId"], budget: &budget),
            let title = try exactString(dict["title"], budget: &budget) else { return nil }
      let subtitle = try optionalString(dict, key: "subtitle", budget: &budget)
      let templateId = try optionalString(dict, key: "templateId", budget: &budget)
      let templateLabel = try optionalString(dict, key: "templateLabel", budget: &budget)
      guard subtitle.ok && templateId.ok && templateLabel.ok else { return nil }
      body = .artifact(
        artifactId: artifactId,
        title: title,
        subtitle: subtitle.value,
        templateId: templateId.value,
        templateLabel: templateLabel.value
      )

    case "media":
      guard let rawItems = dict["items"] as? [Any] else { return nil }
      try budget.checkNested(rawItems.count)
      var items: [FfiMediaItem] = []
      items.reserveCapacity(rawItems.count)
      for rawItem in rawItems {
        guard let obj = rawItem as? [String: Any],
              let itemId = try exactString(obj["id"], budget: &budget),
              let label = try exactString(obj["label"], budget: &budget),
              let kindStr = obj["kind"] as? String else { return nil }
        let mediaKind: FfiMediaItemKind
        switch kindStr {
        case "image": mediaKind = .image
        case "video": mediaKind = .video
        case "file": mediaKind = .file
        default: return nil
        }
        items.append(FfiMediaItem(id: itemId, kind: mediaKind, label: label))
      }
      body = .media(items: items)

    case "status":
      guard let tone = decodeTone(dict["tone"]) else { return nil }
      body = .status(tone: tone)

    case "separator":
      guard let label = try exactString(dict["label"], budget: &budget) else { return nil }
      body = .separator(label: label)

    case "botActivity":
      guard let threadId = try exactString(dict["threadId"], budget: &budget),
            let title = try exactString(dict["title"], budget: &budget),
            let status = decodeStatus(dict["status"]) else { return nil }
      let machine = try optionalString(dict, key: "machine", budget: &budget)
      let detail = try optionalString(dict, key: "detail", budget: &budget)
      guard machine.ok && detail.ok else { return nil }
      body = .botActivity(
        threadId: threadId,
        title: title,
        status: status,
        machine: machine.value,
        detail: detail.value
      )

    case "htmlRender":
      guard let uri = try exactString(dict["uri"], budget: &budget),
            let title = try exactString(dict["title"], budget: &budget),
            let height = exactDouble(dict["height"]) else { return nil }
      let preloadScript = try optionalString(dict, key: "preloadScript", budget: &budget)
      let themeScript = try optionalString(dict, key: "themeScript", budget: &budget)
      let restoreLabel = try optionalString(dict, key: "restoreLabel", budget: &budget)
      guard preloadScript.ok && themeScript.ok && restoreLabel.ok else { return nil }
      body = .htmlRender(
        uri: uri,
        title: title,
        height: height,
        preloadScript: preloadScript.value,
        themeScript: themeScript.value,
        restoreLabel: restoreLabel.value
      )

    case "mcpApp":
      guard let title = try exactString(dict["title"], budget: &budget),
            let appUri = try exactString(dict["appUri"], budget: &budget),
            let document = try exactString(dict["document"], budget: &budget),
            let frameDomains = try decodeStrings(dict["frameDomains"], budget: &budget),
            let height = exactDouble(dict["height"]) else { return nil }
      let restoreLabel = try optionalString(dict, key: "restoreLabel", budget: &budget)
      guard restoreLabel.ok else { return nil }
      body = .mcpApp(
        title: title,
        appUri: appUri,
        document: document,
        frameDomains: frameDomains,
        height: height,
        restoreLabel: restoreLabel.value
      )

    default:
      return nil
    }

    return FfiFeedRow(id: id, body: body, text: textLane, output: outputLane)
  }

  // MARK: - FfiFeedApplyOutcome -> FeedBackendOutcome

  private static func fromFfiOutcome(_ outcome: FfiFeedApplyOutcome) -> FeedBackendOutcome {
    switch outcome {
    case .rejected(let reason, let opIndex, let revision):
      return .rejected(revision: Int(revision), reason: fromFfiRejection(reason), opIndex: Int(opIndex))
    case .applied(let batch):
      return .applied(fromFfiAppliedBatch(batch))
    }
  }

  private static func fromFfiRejection(_ reason: FfiRowBatchRejection) -> FeedRejection {
    switch reason {
    case .revisionGap: return .revisionGap
    case .offsetMismatch: return .offsetMismatch
    case .unknownId: return .unknownId
    case .duplicateId: return .duplicateId
    case .invalid: return .invalid
    }
  }

  private static func fromFfiLaneName(_ lane: FfiTextLaneName) -> FeedLaneName {
    switch lane {
    case .text: return .text
    case .output: return .output
    }
  }

  private static func fromFfiAppliedBatch(_ batch: FfiFeedAppliedBatch) -> FeedAppliedDelta {
    let diff = FeedDiff(
      reset: batch.diff.reset,
      inserted: batch.diff.inserted,
      removed: batch.diff.removed,
      reloaded: batch.diff.reloaded,
      updated: batch.diff.updated,
      text: batch.diff.text
    )
    let c = batch.commands
    let commands = FeedViewCommands(
      reset: c.reset,
      structural: c.structural,
      resetForgottenIds: c.resetForgottenIds,
      resetKindChangedIds: c.resetKindChangedIds,
      resetKeptSameKindCount: Int(c.resetKeptSameKindCount),
      resetRemovedPositionsDesc: c.resetRemovedPositionsDesc.map(Int.init),
      resetInsertedPositionsAsc: c.resetInsertedPositionsAsc.map { FeedRowPosition(id: $0.id, position: Int($0.position)) },
      resetReboundPositionsAsc: c.resetReboundPositionsAsc.map(Int.init),
      removedPositionsDesc: c.removedPositionsDesc.map(Int.init),
      insertedPositionsAsc: c.insertedPositionsAsc.map { FeedRowPosition(id: $0.id, position: Int($0.position)) },
      updatedPositions: c.updatedPositions.map { FeedRowPosition(id: $0.id, position: Int($0.position)) },
      textUpdates: c.textUpdates.map { FeedTextLaneUpdate(id: $0.id, lane: fromFfiLaneName($0.lane), position: Int($0.position)) },
      prepended: c.prepended,
      changesContentSize: c.changesContentSize
    )
    let textDeltas: [FeedTextLaneDelta] = batch.textDeltas.map { delta in
      switch delta {
      case let .append(id, lane, position, text, base):
        return .append(id: id, lane: fromFfiLaneName(lane), position: Int(position), text: text, base: Int(base))
      case let .replace(id, lane, position, base, value):
        return .replace(id: id, lane: fromFfiLaneName(lane), position: Int(position), base: Int(base), value: value)
      }
    }
    return FeedAppliedDelta(
      fromRevision: Int(batch.fromRevision),
      revision: Int(batch.revision),
      diff: diff,
      commands: commands,
      resetRows: batch.resetRows.map(fromFfiRow),
      orderedIds: batch.orderedIds,
      changedRows: batch.changedRows.map(fromFfiRow),
      textDeltas: textDeltas
    )
  }

  private static func workStatusWire(_ status: FfiWorkStatus) -> String {
    switch status {
    case .running: return "running"
    case .waiting: return "waiting"
    case .done: return "done"
    case .failed: return "failed"
    }
  }

  private static func statusToneWire(_ tone: FfiStatusTone) -> String {
    switch tone {
    case .info: return "info"
    case .warning: return "warning"
    case .danger: return "danger"
    }
  }

  private static func planItemStateWire(_ state: FfiPlanItemState) -> String {
    switch state {
    case .pending: return "pending"
    case .active: return "active"
    case .done: return "done"
    }
  }

  private static func approvalDecisionWire(_ decision: FfiApprovalDecision) -> String {
    switch decision {
    case .accept: return "accept"
    case .acceptForSession: return "acceptForSession"
    case .decline: return "decline"
    case .cancel: return "cancel"
    }
  }

  private static func mediaKindWire(_ kind: FfiMediaItemKind) -> String {
    switch kind {
    case .image: return "image"
    case .video: return "video"
    case .file: return "file"
    }
  }

  private static func actionsJSON(_ actions: [FfiMessageAction]) -> JSONValue {
    .array(actions.map { action in
      var obj: [String: JSONValue] = [
        "id": .string(action.id),
        "label": .string(action.label),
      ]
      if let symbol = action.symbol { obj["symbol"] = .string(symbol) }
      return .object(obj)
    })
  }

  public static func fromFfiRow(_ row: FfiFeedRow) -> FeedRow {
    var fields: [String: JSONValue] = ["id": .string(row.id)]
    let kind: FeedKind
    switch row.body {
    case let .user(pending, timestamp, meta, actions):
      kind = .user
      if let pending { fields["pending"] = .bool(pending) }
      if let timestamp { fields["timestamp"] = .string(timestamp) }
      if let meta { fields["meta"] = .string(meta) }
      if let actions { fields["actions"] = actionsJSON(actions) }

    case let .assistant(streaming, model, meta, actions):
      kind = .assistant
      if let streaming { fields["streaming"] = .bool(streaming) }
      if let model { fields["model"] = .string(model) }
      if let meta { fields["meta"] = .string(meta) }
      if let actions { fields["actions"] = actionsJSON(actions) }

    case let .reasoning(collapsed, label):
      kind = .reasoning
      if let collapsed { fields["collapsed"] = .bool(collapsed) }
      if let label { fields["label"] = .string(label) }

    case let .tool(title, status, summary, collapsed, finished):
      kind = .tool
      fields["title"] = .string(title)
      fields["status"] = .string(workStatusWire(status))
      if let summary { fields["summary"] = .string(summary) }
      if let collapsed { fields["collapsed"] = .bool(collapsed) }
      if let finished { fields["finished"] = .bool(finished) }

    case let .diff(path, additions, deletions, turnId):
      kind = .diff
      fields["path"] = .string(path)
      fields["additions"] = .number(Double(additions))
      fields["deletions"] = .number(Double(deletions))
      if let turnId { fields["turnId"] = .string(turnId) }

    case let .plan(title, items):
      kind = .plan
      fields["title"] = .string(title)
      fields["items"] = .array(items.map { .object(["text": .string($0.text), "state": .string(planItemStateWire($0.state))]) })

    case let .approval(requestId, title, detail, command, decisions, labels, resolved):
      kind = .approval
      fields["requestId"] = .string(requestId)
      fields["title"] = .string(title)
      if let detail { fields["detail"] = .string(detail) }
      if let command { fields["command"] = .string(command) }
      fields["decisions"] = .array(decisions.map { .string(approvalDecisionWire($0)) })
      fields["labels"] = .array(labels.map(JSONValue.string))
      if let resolved { fields["resolved"] = .bool(resolved) }

    case let .subagent(threadId, title, status, detail, canSteer, steerLabel):
      kind = .subagent
      fields["threadId"] = .string(threadId)
      fields["title"] = .string(title)
      fields["status"] = .string(workStatusWire(status))
      if let detail { fields["detail"] = .string(detail) }
      if let canSteer { fields["canSteer"] = .bool(canSteer) }
      if let steerLabel { fields["steerLabel"] = .string(steerLabel) }

    case let .artifact(artifactId, title, subtitle, templateId, templateLabel):
      kind = .artifact
      fields["artifactId"] = .string(artifactId)
      fields["title"] = .string(title)
      if let subtitle { fields["subtitle"] = .string(subtitle) }
      if let templateId { fields["templateId"] = .string(templateId) }
      if let templateLabel { fields["templateLabel"] = .string(templateLabel) }

    case let .media(items):
      kind = .media
      fields["items"] = .array(items.map {
        .object(["id": .string($0.id), "kind": .string(mediaKindWire($0.kind)), "label": .string($0.label)])
      })

    case let .status(tone):
      kind = .status
      fields["tone"] = .string(statusToneWire(tone))

    case let .separator(label):
      kind = .separator
      fields["label"] = .string(label)

    case let .botActivity(threadId, title, status, machine, detail):
      kind = .botActivity
      fields["threadId"] = .string(threadId)
      fields["title"] = .string(title)
      fields["status"] = .string(workStatusWire(status))
      if let machine { fields["machine"] = .string(machine) }
      if let detail { fields["detail"] = .string(detail) }

    case let .htmlRender(uri, title, height, preloadScript, themeScript, restoreLabel):
      kind = .htmlRender
      fields["uri"] = .string(uri)
      fields["title"] = .string(title)
      fields["height"] = .number(height)
      if let preloadScript { fields["preloadScript"] = .string(preloadScript) }
      if let themeScript { fields["themeScript"] = .string(themeScript) }
      if let restoreLabel { fields["restoreLabel"] = .string(restoreLabel) }

    case let .mcpApp(title, appUri, document, frameDomains, height, restoreLabel):
      kind = .mcpApp
      fields["title"] = .string(title)
      fields["appUri"] = .string(appUri)
      fields["document"] = .string(document)
      fields["frameDomains"] = .array(frameDomains.map(JSONValue.string))
      fields["height"] = .number(height)
      if let restoreLabel { fields["restoreLabel"] = .string(restoreLabel) }
    }
    fields["kind"] = .string(kind.rawValue)
    let text = row.text.map { TextLane(base: Int($0.base), value: $0.value) }
    let output = row.output.map { TextLane(base: Int($0.base), value: $0.value) }
    return FeedRow(id: row.id, kind: kind, text: text, output: output, fields: fields)
  }
}
#endif
