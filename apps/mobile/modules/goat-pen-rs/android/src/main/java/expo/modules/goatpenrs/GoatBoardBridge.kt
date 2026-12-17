package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.*

internal class GoatBoardBridge {
  private var handle: BoardProjectorHandle? = null
  private fun invalid(): Map<String, Any?> = mapOf("ok" to false, "rejection" to mapOf("code" to "invalid_json", "message" to "invalid board argument"))
  private fun number(value: Any?): ULong? {
    val n = (value as? Number)?.toDouble() ?: return null
    if (!n.isFinite() || n < 0 || n > 9007199254740991.0 || kotlin.math.floor(n) != n) return null
    return n.toULong()
  }
  private fun scope(raw: Map<String, Any?>): FfiBoardScope? {
    return FfiBoardScope(
    accountGeneration = number(raw["accountGeneration"]) ?: return null,
    environmentId = raw["environmentId"] as? String ?: return null,
    machineId = raw["machineId"] as? String ?: return null,
    boardId = raw["boardId"] as? String ?: return null,
    epoch = raw["epoch"] as? String ?: return null,
    )
  }
  @Synchronized
  private fun run(raw: Map<String, Any?>, create: Boolean = false, body: (BoardProjectorHandle, FfiBoardScope) -> Any?): Map<String, Any?> {
    val scope = scope(raw) ?: return invalid()
    if (handle == null && create) handle = BoardProjectorHandle()
    val h = handle ?: return mapOf("ok" to false, "rejection" to mapOf("code" to "scope_not_attached", "message" to "board scope is not attached"))
    return try { mapOf("ok" to true, "value" to body(h, scope)) }
    catch (error: FfiBoardRejection) {
      val code = when (error) {
        is FfiBoardRejection.ScopeNotAttached -> "scope_not_attached"
        is FfiBoardRejection.BoardMismatch -> "board_mismatch"
        is FfiBoardRejection.EpochMismatch -> "epoch_mismatch"
        is FfiBoardRejection.RevisionGap -> "revision_gap"
        is FfiBoardRejection.StaleMembershipGeneration -> "stale_membership_generation"
        is FfiBoardRejection.BeforeJoinedSeq -> "before_joined_seq"
        is FfiBoardRejection.StaleSnapshot -> "stale_snapshot"
        is FfiBoardRejection.ViewerNotMember -> "viewer_not_member"
        is FfiBoardRejection.InvalidJson -> "invalid_json"
        is FfiBoardRejection.PayloadTooLarge -> "payload_too_large"
        is FfiBoardRejection.ResyncRequired -> "resync_required"
        is FfiBoardRejection.Poisoned -> { handle?.close(); handle = null; "poisoned" }
      }
      mapOf("ok" to false, "rejection" to mapOf("code" to code, "message" to error.toString()))
    }
  }
  fun attachBoard(scope: Map<String, Any?>, snapshotJson: String) = run(scope, true) { h, s -> boardDict(h.resetSnapshotJson(s, snapshotJson)) }
  fun resetSnapshot(scope: Map<String, Any?>, snapshotJson: String) = attachBoard(scope, snapshotJson)
  fun applyBoard(scope: Map<String, Any?>, updateJson: String) = run(scope) { h, s -> boardDict(h.applyUpdateJson(s, updateJson)) }
  fun drainBoard(scope: Map<String, Any?>, fromRevision: Double): Map<String, Any?> {
    val n = number(fromRevision) ?: return invalid()
    return run(scope) { h, s -> h.drainPatch(s, n)?.let(::boardDict) }
  }
  fun markRead(scope: Map<String, Any?>, seq: Double): Map<String, Any?> {
    val n = number(seq) ?: return invalid()
    return run(scope) { h, s -> h.markRead(s, n) }
  }
  fun detachBoard(scope: Map<String, Any?>) = run(scope) { h, s -> h.removeScope(s) }
  @Synchronized fun destroy() { handle?.close(); handle = null }
}

private fun boardWire(value: FfiBoardAttentionKind): String = value.name.lowercase(java.util.Locale.ROOT)
private fun boardWire(value: FfiBoardDeliveryState): String = value.name.lowercase(java.util.Locale.ROOT)
private fun boardWire(value: FfiBoardIgnoreReason): String = value.name.lowercase(java.util.Locale.ROOT)
private fun boardWire(value: FfiBoardMembershipOrigin): String = value.name.lowercase(java.util.Locale.ROOT)
private fun boardWire(value: FfiBoardTrustPartition): String = value.name.lowercase(java.util.Locale.ROOT)

