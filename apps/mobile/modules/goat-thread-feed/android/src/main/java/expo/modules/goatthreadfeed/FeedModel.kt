package expo.modules.goatthreadfeed

enum class FeedKind(val wire: String) {
  USER("user"), ASSISTANT("assistant"), REASONING("reasoning"), TOOL("tool"), DIFF("diff"), PLAN("plan"),
  APPROVAL("approval"), SUBAGENT("subagent"), ARTIFACT("artifact"), MEDIA("media"), STATUS("status"),
  SEPARATOR("separator"), BOT_ACTIVITY("botActivity"), HTML_RENDER("htmlRender"), MCP_APP("mcpApp");

  val lanes: List<FeedLane>
    get() = when (this) {
      USER, ASSISTANT, REASONING, STATUS -> listOf(FeedLane.TEXT)
      TOOL -> listOf(FeedLane.OUTPUT)
      else -> emptyList()
    }

  val isWebView: Boolean get() = this == HTML_RENDER || this == MCP_APP

  companion object {
    private val byWire = values().associateBy { it.wire }
    fun of(wire: String?): FeedKind? = wire?.let { byWire[it] }
  }
}

enum class FeedLane(val wire: String) {
  TEXT("text"), OUTPUT("output");

  companion object {
    fun of(wire: String?): FeedLane? = values().firstOrNull { it.wire == wire }
  }
}

/** `{ base, value }` of `goat2-client-core` `ChangeBatch`; Kotlin strings are UTF-16 already. */
data class TextLane(val base: Int, val value: String) {
  val end: Int get() = base + value.length
}

data class FeedRow(
  val id: String,
  val kind: FeedKind,
  val text: TextLane?,
  val output: TextLane?,
  val fields: Map<String, JsonValue>,
) {
  fun lane(name: FeedLane): TextLane? = if (name == FeedLane.TEXT) text else output
  fun withLane(name: FeedLane, lane: TextLane?): FeedRow = if (name == FeedLane.TEXT) copy(text = lane) else copy(output = lane)
  fun string(key: String): String? = fields[key]?.string
  fun bool(key: String): Boolean = fields[key]?.bool ?: false
}

data class FeedDiff(
  val reset: Boolean = false,
  val inserted: List<String> = emptyList(),
  val removed: List<String> = emptyList(),
  val reloaded: List<String> = emptyList(),
  val updated: List<String> = emptyList(),
  /** `id:lane` keys whose text changed in place. */
  val text: List<String> = emptyList(),
) {
  /** Any change that can move the content height: a pinned feed follows the tail after it. */
  val changesContentSize: Boolean
    get() = reset || inserted.isNotEmpty() || removed.isNotEmpty() || reloaded.isNotEmpty() ||
      updated.isNotEmpty() || text.isNotEmpty()
}

enum class FeedRejection(val wire: String) {
  REVISION_GAP("revision_gap"), OFFSET_MISMATCH("offset_mismatch"), UNKNOWN_ID("unknown_id"),
  DUPLICATE_ID("duplicate_id"), INVALID("invalid"),
}

sealed class FeedBatchOutcome {
  data class Applied(val revision: Int, val diff: FeedDiff) : FeedBatchOutcome()
  data class Rejected(val revision: Int, val reason: FeedRejection, val opIndex: Int) : FeedBatchOutcome()
}

private class Rejection(val reason: FeedRejection) : Exception(reason.wire)

private enum class FieldType { STRING, BOOL, COUNT, HEIGHT, STATUS, TONE, URL, STRINGS, DECISIONS, PLAN_ITEMS, MEDIA_ITEMS, ACTIONS }

private class KindSchema(val required: Map<String, FieldType>, val optional: Map<String, FieldType>)

