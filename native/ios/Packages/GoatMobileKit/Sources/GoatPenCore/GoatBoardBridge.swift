#if !SWIFT_PACKAGE || canImport(GoatClientCore)
#if canImport(GoatClientCore)
import GoatClientCore
#endif
import Foundation
import CoreFoundation

final class GoatBoardBridge: @unchecked Sendable {
  private let lock = NSLock()
  private var handle: BoardProjectorHandle?

  private func scope(_ raw: [String: Any]) -> FfiBoardScope? {
    guard let n = raw["accountGeneration"] as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(),
          n.doubleValue.isFinite, n.doubleValue >= 0, n.doubleValue <= 9007199254740991,
          n.doubleValue.rounded(.down) == n.doubleValue,
          let environmentId = raw["environmentId"] as? String, let machineId = raw["machineId"] as? String,
          let boardId = raw["boardId"] as? String, let epoch = raw["epoch"] as? String else { return nil }
    return FfiBoardScope(accountGeneration: n.uint64Value, environmentId: environmentId, machineId: machineId, boardId: boardId, epoch: epoch)
  }
  private func invalid() -> [String: Any] { ["ok": false, "rejection": ["code": "invalid_json", "message": "invalid board argument"]] }
  private func run(_ raw: [String: Any], create: Bool = false, _ body: (BoardProjectorHandle, FfiBoardScope) throws -> Any) -> [String: Any] {
    lock.lock(); defer { lock.unlock() }
    guard let scope = scope(raw) else { return invalid() }
    if handle == nil && create { handle = BoardProjectorHandle() }
    guard let handle else { return ["ok": false, "rejection": ["code": "scope_not_attached", "message": "board scope is not attached"]] }
    do { return ["ok": true, "value": try body(handle, scope)] }
    catch let error as FfiBoardRejection {
      let code: String
      switch error {
      case .ScopeNotAttached: code = "scope_not_attached"
      case .BoardMismatch: code = "board_mismatch"
      case .EpochMismatch: code = "epoch_mismatch"
      case .RevisionGap: code = "revision_gap"
      case .StaleMembershipGeneration: code = "stale_membership_generation"
      case .BeforeJoinedSeq: code = "before_joined_seq"
      case .StaleSnapshot: code = "stale_snapshot"
      case .ViewerNotMember: code = "viewer_not_member"
      case .InvalidJson: code = "invalid_json"
      case .PayloadTooLarge: code = "payload_too_large"
      case .ResyncRequired: code = "resync_required"
      case .Poisoned: code = "poisoned"; self.handle = nil
      }
      return ["ok": false, "rejection": ["code": code, "message": String(describing: error)]]
    } catch { return ["ok": false, "rejection": ["code": "invalid_json", "message": String(describing: error)]] }
  }
  func attachBoard(scope: [String: Any], snapshotJson: String) -> [String: Any] {
    run(scope, create: true) { handle, scope in boardDict(try handle.resetSnapshotJson(scope: scope, snapshotJson: snapshotJson)) }
  }
  func resetSnapshot(scope: [String: Any], snapshotJson: String) -> [String: Any] { attachBoard(scope: scope, snapshotJson: snapshotJson) }
  func applyBoard(scope: [String: Any], updateJson: String) -> [String: Any] {
    run(scope) { handle, scope in boardDict(try handle.applyUpdateJson(scope: scope, updateJson: updateJson)) }
  }
  func drainBoard(scope: [String: Any], fromRevision: Double) -> [String: Any] {
    guard let n = safeNumber(fromRevision) else { return invalid() }
    return run(scope) { handle, scope in try handle.drainPatch(scope: scope, fromRevision: n).map(boardDict) ?? NSNull() as Any }
  }
  func markRead(scope: [String: Any], seq: Double) -> [String: Any] {
    guard let n = safeNumber(seq) else { return invalid() }
    return run(scope) { handle, scope in try handle.markRead(scope: scope, seq: n) }
  }
  func detachBoard(scope: [String: Any]) -> [String: Any] { run(scope) { handle, scope in try handle.removeScope(scope: scope) } }
  private func safeNumber(_ n: Double) -> UInt64? {
    guard n.isFinite, n >= 0, n <= 9007199254740991, n.rounded(.down) == n else { return nil }
    return UInt64(n)
  }
}

private func boardWire(_ value: FfiBoardAttentionKind) -> String {
  switch value {
  case .emergency: return "emergency"
  case .blocked: return "blocked"
  case .urgent: return "urgent"
  case .ask: return "ask"
  }
}

private func boardWire(_ value: FfiBoardDeliveryState) -> String {
  switch value {
  case .posted: return "posted"
  case .queued: return "queued"
  case .accepted: return "accepted"
  case .read: return "read"
  case .resolved: return "resolved"
  }
}

