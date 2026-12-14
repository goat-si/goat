package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.ClientCoreException
import expo.modules.goatpenrs.core.FeedReducerHandle
import expo.modules.goatpenrs.core.FfiApprovalDecision
import expo.modules.goatpenrs.core.FfiFeedAppliedBatch
import expo.modules.goatpenrs.core.FfiFeedApplyOutcome
import expo.modules.goatpenrs.core.FfiFeedRow
import expo.modules.goatpenrs.core.FfiMediaItem
import expo.modules.goatpenrs.core.FfiMediaItemKind
import expo.modules.goatpenrs.core.FfiMessageAction
import expo.modules.goatpenrs.core.FfiPlanItem
import expo.modules.goatpenrs.core.FfiPlanItemState
import expo.modules.goatpenrs.core.FfiRowBatchInput
import expo.modules.goatpenrs.core.FfiRowBatchRejection
import expo.modules.goatpenrs.core.FfiRowBody
import expo.modules.goatpenrs.core.FfiRowOp
import expo.modules.goatpenrs.core.FfiRowOpInput
import expo.modules.goatpenrs.core.FfiStatusTone
import expo.modules.goatpenrs.core.FfiTextLane
import expo.modules.goatpenrs.core.FfiTextLaneDelta
import expo.modules.goatpenrs.core.FfiTextLaneName
import expo.modules.goatpenrs.core.FfiWorkStatus
import expo.modules.goatthreadfeed.FeedAppliedDelta
import expo.modules.goatthreadfeed.FeedBackendException
import expo.modules.goatthreadfeed.FeedBackendOutcome
import expo.modules.goatthreadfeed.FeedDiff
import expo.modules.goatthreadfeed.FeedKind
import expo.modules.goatthreadfeed.FeedLane
import expo.modules.goatthreadfeed.FeedReducerBackend
import expo.modules.goatthreadfeed.FeedRejection
import expo.modules.goatthreadfeed.FeedRow
import expo.modules.goatthreadfeed.FeedRowPosition
import expo.modules.goatthreadfeed.FeedTextLaneDelta
import expo.modules.goatthreadfeed.FeedTextLaneUpdate
import expo.modules.goatthreadfeed.FeedViewCommands
import expo.modules.goatthreadfeed.JsonValue
import expo.modules.goatthreadfeed.TextLane

/**
 * Kotlin bridge connecting `goat-thread-feed`'s dumb view to the Rust SSOT `FeedReducerHandle`.
 *
 * Registration via `GoatFeedReducerBridge::create` loads zero JNA/Rust symbols at app launch; the
 * underlying `FeedReducerHandle` is instantiated lazily on the first batch call.
 */
class GoatFeedReducerBridge : FeedReducerBackend {
  @Volatile
  private var handle: FeedReducerHandle? = null

  @Synchronized
  private fun ensureHandle(): FeedReducerHandle {
    handle?.let { return it }
    return FeedReducerHandle().also { handle = it }
  }

  override fun applyBatchStructured(batch: Map<String, Any?>): FeedBackendOutcome {
    val input = decodeBatchInput(batch)
    val reducer = ensureHandle()
    return translateResult { reducer.applyBatchInput(input) }
  }