private val SCHEMAS: Map<FeedKind, KindSchema> = mapOf(
  FeedKind.USER to KindSchema(
    emptyMap(),
    mapOf("pending" to FieldType.BOOL, "timestamp" to FieldType.STRING, "meta" to FieldType.STRING, "actions" to FieldType.ACTIONS),
  ),
  FeedKind.ASSISTANT to KindSchema(
    emptyMap(),
    mapOf("streaming" to FieldType.BOOL, "model" to FieldType.STRING, "meta" to FieldType.STRING, "actions" to FieldType.ACTIONS),
  ),
  FeedKind.REASONING to KindSchema(emptyMap(), mapOf("collapsed" to FieldType.BOOL, "label" to FieldType.STRING)),
  FeedKind.TOOL to KindSchema(
    mapOf("title" to FieldType.STRING, "status" to FieldType.STATUS),
    mapOf("summary" to FieldType.STRING, "collapsed" to FieldType.BOOL, "finished" to FieldType.BOOL),
  ),
  FeedKind.DIFF to KindSchema(
    mapOf("path" to FieldType.STRING, "additions" to FieldType.COUNT, "deletions" to FieldType.COUNT),
    mapOf("turnId" to FieldType.STRING),
  ),
  FeedKind.PLAN to KindSchema(mapOf("title" to FieldType.STRING, "items" to FieldType.PLAN_ITEMS), emptyMap()),
  FeedKind.APPROVAL to KindSchema(
    mapOf("requestId" to FieldType.STRING, "title" to FieldType.STRING, "decisions" to FieldType.DECISIONS, "labels" to FieldType.STRINGS),
    mapOf("detail" to FieldType.STRING, "command" to FieldType.STRING, "resolved" to FieldType.BOOL),
  ),
  FeedKind.SUBAGENT to KindSchema(
    mapOf("threadId" to FieldType.STRING, "title" to FieldType.STRING, "status" to FieldType.STATUS),
    mapOf("detail" to FieldType.STRING, "canSteer" to FieldType.BOOL, "steerLabel" to FieldType.STRING),
  ),
  FeedKind.ARTIFACT to KindSchema(
    mapOf("artifactId" to FieldType.STRING, "title" to FieldType.STRING),
    mapOf("subtitle" to FieldType.STRING, "templateId" to FieldType.STRING, "templateLabel" to FieldType.STRING),
  ),
  FeedKind.MEDIA to KindSchema(mapOf("items" to FieldType.MEDIA_ITEMS), emptyMap()),
  FeedKind.STATUS to KindSchema(mapOf("tone" to FieldType.TONE), emptyMap()),
  FeedKind.SEPARATOR to KindSchema(mapOf("label" to FieldType.STRING), emptyMap()),
  FeedKind.BOT_ACTIVITY to KindSchema(
    mapOf("threadId" to FieldType.STRING, "title" to FieldType.STRING, "status" to FieldType.STATUS),
    mapOf("machine" to FieldType.STRING, "detail" to FieldType.STRING),
  ),
  FeedKind.HTML_RENDER to KindSchema(
    mapOf("uri" to FieldType.URL, "title" to FieldType.STRING, "height" to FieldType.HEIGHT),
    mapOf("preloadScript" to FieldType.STRING, "themeScript" to FieldType.STRING, "restoreLabel" to FieldType.STRING),
  ),
  FeedKind.MCP_APP to KindSchema(
    mapOf(
      "title" to FieldType.STRING, "appUri" to FieldType.URL, "document" to FieldType.STRING,
      "frameDomains" to FieldType.STRINGS, "height" to FieldType.HEIGHT,
    ),
    mapOf("restoreLabel" to FieldType.STRING),
  ),
)

val FEED_APPROVAL_DECISIONS = listOf("accept", "acceptForSession", "decline", "cancel")
private val WORK_STATUSES = setOf("running", "waiting", "done", "failed")
private val STATUS_TONES = setOf("info", "warning", "danger")
private val PLAN_STATES = setOf("pending", "active", "done")
private val MEDIA_KINDS = setOf("image", "video", "file")