private func boardWire(_ value: FfiBoardIgnoreReason) -> String {
  switch value {
  case .duplicateEvent: return "duplicate_event"
  case .staleMembership: return "stale_membership"
  case .regressiveReceipt: return "regressive_receipt"
  case .unknownEventReceipt: return "unknown_event_receipt"
  case .stalePlan: return "stale_plan"
  case .unchanged: return "unchanged"
  }
}

private func boardWire(_ value: FfiBoardMembershipOrigin) -> String {
  switch value {
  case .owner: return "owner"
  case .implicitChild: return "implicit_child"
  case .explicitJoin: return "explicit_join"
  }
}

private func boardWire(_ value: FfiBoardTrustPartition) -> String {
  switch value {
  case .personal: return "personal"
  case .external: return "external"
  }
}

private func boardDict(_ value: FfiBoardAuthor) -> [String: Any] {
  switch value {
  case .person: return ["type": "person"]
  case .system: return ["type": "system"]
  case let .member(memberId): return ["type": "member", "memberId": memberId]
  }
}
private func boardDict(_ value: FfiBoardSystemNote) -> [String: Any] {
  switch value {
  case let .memberJoined(member): return ["type": "member_joined", "member": boardDict(member)]
  case let .memberLeft(id, generation): return ["type": "member_left", "memberId": id, "membershipGeneration": Double(generation)]
  case .tombstoned: return ["type": "tombstoned"]
  }
}
private func boardKind(_ value: FfiBoardEventKind) -> (String, String?) {
  switch value {
  case .instruction: return ("instruction", nil)
  case .ask: return ("ask", nil)
  case .answer: return ("answer", nil)
  case .progress: return ("progress", nil)
  case .done: return ("done", nil)
  case .blocked: return ("blocked", nil)
  case .emergency: return ("emergency", nil)
  case .decisionRef: return ("decision_ref", nil)
  case .system: return ("system", nil)
  case let .other(name): return ("other", name)
  }
}

private func boardDict(_ value: FfiBoardApplyResult) -> [String: Any] {
  var result: [String: Any] = [:]
  result["revision"] = Double(value.revision)
  result["applied"] = value.applied
  if let field = value.ignored { result["ignored"] = boardWire(field) }
  return result
}

private func boardDict(_ value: FfiBoardAttentionEntry) -> [String: Any] {
  var result: [String: Any] = [:]
  result["eventId"] = value.eventId
  result["seq"] = Double(value.seq)
  result["kind"] = boardWire(value.kind)
  result["author"] = boardDict(value.author)
  return result
}

private func boardDict(_ value: FfiBoardAttentionItem) -> [String: Any] {
  var result: [String: Any] = [:]
  result["rootEventId"] = value.rootEventId
  result["highest"] = boardWire(value.highest)
  result["firstSeq"] = Double(value.firstSeq)
  result["latestSeq"] = Double(value.latestSeq)
  result["entries"] = value.entries.map(boardDict)
  return result
}

private func boardDict(_ value: FfiBoardEventRow) -> [String: Any] {
  var result: [String: Any] = [:]
  result["seq"] = Double(value.seq)
  result["eventId"] = value.eventId
  result["author"] = boardDict(value.author)
  let (kind, otherKind) = boardKind(value.kind)
  result["kind"] = kind
  if let otherKind { result["otherKind"] = otherKind }
  result["text"] = value.text
  result["to"] = value.to
  result["broadcast"] = value.broadcast
  if let field = value.replyTo { result["replyTo"] = field }
  result["rootEventId"] = value.rootEventId
  result["hop"] = Double(value.hop)
  result["membershipGeneration"] = Double(value.membershipGeneration)
  result["urgent"] = value.urgent
  result["attachmentIds"] = value.attachmentIds
  if let field = value.untrustedSource { result["untrustedSource"] = field }
  result["createdAt"] = value.createdAt
  if let field = value.system { result["system"] = boardDict(field) }
  if let field = value.channel { result["channel"] = field }
  if let field = value.outcomeId { result["outcomeId"] = field }
  return result
}

private func boardDict(_ value: FfiBoardGoal) -> [String: Any] {
  var result: [String: Any] = [:]
  result["title"] = value.title
  result["line"] = value.line
  return result
}