private fun boardDict(value: FfiBoardAuthor): Map<String, Any?> = when (value) {
  is FfiBoardAuthor.Person -> mapOf("type" to "person")
  is FfiBoardAuthor.System -> mapOf("type" to "system")
  is FfiBoardAuthor.Member -> mapOf("type" to "member", "memberId" to value.memberId)
}
private fun boardDict(value: FfiBoardSystemNote): Map<String, Any?> = when (value) {
  is FfiBoardSystemNote.MemberJoined -> mapOf("type" to "member_joined", "member" to boardDict(value.member))
  is FfiBoardSystemNote.MemberLeft -> mapOf("type" to "member_left", "memberId" to value.memberId, "membershipGeneration" to value.membershipGeneration.toDouble())
  is FfiBoardSystemNote.Tombstoned -> mapOf("type" to "tombstoned")
}
private fun boardKind(value: FfiBoardEventKind): Pair<String, String?> = when (value) {
  is FfiBoardEventKind.Instruction -> Pair("instruction", null)
  is FfiBoardEventKind.Ask -> Pair("ask", null)
  is FfiBoardEventKind.Answer -> Pair("answer", null)
  is FfiBoardEventKind.Progress -> Pair("progress", null)
  is FfiBoardEventKind.Done -> Pair("done", null)
  is FfiBoardEventKind.Blocked -> Pair("blocked", null)
  is FfiBoardEventKind.Emergency -> Pair("emergency", null)
  is FfiBoardEventKind.DecisionRef -> Pair("decision_ref", null)
  is FfiBoardEventKind.System -> Pair("system", null)
  is FfiBoardEventKind.Other -> Pair("other", value.name)
}

private fun boardDict(value: FfiBoardApplyResult): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["revision"] = value.revision.toDouble()
  result["applied"] = value.applied
  value.ignored?.let { result["ignored"] = boardWire(it) }
  return result
}

private fun boardDict(value: FfiBoardAttentionEntry): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["eventId"] = value.eventId
  result["seq"] = value.seq.toDouble()
  result["kind"] = boardWire(value.kind)
  result["author"] = boardDict(value.author)
  return result
}

private fun boardDict(value: FfiBoardAttentionItem): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["rootEventId"] = value.rootEventId
  result["highest"] = boardWire(value.highest)
  result["firstSeq"] = value.firstSeq.toDouble()
  result["latestSeq"] = value.latestSeq.toDouble()
  result["entries"] = value.entries.map(::boardDict)
  return result
}

private fun boardDict(value: FfiBoardEventRow): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["seq"] = value.seq.toDouble()
  result["eventId"] = value.eventId
  result["author"] = boardDict(value.author)
  val (kind, otherKind) = boardKind(value.kind)
  result["kind"] = kind
  if (otherKind != null) result["otherKind"] = otherKind
  result["text"] = value.text
  result["to"] = value.to
  result["broadcast"] = value.broadcast
  value.replyTo?.let { result["replyTo"] = it }
  result["rootEventId"] = value.rootEventId
  result["hop"] = value.hop.toDouble()
  result["membershipGeneration"] = value.membershipGeneration.toDouble()
  result["urgent"] = value.urgent
  result["attachmentIds"] = value.attachmentIds
  value.untrustedSource?.let { result["untrustedSource"] = it }
  result["createdAt"] = value.createdAt
  value.system?.let { result["system"] = boardDict(it) }
  value.channel?.let { result["channel"] = it }
  value.outcomeId?.let { result["outcomeId"] = it }
  return result
}

private fun boardDict(value: FfiBoardGoal): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["title"] = value.title
  result["line"] = value.line
  return result
}

private fun boardDict(value: FfiBoardMemberRow): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["memberId"] = value.memberId
  result["threadKey"] = value.threadKey
  result["origin"] = boardWire(value.origin)
  result["membershipGeneration"] = value.membershipGeneration.toDouble()
  result["joinedAtSeq"] = value.joinedAtSeq.toDouble()
  result["active"] = value.active
  result["lastReadSeq"] = value.lastReadSeq.toDouble()
  result["trustPartition"] = boardWire(value.trustPartition)
  value.alias?.let { result["alias"] = it }
  value.hostName?.let { result["hostName"] = it }
  result["channels"] = value.channels
  value.status?.let { result["status"] = it }
  result["muted"] = value.muted
  value.lastPostSeq?.let { result["lastPostSeq"] = it.toDouble() }
  return result
}