/** An http(s) URL with a host and no user info, control characters or whitespace. */
fun feedIsHttpUrl(value: String): Boolean {
  val lower = value.lowercase()
  val rest = when {
    lower.startsWith("https://") -> value.substring(8)
    lower.startsWith("http://") -> value.substring(7)
    else -> return false
  }
  if (value.any { it.code <= 0x20 || it.code == 0x7f }) return false
  val authority = rest.takeWhile { it != '/' && it != '?' && it != '#' }
  return authority.isNotEmpty() && !authority.contains('@')
}

private fun fieldIsValid(type: FieldType, value: JsonValue?): Boolean {
  if (value == null) return false
  return when (type) {
    FieldType.STRING -> value.string != null
    FieldType.BOOL -> value.bool != null
    FieldType.COUNT -> value.count != null
    FieldType.HEIGHT -> value.number?.let { it.isFinite() && it > 0 } ?: false
    FieldType.STATUS -> value.string in WORK_STATUSES
    FieldType.TONE -> value.string in STATUS_TONES
    FieldType.URL -> value.string?.let(::feedIsHttpUrl) ?: false
    FieldType.STRINGS -> value.array?.all { it.string != null } ?: false
    FieldType.DECISIONS -> {
      val items = value.array ?: return false
      val names = items.mapNotNull { it.string }
      items.isNotEmpty() && names.size == items.size && names.toSet().size == names.size &&
        names.all { it in FEED_APPROVAL_DECISIONS }
    }
    FieldType.PLAN_ITEMS -> value.array?.all { it["text"]?.string != null && it["state"]?.string in PLAN_STATES } ?: false
    FieldType.MEDIA_ITEMS -> value.array?.all {
      it["id"]?.string != null && it["label"]?.string != null && it["kind"]?.string in MEDIA_KINDS
    } ?: false
    FieldType.ACTIONS -> value.array?.all {
      !it["id"]?.string.isNullOrEmpty() && it["label"]?.string != null && (it["symbol"] == null || it["symbol"]?.string != null)
    } ?: false
  }
}

/** The row if it satisfies its kind's schema (same rules as the TS reference `validateRow`). */
fun feedValidateRow(value: JsonValue?): FeedRow? {
  val obj = value?.obj ?: return null
  val id = obj["id"]?.string
  if (id.isNullOrEmpty()) return null
  val kind = FeedKind.of(obj["kind"]?.string) ?: return null
  val schema = SCHEMAS.getValue(kind)
  val lanes = HashMap<FeedLane, TextLane>()
  for (name in FeedLane.values()) {
    val raw = obj[name.wire] ?: continue
    if (name !in kind.lanes) return null
    val base = raw["base"]?.count ?: return null
    val text = raw["value"]?.string ?: return null
    lanes[name] = TextLane(base, text)
  }
  for ((field, type) in schema.required) if (!fieldIsValid(type, obj[field])) return null
  for ((field, type) in schema.optional) if (obj[field] != null && !fieldIsValid(type, obj[field])) return null
  // Every approval button has a localized title.
  if (kind == FeedKind.APPROVAL && obj["labels"]?.array?.size != obj["decisions"]?.array?.size) return null
  return FeedRow(id, kind, lanes[FeedLane.TEXT], lanes[FeedLane.OUTPUT], obj)
}

private val ALL_LANES = FeedLane.values()

private data class TextKey(val id: String, val lane: FeedLane)

fun laneKey(id: String, lane: FeedLane): String = id + ":" + lane.wire

/** The feed's rows and revision. `apply` is all-or-nothing and returns the exact list diff. */
class FeedModel {
  var revision = 0
    private set
  var rows: List<FeedRow> = emptyList()
    private set
  private var positions: Map<String, Int> = emptyMap()

  fun row(id: String): FeedRow? = positions[id]?.let { rows[it] }
  fun position(id: String): Int? = positions[id]

