package expo.modules.goatthreadfeed

/**
 * Strictly test-only in-memory `FeedReducerBackend` for isolated Robolectric UI layout tests
 * (`GoatThreadFeedViewTest.kt`) compiled without `goat-pen-rs` / Rust. Real Rust↔Kotlin conformance
 * runs through `apps/mobile/modules/goat-pen-rs/scripts/test-kotlin-ffi.sh`.
 */
internal class TestFeedReducerBackend : FeedReducerBackend {
  private var revision = 0L
  private var rows = ArrayList<FeedRow>()

  @Synchronized
  override fun reset() {
    revision = 0L
    rows.clear()
  }

  @Synchronized
  override fun applyBatchStructured(batch: Map<String, Any?>): FeedBackendOutcome {
    return apply(fromBridge(batch))
  }

  @Synchronized
  override fun applyBatchJson(rawJson: String): FeedBackendOutcome {
    val parsed = JsonValue.parse(rawJson) ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, -1)
    return apply(parsed)
  }

  private fun fromBridge(raw: Any?): JsonValue = when (raw) {
    null -> JsonValue.Null
    is Boolean -> JsonValue.Bool(raw)
    is Number -> JsonValue.Num(raw.toDouble())
    is String -> JsonValue.Str(raw)
    is List<*> -> JsonValue.Arr(raw.map { fromBridge(it) })
    is Map<*, *> -> {
      val map = LinkedHashMap<String, JsonValue>()
      for ((k, v) in raw) {
        if (k is String) map[k] = fromBridge(v)
      }
      JsonValue.Obj(map)
    }
    else -> JsonValue.Null
  }

  private fun parseRow(raw: JsonValue): FeedRow? {
    val obj = raw.obj ?: return null
    val id = obj["id"]?.string ?: return null
    if (id.isEmpty()) return null
    val kind = FeedKind.of(obj["kind"]?.string) ?: return null
    val text = obj["text"]?.let { v ->
      val base = v["base"]?.count ?: return null
      val s = v["value"]?.string ?: return null
      TextLane(base, s)
    }
    val output = obj["output"]?.let { v ->
      val base = v["base"]?.count ?: return null
      val s = v["value"]?.string ?: return null
      TextLane(base, s)
    }
    return FeedRow(id, kind, text, output, obj)
  }

  private fun apply(batch: JsonValue): FeedBackendOutcome {
    val from = batch["fromRevision"]?.count
    val to = batch["revision"]?.count
    val ops = batch["ops"]?.array
    if (from == null || to == null || ops == null) {
      return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, -1)
    }
    if (from != revision) return FeedBackendOutcome.Rejected(revision, FeedRejection.REVISION_GAP, -1)
    if (to <= from) return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, -1)

    val oldRows = ArrayList(rows)
    val next = ArrayList(rows)
    var isReset = false
    val removedSet = HashSet<String>()
    val updatedSet = HashSet<String>()
    val textTouched = ArrayList<Pair<String, FeedLane>>()

    for ((idx, op) in ops.withIndex()) {
      when (op["op"]?.string) {
        "resetWindow" -> {
          val rawRows = op["rows"]?.array ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val parsed = ArrayList<FeedRow>(rawRows.size)
          val seen = HashSet<String>()
          for (raw in rawRows) {
            val row = parseRow(raw) ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
            if (!seen.add(row.id)) return FeedBackendOutcome.Rejected(revision, FeedRejection.DUPLICATE_ID, idx)
            parsed.add(row)
          }
          next.clear()
          next.addAll(parsed)
          isReset = true
          removedSet.clear()
          updatedSet.clear()
          textTouched.clear()
        }
        "insert" -> {
          val obj = op.obj ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          if (!obj.containsKey("afterId")) return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val afterVal = obj["afterId"]
          val insertAt = when (afterVal) {
            is JsonValue.Null -> 0
            is JsonValue.Str -> {
              val pos = next.indexOfFirst { it.id == afterVal.value }
              if (pos < 0) return FeedBackendOutcome.Rejected(revision, FeedRejection.UNKNOWN_ID, idx)
              pos + 1
            }
            else -> return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          }
          val rawRows = op["rows"]?.array ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val parsed = ArrayList<FeedRow>(rawRows.size)
          val existingIds = next.mapTo(HashSet()) { it.id }
          for (raw in rawRows) {
            val row = parseRow(raw) ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
            if (!existingIds.add(row.id)) return FeedBackendOutcome.Rejected(revision, FeedRejection.DUPLICATE_ID, idx)
            parsed.add(row)
          }
          next.addAll(insertAt, parsed)
        }
        "remove" -> {
          val rawIds = op["ids"]?.array ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          for (rawId in rawIds) {
            val id = rawId.string ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
            val pos = next.indexOfFirst { it.id == id }
            if (pos < 0) return FeedBackendOutcome.Rejected(revision, FeedRejection.UNKNOWN_ID, idx)
            next.removeAt(pos)
            removedSet.add(id)
          }
        }
        "updateItem" -> {
          val rawRow = op["row"] ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          var row = parseRow(rawRow) ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val pos = next.indexOfFirst { it.id == row.id }
          if (pos < 0) return FeedBackendOutcome.Rejected(revision, FeedRejection.UNKNOWN_ID, idx)
          if (next[pos].kind != row.kind) return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          if (row.text == null) row = row.copy(text = next[pos].text)
          if (row.output == null) row = row.copy(output = next[pos].output)
          next[pos] = row
          updatedSet.add(row.id)
        }
        "appendText" -> {
          val id = op["id"]?.string ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val lane = FeedLane.of(op["lane"]?.string) ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val offset = op["offset"]?.count ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val text = op["text"]?.string ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val base = op["base"]?.count ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val pos = next.indexOfFirst { it.id == id }
          if (pos < 0) return FeedBackendOutcome.Rejected(revision, FeedRejection.UNKNOWN_ID, idx)
          val cur = next[pos].lane(lane) ?: TextLane(0L, "")
          if (offset != cur.base + cur.value.length) return FeedBackendOutcome.Rejected(revision, FeedRejection.OFFSET_MISMATCH, idx)
          var nextVal = cur.value + text
          var nextBase = cur.base
          if (base > nextBase) {
            val drop = (base - nextBase).toInt()
            if (drop <= nextVal.length) {
              nextVal = nextVal.substring(drop)
              nextBase = base
            }
          }
          next[pos] = next[pos].withLane(lane, TextLane(nextBase, nextVal))
          textTouched.add(id to lane)
        }
        "replaceText" -> {
          val id = op["id"]?.string ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val lane = FeedLane.of(op["lane"]?.string) ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val base = op["base"]?.count ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val text = op["text"]?.string ?: return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
          val pos = next.indexOfFirst { it.id == id }
          if (pos < 0) return FeedBackendOutcome.Rejected(revision, FeedRejection.UNKNOWN_ID, idx)
          next[pos] = next[pos].withLane(lane, TextLane(base, text))
          textTouched.add(id to lane)
        }
        else -> return FeedBackendOutcome.Rejected(revision, FeedRejection.INVALID, idx)
      }
    }

    rows = next
    val prevRev = revision
    revision = to
    val prepended = oldRows.firstOrNull()?.let { first -> next.indexOfFirst { it.id == first.id } }?.let { it > 0 } ?: false

    if (isReset) {
      val newByPos = HashMap<String, Int>(next.size * 2)
      next.forEachIndexed { idx, row -> newByPos[row.id] = idx }
      val forgotten = ArrayList<String>()
      val kindChanged = ArrayList<String>()
      val surviving = ArrayList<Pair<Int, Int>>()
      for ((oldPos, old) in oldRows.withIndex()) {
        val newPos = newByPos[old.id]
        if (newPos == null) {
          forgotten.add(old.id)
        } else if (next[newPos].kind != old.kind) {
          forgotten.add(old.id)
          kindChanged.add(old.id)
        } else {
          surviving.add(oldPos to newPos)
        }
      }
      val removeDesc = ArrayList<Int>()
      val insertAsc = ArrayList<FeedRowPosition>()
      val rebindAsc = ArrayList<Int>()
      if (surviving.isNotEmpty()) {
        // Keep strictly increasing new positions greedily (valid edit script for test harness).
        val keepOld = BooleanArray(oldRows.size)
        val keepNew = IntArray(next.size) { -1 }
        var lastNew = -1
        for ((opPos, npPos) in surviving) {
          if (npPos > lastNew) {
            keepOld[opPos] = true
            keepNew[npPos] = opPos
            lastNew = npPos
          }
        }
        for (p in oldRows.indices.reversed()) {
          if (!keepOld[p]) removeDesc.add(p)
        }
        for (p in next.indices) {
          val oldP = keepNew[p]
          if (oldP < 0) {
            insertAsc.add(FeedRowPosition(next[p].id, p))
          } else if (oldRows[oldP] != next[p]) {
            rebindAsc.add(p)
          }
        }
      }
      return FeedBackendOutcome.Applied(
        FeedAppliedDelta(
          fromRevision = prevRev,
          revision = to,
          diff = FeedDiff(reset = true),
          commands = FeedViewCommands(
            reset = true,
            structural = true,
            resetForgottenIds = forgotten,
            resetKindChangedIds = kindChanged,
            resetKeptSameKindCount = surviving.size,
            resetRemovedPositionsDesc = removeDesc,
            resetInsertedPositionsAsc = insertAsc,
            resetReboundPositionsAsc = rebindAsc,
            prepended = prepended,
            changesContentSize = true,
          ),
          resetRows = ArrayList(next),
        ),
      )
    }

    val oldPos = HashMap<String, Int>(oldRows.size * 2)
    oldRows.forEachIndexed { idx, row -> oldPos[row.id] = idx }
    val newPos = HashMap<String, Int>(next.size * 2)
    next.forEachIndexed { idx, row -> newPos[row.id] = idx }
    val inserted = ArrayList<String>()
    val reloaded = ArrayList<String>()
    val updated = ArrayList<String>()
    val removed = ArrayList<String>()
    val insertedPos = ArrayList<FeedRowPosition>()
    val updatedPos = ArrayList<FeedRowPosition>()
    val removedPosDesc = ArrayList<Int>()
    val changedRows = ArrayList<FeedRow>()

    for ((pos, row) in next.withIndex()) {
      if (!oldPos.containsKey(row.id)) {
        inserted.add(row.id)
        insertedPos.add(FeedRowPosition(row.id, pos))
        changedRows.add(row)
      } else if (removedSet.contains(row.id)) {
        reloaded.add(row.id)
        insertedPos.add(FeedRowPosition(row.id, pos))
        changedRows.add(row)
      } else if (updatedSet.contains(row.id)) {
        updated.add(row.id)
        updatedPos.add(FeedRowPosition(row.id, pos))
        changedRows.add(row)
      }
    }
    for (pos in oldRows.indices.reversed()) {
      val id = oldRows[pos].id
      if (!newPos.containsKey(id)) {
        removed.add(id)
        removedPosDesc.add(pos)
      } else if (removedSet.contains(id)) {
        removedPosDesc.add(pos)
      }
    }
    removed.reverse()

    val excluded = HashSet<String>().apply { addAll(inserted); addAll(reloaded); addAll(updated) }
    val seenText = HashSet<String>()
    val textKeys = ArrayList<String>()
    val textUpdates = ArrayList<FeedTextLaneUpdate>()
    val textDeltas = ArrayList<FeedTextLaneDelta>()
    for ((id, lane) in textTouched) {
      if (excluded.contains(id)) continue
      val pos = newPos[id] ?: continue
      val laneVal = next[pos].lane(lane) ?: continue
      val key = "$id:${lane.wire}"
      if (seenText.add(key)) {
        textKeys.add(key)
        textUpdates.add(FeedTextLaneUpdate(id, lane, pos))
        textDeltas.add(FeedTextLaneDelta.Replace(id, lane, pos, laneVal.base, laneVal.value))
      }
    }

    val structural = inserted.isNotEmpty() || removed.isNotEmpty() || reloaded.isNotEmpty()
    return FeedBackendOutcome.Applied(
      FeedAppliedDelta(
        fromRevision = prevRev,
        revision = to,
        diff = FeedDiff(false, inserted, removed, reloaded, updated, textKeys),
        commands = FeedViewCommands(
          reset = false,
          structural = structural,
          removedPositionsDesc = removedPosDesc,
          insertedPositionsAsc = insertedPos,
          updatedPositions = updatedPos,
          textUpdates = textUpdates,
          prepended = prepended,
          changesContentSize = structural || updated.isNotEmpty() || textUpdates.isNotEmpty(),
        ),
        orderedIds = if (structural) next.map { it.id } else emptyList(),
        changedRows = changedRows,
        textDeltas = textDeltas,
      ),
    )
  }
}