private fun boardDict(value: FfiBoardOutcome): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["id"] = value.id
  result["text"] = value.text
  result["index"] = value.index.toDouble()
  result["status"] = value.status
  value.latestSeq?.let { result["latestSeq"] = it.toDouble() }
  value.channel?.let { result["channel"] = it }
  result["members"] = value.members
  result["hostNames"] = value.hostNames
  return result
}

private fun boardDict(value: FfiBoardPatch): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["scope"] = boardDict(value.scope)
  result["fromRevision"] = value.fromRevision.toDouble()
  result["revision"] = value.revision.toDouble()
  result["full"] = value.full
  result["summary"] = boardDict(value.summary)
  result["outcomes"] = value.outcomes.map(::boardDict)
  result["removedOutcomeIds"] = value.removedOutcomeIds
  result["attention"] = value.attention.map(::boardDict)
  result["removedAttentionRootIds"] = value.removedAttentionRootIds
  result["events"] = value.events.map(::boardDict)
  result["removedEventIds"] = value.removedEventIds
  result["receipts"] = value.receipts.map(::boardDict)
  result["members"] = value.members.map(::boardDict)
  result["removedMemberIds"] = value.removedMemberIds
  result["channels"] = value.channels.map(::boardDict)
  result["removedChannelNames"] = value.removedChannelNames
  return result
}

private fun boardDict(value: FfiBoardReceiptRow): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["eventId"] = value.eventId
  result["memberId"] = value.memberId
  result["state"] = boardWire(value.state)
  result["updatedAt"] = value.updatedAt
  return result
}

private fun boardDict(value: FfiBoardScope): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["accountGeneration"] = value.accountGeneration.toDouble()
  result["environmentId"] = value.environmentId
  result["machineId"] = value.machineId
  result["boardId"] = value.boardId
  result["epoch"] = value.epoch
  return result
}

private fun boardDict(value: FfiBoardSummary): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["revision"] = value.revision.toDouble()
  result["boardId"] = value.boardId
  result["epoch"] = value.epoch
  value.ownerThreadId?.let { result["ownerThreadId"] = it }
  result["highWaterSeq"] = value.highWaterSeq.toDouble()
  result["knownHighWaterSeq"] = value.knownHighWaterSeq.toDouble()
  result["retainedFromSeq"] = value.retainedFromSeq.toDouble()
  value.frozenNewAfterSeq?.let { result["frozenNewAfterSeq"] = it.toDouble() }
  result["lastReadSeq"] = value.lastReadSeq.toDouble()
  result["unreadCount"] = value.unreadCount.toDouble()
  result["readOnly"] = value.readOnly
  result["tombstoned"] = value.tombstoned
  value.viewerMemberId?.let { result["viewerMemberId"] = it }
  value.joinedAtSeq?.let { result["joinedAtSeq"] = it.toDouble() }
  result["membershipGeneration"] = value.membershipGeneration.toDouble()
  result["activeCount"] = value.activeCount.toDouble()
  value.planRevision?.let { result["planRevision"] = it.toDouble() }
  value.goal?.let { result["goal"] = boardDict(it) }
  value.lastEventAt?.let { result["lastEventAt"] = it }
  result["heldEventCount"] = value.heldEventCount.toDouble()
  result["attentionCount"] = value.attentionCount.toDouble()
  result["channelsRevision"] = value.channelsRevision.toDouble()
  return result
}

private fun boardDict(value: FfiBoardChannelRow): Map<String, Any?> {
  val result = linkedMapOf<String, Any?>()
  result["name"] = value.name
  value.topic?.let { result["topic"] = it }
  result["archived"] = value.archived
  result["subscribers"] = value.subscribers
  result["createdAt"] = value.createdAt
  result["eventCount"] = value.eventCount.toDouble()
  result["unreadCount"] = value.unreadCount.toDouble()
  result["attentionCount"] = value.attentionCount.toDouble()
  return result
}