  /**
   * Rows a list must insert for `diff` (new and reloaded), in ascending new position: applied in this order
   * after the removals, every index already exists.
   */
  fun listInsertions(diff: FeedDiff): List<Pair<String, Int>> =
    (diff.inserted + diff.reloaded).mapNotNull { id -> positions[id]?.let { id to it } }.sortedBy { it.second }

  fun apply(batch: JsonValue?): FeedBatchOutcome {
    val from = batch?.get("fromRevision")?.count
    val to = batch?.get("revision")?.count
    val ops = batch?.get("ops")?.array
    if (from == null || to == null || ops == null) return FeedBatchOutcome.Rejected(revision, FeedRejection.INVALID, -1)
    if (from != revision) return FeedBatchOutcome.Rejected(revision, FeedRejection.REVISION_GAP, -1)
    if (to <= from) return FeedBatchOutcome.Rejected(revision, FeedRejection.INVALID, -1)
    val work = Work(rows, positions)
    for ((index, op) in ops.withIndex()) {
      try {
        work.apply(op)
      } catch (rejection: Rejection) {
        return FeedBatchOutcome.Rejected(revision, rejection.reason, index)
      }
    }
    work.finish()
    val diff = work.diff(rows)
    rows = work.finalRows()
    positions = work.finalPositions()
    revision = to
    return FeedBatchOutcome.Applied(to, diff)
  }

  /**
   * Doubly-linked row order keyed by id for a batch's structural ops: each insert or remove costs O(rows named)
   * instead of shifting an ArrayList and reindexing all positions on every op (which made catch-up batches
   * O(ops * rows) on the main thread after returning from the background).
   */
  private class LinkedRows(initial: List<FeedRow>) {
    class Node(var row: FeedRow, var prev: Node? = null, var next: Node? = null)

    val byId = HashMap<String, Node>(initial.size * 2)
    var head: Node? = null
    var tail: Node? = null

    init {
      for (row in initial) linkAfter(row, tail)
    }

    fun linkAfter(row: FeedRow, after: Node?): Node {
      val following = if (after != null) after.next else head
      val node = Node(row, prev = after, next = following)
      byId[row.id] = node
      if (after != null) after.next = node else head = node
      if (following != null) following.prev = node else tail = node
      return node
    }

    fun unlink(id: String) {
      val node = byId.remove(id) ?: return
      val before = node.prev
      val after = node.next
      if (before != null) before.next = after else head = after
      if (after != null) after.prev = before else tail = before
      node.prev = null
      node.next = null
    }

    fun toOrderedList(): ArrayList<FeedRow> {
      val out = ArrayList<FeedRow>(byId.size)
      var cursor = head
      while (cursor != null) {
        out.add(cursor.row)
        cursor = cursor.next
      }
      return out
    }
  }