  override fun applyBatchJson(rawJson: String): FeedBackendOutcome {
    if (rawJson.toByteArray(Charsets.UTF_8).size > MAX_BYTES) {
      throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "raw JSON length exceeds $MAX_BYTES bytes")
    }
    val reducer = ensureHandle()
    return translateResult { reducer.applyBatchJson(rawJson) }
  }

  override fun reset() {
    val reducer = ensureHandle()
    try {
      reducer.reset()
    } catch (error: ClientCoreException) {
      throw mapCoreError(error)
    }
  }

  companion object {
    private const val MAX_SAFE_INTEGER = 9_007_199_254_740_991.0
    private const val MAX_OPS = 65_536
    private const val MAX_ROWS = 65_536
    private const val MAX_BYTES = 32L * 1024L * 1024L
    private const val MAX_REMOVE_IDS = 65_536
    private const val MAX_NESTED_ITEMS = 4_096

    /** Named factory reference passed to `FeedReducerRegistry.register(GoatFeedReducerBridge::create)`. */
    fun create(): FeedReducerBackend = GoatFeedReducerBridge()

    private fun translateResult(call: () -> FfiFeedApplyOutcome): FeedBackendOutcome {
      return try {
        fromFfiOutcome(call())
      } catch (error: ClientCoreException) {
        throw mapCoreError(error)
      }
    }

    private fun mapCoreError(error: ClientCoreException): FeedBackendException = when (error) {
      is ClientCoreException.BatchTooLarge ->
        FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "batch payload ${error.frames} exceeds max ${error.max}", cause = error)
      is ClientCoreException.Poisoned ->
        FeedBackendException("ERR_FEED_POISONED", "Rust feed reducer handle poisoned", poisoned = true, cause = error)
      else ->
        FeedBackendException("ERR_FEED_DECODE", error.message ?: "Rust feed reducer error", cause = error)
    }

    private class Budget {
      var rows = 0
      var bytes = 0L

      fun addUtf8Bytes(s: String) {
        var i = 0
        val len = s.length
        var count = 0L
        while (i < len) {
          val ch = s[i]
          if (ch.code < 0x80) {
            count += 1L
          } else if (ch.code < 0x800) {
            count += 2L
          } else if (Character.isHighSurrogate(ch) && i + 1 < len && Character.isLowSurrogate(s[i + 1])) {
            count += 4L
            i++
          } else {
            count += 3L
          }
          i++
        }
        bytes += count
        if (bytes > MAX_BYTES) {
          throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "structured batch exceeds $MAX_BYTES bytes")
        }
      }

      fun addRow() {
        rows += 1
        if (rows > MAX_ROWS) {
          throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "structured batch exceeds $MAX_ROWS rows")
        }
      }

      fun checkRemainingRows(incomingCount: Int) {
        if (incomingCount > MAX_ROWS - rows) {
          throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "structured batch exceeds $MAX_ROWS rows")
        }
      }

      fun checkNested(count: Int) {
        if (count > MAX_NESTED_ITEMS) {
          throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "nested row items $count exceeds $MAX_NESTED_ITEMS")
        }
      }
    }

    private fun exactBool(value: Any?): Boolean? = value as? Boolean

    private fun exactDouble(value: Any?): Double? = when (value) {
      is Double -> value
      is Float -> value.toDouble()
      is Int -> value.toDouble()
      is Long -> value.toDouble()
      is Number -> value.toDouble()
      else -> null
    }

    private fun exactSafeCount(value: Any?): ULong? {
      val d = exactDouble(value) ?: return null
      if (!d.isFinite() || d < 0.0 || d > MAX_SAFE_INTEGER || d != Math.floor(d)) return null
      return d.toLong().toULong()
    }

    private fun exactString(value: Any?, budget: Budget): String? {
      val s = value as? String ?: return null
      budget.addUtf8Bytes(s)
      return s
    }

    private fun optionalString(map: Map<String, Any?>, key: String, budget: Budget): Pair<Boolean, String?> {
      if (!map.containsKey(key)) return true to null
      val s = exactString(map[key], budget) ?: return false to null
      return true to s
    }

    private fun optionalBool(map: Map<String, Any?>, key: String): Pair<Boolean, Boolean?> {
      if (!map.containsKey(key)) return true to null
      val b = exactBool(map[key]) ?: return false to null
      return true to b
    }

    @Suppress("UNCHECKED_CAST")
    private fun asMap(value: Any?): Map<String, Any?>? = value as? Map<String, Any?>

    private fun asList(value: Any?): List<Any?>? = value as? List<Any?>

    private fun decodeBatchInput(batch: Map<String, Any?>): FfiRowBatchInput {
      val fromRev = exactSafeCount(batch["fromRevision"])
      val rev = exactSafeCount(batch["revision"])
      val rawOps = asList(batch["ops"])
      if (fromRev == null || rev == null || rawOps == null) {
        return FfiRowBatchInput(false, 0UL, 0UL, emptyList(), false)
      }
      if (rawOps.size > MAX_OPS) {
        throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "ops ${rawOps.size} exceeds max $MAX_OPS")
      }
      val hasMore = exactBool(batch["hasMore"]) ?: false
      val budget = Budget()
      val ops = ArrayList<FfiRowOpInput>(rawOps.size)
      for (rawOp in rawOps) {
        ops.add(decodeOp(rawOp, budget))
      }
      return FfiRowBatchInput(true, fromRev, rev, ops, hasMore)
    }

    private fun decodeOp(raw: Any?, budget: Budget): FfiRowOpInput {
      val map = asMap(raw) ?: return FfiRowOpInput.Invalid
      val opName = map["op"] as? String ?: return FfiRowOpInput.Invalid
      return when (opName) {
        "insert" -> {
          if (!map.containsKey("afterId")) return FfiRowOpInput.Invalid
          val rawAfter = map["afterId"]
          val afterId = if (rawAfter == null) {
            null
          } else {
            exactString(rawAfter, budget) ?: return FfiRowOpInput.Invalid
          }
          val rawRows = asList(map["rows"]) ?: return FfiRowOpInput.Invalid
          budget.checkRemainingRows(rawRows.size)
          val rows = ArrayList<FfiFeedRow>(rawRows.size)
          for (rawRow in rawRows) {
            rows.add(decodeRow(rawRow, budget) ?: return FfiRowOpInput.Invalid)
          }
          FfiRowOpInput.Valid(FfiRowOp.Insert(afterId, rows))
        }
        "appendText" -> {
          val id = exactString(map["id"], budget) ?: return FfiRowOpInput.Invalid
          val lane = decodeLaneName(map["lane"]) ?: return FfiRowOpInput.Invalid
          val offset = exactSafeCount(map["offset"]) ?: return FfiRowOpInput.Invalid
          val text = exactString(map["text"], budget) ?: return FfiRowOpInput.Invalid
          val base = exactSafeCount(map["base"]) ?: return FfiRowOpInput.Invalid
          FfiRowOpInput.Valid(FfiRowOp.AppendText(id, lane, offset, text, base))
        }
        "replaceText" -> {
          val id = exactString(map["id"], budget) ?: return FfiRowOpInput.Invalid
          val lane = decodeLaneName(map["lane"]) ?: return FfiRowOpInput.Invalid
          val base = exactSafeCount(map["base"]) ?: return FfiRowOpInput.Invalid
          val text = exactString(map["text"], budget) ?: return FfiRowOpInput.Invalid
          FfiRowOpInput.Valid(FfiRowOp.ReplaceText(id, lane, base, text))
        }
        "updateItem" -> {
          val row = decodeRow(map["row"], budget) ?: return FfiRowOpInput.Invalid
          FfiRowOpInput.Valid(FfiRowOp.UpdateItem(row))
        }
        "remove" -> {
          val rawIds = asList(map["ids"]) ?: return FfiRowOpInput.Invalid
          if (rawIds.size > MAX_REMOVE_IDS) {
            throw FeedBackendException("ERR_FEED_BATCH_TOO_LARGE", "remove ids ${rawIds.size} exceeds max $MAX_REMOVE_IDS")
          }
          val ids = ArrayList<String>(rawIds.size)
          for (rawId in rawIds) {
            ids.add(exactString(rawId, budget) ?: return FfiRowOpInput.Invalid)
          }
          FfiRowOpInput.Valid(FfiRowOp.Remove(ids))
        }
        "resetWindow" -> {
          val rawRows = asList(map["rows"]) ?: return FfiRowOpInput.Invalid
          budget.checkRemainingRows(rawRows.size)
          val rows = ArrayList<FfiFeedRow>(rawRows.size)
          for (rawRow in rawRows) {
            rows.add(decodeRow(rawRow, budget) ?: return FfiRowOpInput.Invalid)
          }
          FfiRowOpInput.Valid(FfiRowOp.ResetWindow(rows))
        }
        else -> FfiRowOpInput.Invalid
      }
    }

    private fun decodeLaneName(raw: Any?): FfiTextLaneName? = when (raw as? String) {
      "text" -> FfiTextLaneName.TEXT
      "output" -> FfiTextLaneName.OUTPUT
      else -> null
    }

    private fun decodeLane(raw: Any?, budget: Budget): FfiTextLane? {
      val map = asMap(raw) ?: return null
      val base = exactSafeCount(map["base"]) ?: return null
      val value = exactString(map["value"], budget) ?: return null
      return FfiTextLane(base, value)
    }

    private fun decodeStatus(raw: Any?): FfiWorkStatus? = when (raw as? String) {
      "running" -> FfiWorkStatus.RUNNING
      "waiting" -> FfiWorkStatus.WAITING
      "done" -> FfiWorkStatus.DONE
      "failed" -> FfiWorkStatus.FAILED
      else -> null
    }

    private fun decodeTone(raw: Any?): FfiStatusTone? = when (raw as? String) {
      "info" -> FfiStatusTone.INFO
      "warning" -> FfiStatusTone.WARNING
      "danger" -> FfiStatusTone.DANGER
      else -> null
    }

    private fun decodeStrings(raw: Any?, budget: Budget): List<String>? {
      val arr = asList(raw) ?: return null
      budget.checkNested(arr.size)
      val out = ArrayList<String>(arr.size)
      for (item in arr) {
        out.add(exactString(item, budget) ?: return null)
      }
      return out
    }

    private fun decodeOptionalActions(map: Map<String, Any?>, budget: Budget): Pair<Boolean, List<FfiMessageAction>?> {
      if (!map.containsKey("actions")) return true to null
      val arr = asList(map["actions"]) ?: return false to null
      budget.checkNested(arr.size)
      val out = ArrayList<FfiMessageAction>(arr.size)
      for (item in arr) {
        val obj = asMap(item) ?: return false to null
        val id = exactString(obj["id"], budget) ?: return false to null
        val label = exactString(obj["label"], budget) ?: return false to null
        val (symOk, symbol) = optionalString(obj, "symbol", budget)
        if (!symOk) return false to null
        out.add(FfiMessageAction(id, label, symbol))
      }
      return true to out
    }

    private fun decodeRow(raw: Any?, budget: Budget): FfiFeedRow? {
      budget.addRow()
      val map = asMap(raw) ?: return null
      val id = exactString(map["id"], budget) ?: return null
      val kind = map["kind"] as? String ?: return null
      val textLane = if (map.containsKey("text")) {
        decodeLane(map["text"], budget) ?: return null
      } else {
        null
      }
      val outputLane = if (map.containsKey("output")) {
        decodeLane(map["output"], budget) ?: return null
      } else {
        null
      }

      val body: FfiRowBody = when (kind) {
        "user" -> {
          val (pOk, pending) = optionalBool(map, "pending")
          val (tOk, timestamp) = optionalString(map, "timestamp", budget)
          val (mOk, meta) = optionalString(map, "meta", budget)
          val (aOk, actions) = decodeOptionalActions(map, budget)
          if (!pOk || !tOk || !mOk || !aOk) return null
          FfiRowBody.User(pending, timestamp, meta, actions)
        }
        "assistant" -> {
          val (sOk, streaming) = optionalBool(map, "streaming")
          val (modOk, model) = optionalString(map, "model", budget)
          val (mOk, meta) = optionalString(map, "meta", budget)
          val (aOk, actions) = decodeOptionalActions(map, budget)
          if (!sOk || !modOk || !mOk || !aOk) return null
          FfiRowBody.Assistant(streaming, model, meta, actions)
        }
        "reasoning" -> {
          val (cOk, collapsed) = optionalBool(map, "collapsed")
          val (lOk, label) = optionalString(map, "label", budget)
          if (!cOk || !lOk) return null
          FfiRowBody.Reasoning(collapsed, label)
        }
        "tool" -> {
          val title = exactString(map["title"], budget) ?: return null
          val status = decodeStatus(map["status"]) ?: return null
          val (sOk, summary) = optionalString(map, "summary", budget)
          val (cOk, collapsed) = optionalBool(map, "collapsed")
          val (fOk, finished) = optionalBool(map, "finished")
          if (!sOk || !cOk || !fOk) return null
          FfiRowBody.Tool(title, status, summary, collapsed, finished)
        }
        "diff" -> {
          val path = exactString(map["path"], budget) ?: return null
          val additions = exactSafeCount(map["additions"]) ?: return null
          val deletions = exactSafeCount(map["deletions"]) ?: return null
          val (tOk, turnId) = optionalString(map, "turnId", budget)
          if (!tOk) return null
          FfiRowBody.Diff(path, additions, deletions, turnId)
        }
        "plan" -> {
          val title = exactString(map["title"], budget) ?: return null
          val rawItems = asList(map["items"]) ?: return null
          budget.checkNested(rawItems.size)
          val items = ArrayList<FfiPlanItem>(rawItems.size)
          for (rawItem in rawItems) {
            val obj = asMap(rawItem) ?: return null
            val text = exactString(obj["text"], budget) ?: return null
            val state = when (obj["state"] as? String) {
              "pending" -> FfiPlanItemState.PENDING
              "active" -> FfiPlanItemState.ACTIVE
              "done" -> FfiPlanItemState.DONE
              else -> return null
            }
            items.add(FfiPlanItem(text, state))
          }
          FfiRowBody.Plan(title, items)
        }
        "approval" -> {
          val requestId = exactString(map["requestId"], budget) ?: return null
          val title = exactString(map["title"], budget) ?: return null
          val rawDecisions = asList(map["decisions"]) ?: return null
          budget.checkNested(rawDecisions.size)
          val decisions = ArrayList<FfiApprovalDecision>(rawDecisions.size)
          for (d in rawDecisions) {
            decisions.add(
              when (d as? String) {
                "accept" -> FfiApprovalDecision.ACCEPT
                "acceptForSession" -> FfiApprovalDecision.ACCEPT_FOR_SESSION
                "decline" -> FfiApprovalDecision.DECLINE
                "cancel" -> FfiApprovalDecision.CANCEL
                else -> return null
              },
            )
          }
          val labels = decodeStrings(map["labels"], budget) ?: return null
          val (dOk, detail) = optionalString(map, "detail", budget)
          val (cOk, command) = optionalString(map, "command", budget)
          val (rOk, resolved) = optionalBool(map, "resolved")
          if (!dOk || !cOk || !rOk) return null
          FfiRowBody.Approval(requestId, title, detail, command, decisions, labels, resolved)
        }
        "subagent" -> {
          val threadId = exactString(map["threadId"], budget) ?: return null
          val title = exactString(map["title"], budget) ?: return null
          val status = decodeStatus(map["status"]) ?: return null
          val (dOk, detail) = optionalString(map, "detail", budget)
          val (csOk, canSteer) = optionalBool(map, "canSteer")
          val (slOk, steerLabel) = optionalString(map, "steerLabel", budget)
          if (!dOk || !csOk || !slOk) return null
          FfiRowBody.Subagent(threadId, title, status, detail, canSteer, steerLabel)
        }
        "artifact" -> {
          val artifactId = exactString(map["artifactId"], budget) ?: return null
          val title = exactString(map["title"], budget) ?: return null
          val (sOk, subtitle) = optionalString(map, "subtitle", budget)
          val (tiOk, templateId) = optionalString(map, "templateId", budget)
          val (tlOk, templateLabel) = optionalString(map, "templateLabel", budget)
          if (!sOk || !tiOk || !tlOk) return null
          FfiRowBody.Artifact(artifactId, title, subtitle, templateId, templateLabel)
        }
        "media" -> {
          val rawItems = asList(map["items"]) ?: return null
          budget.checkNested(rawItems.size)
          val items = ArrayList<FfiMediaItem>(rawItems.size)
          for (rawItem in rawItems) {
            val obj = asMap(rawItem) ?: return null
            val itemId = exactString(obj["id"], budget) ?: return null
            val label = exactString(obj["label"], budget) ?: return null
            val mediaKind = when (obj["kind"] as? String) {
              "image" -> FfiMediaItemKind.IMAGE
              "video" -> FfiMediaItemKind.VIDEO
              "file" -> FfiMediaItemKind.FILE
              else -> return null
            }
            items.add(FfiMediaItem(itemId, mediaKind, label))
          }
          FfiRowBody.Media(items)
        }
        "status" -> {
          val tone = decodeTone(map["tone"]) ?: return null
          FfiRowBody.Status(tone)
        }
        "separator" -> {
          val label = exactString(map["label"], budget) ?: return null
          FfiRowBody.Separator(label)
        }
        "botActivity" -> {
          val threadId = exactString(map["threadId"], budget) ?: return null
          val title = exactString(map["title"], budget) ?: return null
          val status = decodeStatus(map["status"]) ?: return null
          val (mOk, machine) = optionalString(map, "machine", budget)
          val (dOk, detail) = optionalString(map, "detail", budget)
          if (!mOk || !dOk) return null
          FfiRowBody.BotActivity(threadId, title, status, machine, detail)
        }
        "htmlRender" -> {
          val uri = exactString(map["uri"], budget) ?: return null
          val title = exactString(map["title"], budget) ?: return null
          val height = exactDouble(map["height"]) ?: return null
          val (pOk, preloadScript) = optionalString(map, "preloadScript", budget)
          val (tOk, themeScript) = optionalString(map, "themeScript", budget)
          val (rOk, restoreLabel) = optionalString(map, "restoreLabel", budget)
          if (!pOk || !tOk || !rOk) return null
          FfiRowBody.HtmlRender(uri, title, height, preloadScript, themeScript, restoreLabel)
        }
        "mcpApp" -> {
          val title = exactString(map["title"], budget) ?: return null
          val appUri = exactString(map["appUri"], budget) ?: return null
          val document = exactString(map["document"], budget) ?: return null
          val frameDomains = decodeStrings(map["frameDomains"], budget) ?: return null
          val height = exactDouble(map["height"]) ?: return null
          val (rOk, restoreLabel) = optionalString(map, "restoreLabel", budget)
          if (!rOk) return null
          FfiRowBody.McpApp(title, appUri, document, frameDomains, height, restoreLabel)
        }
        else -> return null
      }

      return FfiFeedRow(id, body, textLane, outputLane)
    }

    // FfiFeedApplyOutcome -> FeedBackendOutcome

    private fun fromFfiOutcome(outcome: FfiFeedApplyOutcome): FeedBackendOutcome = when (outcome) {
      is FfiFeedApplyOutcome.Rejected ->
        FeedBackendOutcome.Rejected(outcome.revision.toLong(), fromFfiRejection(outcome.reason), outcome.opIndex)
      is FfiFeedApplyOutcome.Applied ->
        FeedBackendOutcome.Applied(fromFfiAppliedBatch(outcome.batch))
    }

    private fun fromFfiRejection(reason: FfiRowBatchRejection): FeedRejection = when (reason) {
      FfiRowBatchRejection.REVISION_GAP -> FeedRejection.REVISION_GAP
      FfiRowBatchRejection.OFFSET_MISMATCH -> FeedRejection.OFFSET_MISMATCH
      FfiRowBatchRejection.UNKNOWN_ID -> FeedRejection.UNKNOWN_ID
      FfiRowBatchRejection.DUPLICATE_ID -> FeedRejection.DUPLICATE_ID
      FfiRowBatchRejection.INVALID -> FeedRejection.INVALID
    }

    private fun fromFfiLaneName(lane: FfiTextLaneName): FeedLane = when (lane) {
      FfiTextLaneName.TEXT -> FeedLane.TEXT
      FfiTextLaneName.OUTPUT -> FeedLane.OUTPUT
    }

    private fun fromFfiAppliedBatch(batch: FfiFeedAppliedBatch): FeedAppliedDelta {
      val diff = FeedDiff(
        reset = batch.diff.reset,
        inserted = batch.diff.inserted,
        removed = batch.diff.removed,
        reloaded = batch.diff.reloaded,
        updated = batch.diff.updated,
        text = batch.diff.text,
      )
      val c = batch.commands
      val commands = FeedViewCommands(
        reset = c.reset,
        structural = c.structural,
        resetForgottenIds = c.resetForgottenIds,
        resetKindChangedIds = c.resetKindChangedIds,
        resetKeptSameKindCount = c.resetKeptSameKindCount.toInt(),
        resetRemovedPositionsDesc = c.resetRemovedPositionsDesc.map { it.toInt() },
        resetInsertedPositionsAsc = c.resetInsertedPositionsAsc.map { FeedRowPosition(it.id, it.position.toInt()) },
        resetReboundPositionsAsc = c.resetReboundPositionsAsc.map { it.toInt() },
        removedPositionsDesc = c.removedPositionsDesc.map { it.toInt() },
        insertedPositionsAsc = c.insertedPositionsAsc.map { FeedRowPosition(it.id, it.position.toInt()) },
        updatedPositions = c.updatedPositions.map { FeedRowPosition(it.id, it.position.toInt()) },
        textUpdates = c.textUpdates.map { FeedTextLaneUpdate(it.id, fromFfiLaneName(it.lane), it.position.toInt()) },
        prepended = c.prepended,
        changesContentSize = c.changesContentSize,
      )
      val textDeltas = batch.textDeltas.map { delta ->
        when (delta) {
          is FfiTextLaneDelta.Append ->
            FeedTextLaneDelta.Append(delta.id, fromFfiLaneName(delta.lane), delta.position.toInt(), delta.text, delta.base.toLong())
          is FfiTextLaneDelta.Replace ->
            FeedTextLaneDelta.Replace(delta.id, fromFfiLaneName(delta.lane), delta.position.toInt(), delta.base.toLong(), delta.value)
        }
      }
      return FeedAppliedDelta(
        fromRevision = batch.fromRevision.toLong(),
        revision = batch.revision.toLong(),
        diff = diff,
        commands = commands,
        resetRows = batch.resetRows.map(::fromFfiRow),
        orderedIds = batch.orderedIds,
        changedRows = batch.changedRows.map(::fromFfiRow),
        textDeltas = textDeltas,
      )
    }

    private fun workStatusWire(status: FfiWorkStatus): String = when (status) {
      FfiWorkStatus.RUNNING -> "running"
      FfiWorkStatus.WAITING -> "waiting"
      FfiWorkStatus.DONE -> "done"
      FfiWorkStatus.FAILED -> "failed"
    }

    private fun statusToneWire(tone: FfiStatusTone): String = when (tone) {
      FfiStatusTone.INFO -> "info"
      FfiStatusTone.WARNING -> "warning"
      FfiStatusTone.DANGER -> "danger"
    }

    private fun planItemStateWire(state: FfiPlanItemState): String = when (state) {
      FfiPlanItemState.PENDING -> "pending"
      FfiPlanItemState.ACTIVE -> "active"
      FfiPlanItemState.DONE -> "done"
    }

    private fun approvalDecisionWire(decision: FfiApprovalDecision): String = when (decision) {
      FfiApprovalDecision.ACCEPT -> "accept"
      FfiApprovalDecision.ACCEPT_FOR_SESSION -> "acceptForSession"
      FfiApprovalDecision.DECLINE -> "decline"
      FfiApprovalDecision.CANCEL -> "cancel"
    }

    private fun mediaKindWire(kind: FfiMediaItemKind): String = when (kind) {
      FfiMediaItemKind.IMAGE -> "image"
      FfiMediaItemKind.VIDEO -> "video"
      FfiMediaItemKind.FILE -> "file"
    }

    private fun actionsJson(actions: List<FfiMessageAction>): JsonValue =
      JsonValue.Arr(
        actions.map { action ->
          val obj = LinkedHashMap<String, JsonValue>()
          obj["id"] = JsonValue.Str(action.id)
          obj["label"] = JsonValue.Str(action.label)
          action.symbol?.let { obj["symbol"] = JsonValue.Str(it) }
          JsonValue.Obj(obj)
        },
      )

    fun fromFfiRow(row: FfiFeedRow): FeedRow {
      val fields = LinkedHashMap<String, JsonValue>()
      fields["id"] = JsonValue.Str(row.id)
      val kind: FeedKind
      when (val body = row.body) {
        is FfiRowBody.User -> {
          kind = FeedKind.USER
          body.pending?.let { fields["pending"] = JsonValue.Bool(it) }
          body.timestamp?.let { fields["timestamp"] = JsonValue.Str(it) }
          body.meta?.let { fields["meta"] = JsonValue.Str(it) }
          body.actions?.let { fields["actions"] = actionsJson(it) }
        }
        is FfiRowBody.Assistant -> {
          kind = FeedKind.ASSISTANT
          body.streaming?.let { fields["streaming"] = JsonValue.Bool(it) }
          body.model?.let { fields["model"] = JsonValue.Str(it) }
          body.meta?.let { fields["meta"] = JsonValue.Str(it) }
          body.actions?.let { fields["actions"] = actionsJson(it) }
        }
        is FfiRowBody.Reasoning -> {
          kind = FeedKind.REASONING
          body.collapsed?.let { fields["collapsed"] = JsonValue.Bool(it) }
          body.label?.let { fields["label"] = JsonValue.Str(it) }
        }
        is FfiRowBody.Tool -> {
          kind = FeedKind.TOOL
          fields["title"] = JsonValue.Str(body.title)
          fields["status"] = JsonValue.Str(workStatusWire(body.status))
          body.summary?.let { fields["summary"] = JsonValue.Str(it) }
          body.collapsed?.let { fields["collapsed"] = JsonValue.Bool(it) }
          body.finished?.let { fields["finished"] = JsonValue.Bool(it) }
        }
        is FfiRowBody.Diff -> {
          kind = FeedKind.DIFF
          fields["path"] = JsonValue.Str(body.path)
          fields["additions"] = JsonValue.Num(body.additions.toDouble())
          fields["deletions"] = JsonValue.Num(body.deletions.toDouble())
          body.turnId?.let { fields["turnId"] = JsonValue.Str(it) }
        }
        is FfiRowBody.Plan -> {
          kind = FeedKind.PLAN
          fields["title"] = JsonValue.Str(body.title)
          fields["items"] = JsonValue.Arr(
            body.items.map { item ->
              JsonValue.Obj(mapOf("text" to JsonValue.Str(item.text), "state" to JsonValue.Str(planItemStateWire(item.state))))
            },
          )
        }
        is FfiRowBody.Approval -> {
          kind = FeedKind.APPROVAL
          fields["requestId"] = JsonValue.Str(body.requestId)
          fields["title"] = JsonValue.Str(body.title)
          body.detail?.let { fields["detail"] = JsonValue.Str(it) }
          body.command?.let { fields["command"] = JsonValue.Str(it) }
          fields["decisions"] = JsonValue.Arr(body.decisions.map { JsonValue.Str(approvalDecisionWire(it)) })
          fields["labels"] = JsonValue.Arr(body.labels.map { JsonValue.Str(it) })
          body.resolved?.let { fields["resolved"] = JsonValue.Bool(it) }
        }
        is FfiRowBody.Subagent -> {
          kind = FeedKind.SUBAGENT
          fields["threadId"] = JsonValue.Str(body.threadId)
          fields["title"] = JsonValue.Str(body.title)
          fields["status"] = JsonValue.Str(workStatusWire(body.status))
          body.detail?.let { fields["detail"] = JsonValue.Str(it) }
          body.canSteer?.let { fields["canSteer"] = JsonValue.Bool(it) }
          body.steerLabel?.let { fields["steerLabel"] = JsonValue.Str(it) }
        }
        is FfiRowBody.Artifact -> {
          kind = FeedKind.ARTIFACT
          fields["artifactId"] = JsonValue.Str(body.artifactId)
          fields["title"] = JsonValue.Str(body.title)
          body.subtitle?.let { fields["subtitle"] = JsonValue.Str(it) }
          body.templateId?.let { fields["templateId"] = JsonValue.Str(it) }
          body.templateLabel?.let { fields["templateLabel"] = JsonValue.Str(it) }
        }
        is FfiRowBody.Media -> {
          kind = FeedKind.MEDIA
          fields["items"] = JsonValue.Arr(
            body.items.map { item ->
              JsonValue.Obj(
                mapOf(
                  "id" to JsonValue.Str(item.id),
                  "kind" to JsonValue.Str(mediaKindWire(item.kind)),
                  "label" to JsonValue.Str(item.label),
                ),
              )
            },
          )
        }
        is FfiRowBody.Status -> {
          kind = FeedKind.STATUS
          fields["tone"] = JsonValue.Str(statusToneWire(body.tone))
        }
        is FfiRowBody.Separator -> {
          kind = FeedKind.SEPARATOR
          fields["label"] = JsonValue.Str(body.label)
        }
        is FfiRowBody.BotActivity -> {
          kind = FeedKind.BOT_ACTIVITY
          fields["threadId"] = JsonValue.Str(body.threadId)
          fields["title"] = JsonValue.Str(body.title)
          fields["status"] = JsonValue.Str(workStatusWire(body.status))
          body.machine?.let { fields["machine"] = JsonValue.Str(it) }
          body.detail?.let { fields["detail"] = JsonValue.Str(it) }
        }
        is FfiRowBody.HtmlRender -> {
          kind = FeedKind.HTML_RENDER
          fields["uri"] = JsonValue.Str(body.uri)
          fields["title"] = JsonValue.Str(body.title)
          fields["height"] = JsonValue.Num(body.height)
          body.preloadScript?.let { fields["preloadScript"] = JsonValue.Str(it) }
          body.themeScript?.let { fields["themeScript"] = JsonValue.Str(it) }
          body.restoreLabel?.let { fields["restoreLabel"] = JsonValue.Str(it) }
        }
        is FfiRowBody.McpApp -> {
          kind = FeedKind.MCP_APP
          fields["title"] = JsonValue.Str(body.title)
          fields["appUri"] = JsonValue.Str(body.appUri)
          fields["document"] = JsonValue.Str(body.document)
          fields["frameDomains"] = JsonValue.Arr(body.frameDomains.map { JsonValue.Str(it) })
          fields["height"] = JsonValue.Num(body.height)
          body.restoreLabel?.let { fields["restoreLabel"] = JsonValue.Str(it) }
        }
      }
      fields["kind"] = JsonValue.Str(kind.wire)
      val text = row.text?.let { TextLane(it.base.toLong(), it.value) }
      val output = row.output?.let { TextLane(it.base.toLong(), it.value) }
      return FeedRow(row.id, kind, text, output, fields)
    }
  }
}