private func boardDict(_ value: FfiBoardMemberRow) -> [String: Any] {
  var result: [String: Any] = [:]
  result["memberId"] = value.memberId
  result["threadKey"] = value.threadKey
  result["origin"] = boardWire(value.origin)
  result["membershipGeneration"] = Double(value.membershipGeneration)
  result["joinedAtSeq"] = Double(value.joinedAtSeq)
  result["active"] = value.active
  result["lastReadSeq"] = Double(value.lastReadSeq)
  result["trustPartition"] = boardWire(value.trustPartition)
  if let field = value.alias { result["alias"] = field }
  if let field = value.hostName { result["hostName"] = field }
  result["channels"] = value.channels
  if let field = value.status { result["status"] = field }
  result["muted"] = value.muted
  if let field = value.lastPostSeq { result["lastPostSeq"] = Double(field) }
  return result
}

private func boardDict(_ value: FfiBoardOutcome) -> [String: Any] {
  var result: [String: Any] = [:]
  result["id"] = value.id
  result["text"] = value.text
  result["index"] = Double(value.index)
  result["status"] = value.status
  if let field = value.latestSeq { result["latestSeq"] = Double(field) }
  if let field = value.channel { result["channel"] = field }
  result["members"] = value.members
  result["hostNames"] = value.hostNames
  return result
}

private func boardDict(_ value: FfiBoardPatch) -> [String: Any] {
  var result: [String: Any] = [:]
  result["scope"] = boardDict(value.scope)
  result["fromRevision"] = Double(value.fromRevision)
  result["revision"] = Double(value.revision)
  result["full"] = value.full
  result["summary"] = boardDict(value.summary)
  result["outcomes"] = value.outcomes.map(boardDict)
  result["removedOutcomeIds"] = value.removedOutcomeIds
  result["attention"] = value.attention.map(boardDict)
  result["removedAttentionRootIds"] = value.removedAttentionRootIds
  result["events"] = value.events.map(boardDict)
  result["removedEventIds"] = value.removedEventIds
  result["receipts"] = value.receipts.map(boardDict)
  result["members"] = value.members.map(boardDict)
  result["removedMemberIds"] = value.removedMemberIds
  result["channels"] = value.channels.map(boardDict)
  result["removedChannelNames"] = value.removedChannelNames
  return result
}

private func boardDict(_ value: FfiBoardReceiptRow) -> [String: Any] {
  var result: [String: Any] = [:]
  result["eventId"] = value.eventId
  result["memberId"] = value.memberId
  result["state"] = boardWire(value.state)
  result["updatedAt"] = value.updatedAt
  return result
}

private func boardDict(_ value: FfiBoardScope) -> [String: Any] {
  var result: [String: Any] = [:]
  result["accountGeneration"] = Double(value.accountGeneration)
  result["environmentId"] = value.environmentId
  result["machineId"] = value.machineId
  result["boardId"] = value.boardId
  result["epoch"] = value.epoch
  return result
}

private func boardDict(_ value: FfiBoardSummary) -> [String: Any] {
  var result: [String: Any] = [:]
  result["revision"] = Double(value.revision)
  result["boardId"] = value.boardId
  result["epoch"] = value.epoch
  if let field = value.ownerThreadId { result["ownerThreadId"] = field }
  result["highWaterSeq"] = Double(value.highWaterSeq)
  result["knownHighWaterSeq"] = Double(value.knownHighWaterSeq)
  result["retainedFromSeq"] = Double(value.retainedFromSeq)
  if let field = value.frozenNewAfterSeq { result["frozenNewAfterSeq"] = Double(field) }
  result["lastReadSeq"] = Double(value.lastReadSeq)
  result["unreadCount"] = Double(value.unreadCount)
  result["readOnly"] = value.readOnly
  result["tombstoned"] = value.tombstoned
  if let field = value.viewerMemberId { result["viewerMemberId"] = field }
  if let field = value.joinedAtSeq { result["joinedAtSeq"] = Double(field) }
  result["membershipGeneration"] = Double(value.membershipGeneration)
  result["activeCount"] = Double(value.activeCount)
  if let field = value.planRevision { result["planRevision"] = Double(field) }
  if let field = value.goal { result["goal"] = boardDict(field) }
  if let field = value.lastEventAt { result["lastEventAt"] = field }
  result["heldEventCount"] = Double(value.heldEventCount)
  result["attentionCount"] = Double(value.attentionCount)
  result["channelsRevision"] = Double(value.channelsRevision)
  return result
}

private func boardDict(_ value: FfiBoardChannelRow) -> [String: Any] {
  var result: [String: Any] = [:]
  result["name"] = value.name
  if let field = value.topic { result["topic"] = field }
  result["archived"] = value.archived
  result["subscribers"] = value.subscribers
  result["createdAt"] = value.createdAt
  result["eventCount"] = Double(value.eventCount)
  result["unreadCount"] = Double(value.unreadCount)
  result["attentionCount"] = Double(value.attentionCount)
  return result
}
#endif