  private class Work(
    private val baseRows: List<FeedRow>,
    private val basePositions: Map<String, Int>,
  ) {
    private var workingRows: ArrayList<FeedRow>? = null
    private var workingPositions: HashMap<String, Int>? = null
    /** Lazily built on the batch's first non-empty insert or remove; `finish()` lays it back out once. */
    private var linked: LinkedRows? = null
    private var structural = false
    val removedDuringBatch = HashSet<String>()
    val updated = HashSet<String>()
    val textLanes = HashSet<TextKey>()
    var reset = false

    fun finalRows(): List<FeedRow> = workingRows ?: baseRows
    fun finalPositions(): Map<String, Int> = workingPositions ?: basePositions

    private fun currentRows(): List<FeedRow> = workingRows ?: baseRows
    private fun currentPositions(): Map<String, Int> = workingPositions ?: basePositions

    private fun contains(id: String): Boolean = linked?.byId?.containsKey(id) ?: currentPositions().containsKey(id)

    private fun row(id: String): FeedRow? {
      val order = linked
      if (order != null) return order.byId[id]?.row
      val position = currentPositions()[id] ?: return null
      return currentRows()[position]
    }

    private fun setRow(row: FeedRow) {
      val order = linked
      if (order != null) {
        order.byId[row.id]?.row = row
        return
      }
      val position = currentPositions()[row.id] ?: return
      val list = workingRows ?: ArrayList(baseRows).also { workingRows = it }
      list[position] = row
    }

    private fun ensureLinked(): LinkedRows {
      val existing = linked
      if (existing != null) return existing
      val created = LinkedRows(currentRows())
      linked = created
      workingRows = null
      workingPositions = null
      return created
    }

    private fun buildPositions(list: List<FeedRow>): HashMap<String, Int> {
      val map = HashMap<String, Int>(list.size * 2)
      list.forEachIndexed { index, row -> map[row.id] = index }
      return map
    }

    fun finish() {
      val order = linked ?: return
      val ordered = order.toOrderedList()
      workingRows = ordered
      workingPositions = buildPositions(ordered)
      linked = null
    }

    private fun reject(reason: FeedRejection): Nothing = throw Rejection(reason)

    fun apply(op: JsonValue) {
      val obj = op.obj ?: reject(FeedRejection.INVALID)
      when (obj["op"]?.string) {
        "insert" -> {
          val after = obj["afterId"] ?: reject(FeedRejection.INVALID)
          val raw = obj["rows"]?.array ?: reject(FeedRejection.INVALID)
          if (after != JsonValue.Null && after.string == null) reject(FeedRejection.INVALID)
          val incoming = raw.map { feedValidateRow(it) ?: reject(FeedRejection.INVALID) }
          val seen = HashSet<String>(incoming.size * 2)
          for (row in incoming) {
            if (!seen.add(row.id) || contains(row.id)) reject(FeedRejection.DUPLICATE_ID)
          }
          val afterId = after.string
          if (afterId != null && !contains(afterId)) reject(FeedRejection.UNKNOWN_ID)
          if (incoming.isEmpty()) return
          val order = ensureLinked()
          var anchor = if (afterId == null) null else order.byId[afterId]
          for (row in incoming) anchor = order.linkAfter(row, anchor)
          structural = true
        }
        "appendText" -> {
          val id = obj["id"]?.string ?: reject(FeedRejection.INVALID)
          val lane = FeedLane.of(obj["lane"]?.string) ?: reject(FeedRejection.INVALID)
          val offset = obj["offset"]?.count ?: reject(FeedRejection.INVALID)
          val base = obj["base"]?.count ?: reject(FeedRejection.INVALID)
          val text = obj["text"]?.string ?: reject(FeedRejection.INVALID)
          val row = row(id) ?: reject(FeedRejection.UNKNOWN_ID)
          if (lane !in row.kind.lanes) reject(FeedRejection.INVALID)
          val held = row.lane(lane) ?: TextLane(0, "")
          if (offset != held.end) reject(FeedRejection.OFFSET_MISMATCH)
          if (base < held.base) reject(FeedRejection.INVALID)
          val joined = held.value + text
          val drop = base - held.base
          if (drop > joined.length) reject(FeedRejection.INVALID)
          if (drop > 0 && drop < joined.length && Character.isHighSurrogate(joined[drop - 1]) && Character.isLowSurrogate(joined[drop])) {
            reject(FeedRejection.INVALID)
          }
          setRow(row.withLane(lane, TextLane(base, joined.substring(drop))))
          textLanes.add(TextKey(id, lane))
        }
        "replaceText" -> {
          val id = obj["id"]?.string ?: reject(FeedRejection.INVALID)
          val lane = FeedLane.of(obj["lane"]?.string) ?: reject(FeedRejection.INVALID)
          val base = obj["base"]?.count ?: reject(FeedRejection.INVALID)
          val text = obj["text"]?.string ?: reject(FeedRejection.INVALID)
          val row = row(id) ?: reject(FeedRejection.UNKNOWN_ID)
          if (lane !in row.kind.lanes) reject(FeedRejection.INVALID)
          setRow(row.withLane(lane, TextLane(base, text)))
          textLanes.add(TextKey(id, lane))
        }
        "updateItem" -> {
          var incoming = feedValidateRow(obj["row"]) ?: reject(FeedRejection.INVALID)
          val held = row(incoming.id) ?: reject(FeedRejection.UNKNOWN_ID)
          if (held.kind != incoming.kind) reject(FeedRejection.INVALID)
          if (incoming.text == null) incoming = incoming.copy(text = held.text)
          if (incoming.output == null) incoming = incoming.copy(output = held.output)
          setRow(incoming)
          updated.add(incoming.id)
        }
        "remove" -> {
          val raw = obj["ids"]?.array ?: reject(FeedRejection.INVALID)
          val ids = raw.mapNotNull { it.string }
          if (ids.size != raw.size) reject(FeedRejection.INVALID)
          val unique = HashSet<String>(ids.size * 2)
          for (id in ids) if (!unique.add(id)) reject(FeedRejection.INVALID)
          for (id in ids) if (!contains(id)) reject(FeedRejection.UNKNOWN_ID)
          if (ids.isEmpty()) return
          val order = ensureLinked()
          for (id in ids) order.unlink(id)
          removedDuringBatch.addAll(ids)
          structural = true
        }
        "resetWindow" -> {
          val raw = obj["rows"]?.array ?: reject(FeedRejection.INVALID)
          val incoming = raw.map { feedValidateRow(it) ?: reject(FeedRejection.INVALID) }
          val seen = HashSet<String>(incoming.size * 2)
          for (row in incoming) if (!seen.add(row.id)) reject(FeedRejection.DUPLICATE_ID)
          linked = null
          val nextRows = ArrayList(incoming)
          workingRows = nextRows
          workingPositions = buildPositions(nextRows)
          reset = true
        }
        else -> reject(FeedRejection.INVALID)
      }
    }

    fun diff(old: List<FeedRow>): FeedDiff {
      if (reset) return FeedDiff(reset = true)
      val rows = finalRows()
      val positions = finalPositions()
      if (!structural) {
        val updatedIds = when {
          updated.isEmpty() -> emptyList()
          updated.size == 1 -> updated.toList()
          else -> updated.sortedBy { positions[it] ?: Int.MAX_VALUE }
        }
        val text = if (textLanes.isEmpty()) {
          emptyList()
        } else {
          val kept = ArrayList<TextKey>(textLanes.size)
          for (key in textLanes) {
            if (key.id !in updated) kept.add(key)
          }
          if (kept.size > 1) {
            kept.sortWith(compareBy<TextKey>({ positions[it.id] ?: Int.MAX_VALUE }, { it.lane.ordinal }))
          }
          kept.map { laneKey(it.id, it.lane) }
        }
        return FeedDiff(false, emptyList(), emptyList(), emptyList(), updatedIds, text)
      }
      val oldIds = HashSet<String>(old.size * 2)
      for (row in old) oldIds.add(row.id)
      val inserted = ArrayList<String>()
      val reloaded = ArrayList<String>()
      val updatedIds = ArrayList<String>()
      val text = ArrayList<String>()
      val hasText = textLanes.isNotEmpty()
      for (row in rows) {
        when {
          row.id !in oldIds -> inserted.add(row.id)
          row.id in removedDuringBatch -> reloaded.add(row.id)
          row.id in updated -> updatedIds.add(row.id)
          hasText -> for (lane in ALL_LANES) {
            if (TextKey(row.id, lane) in textLanes) text.add(laneKey(row.id, lane))
          }
        }
      }
      val removed = ArrayList<String>()
      for (row in old) {
        if (!positions.containsKey(row.id)) removed.add(row.id)
      }
      return FeedDiff(false, inserted, removed, reloaded, updatedIds, text)
    }
  }
}
