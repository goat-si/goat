package expo.modules.goatthreadfeed

import java.util.concurrent.atomic.AtomicReference

enum class FeedKind(val wire: String, val lanes: List<FeedLane>) {
  USER("user", listOf(FeedLane.TEXT)),
  ASSISTANT("assistant", listOf(FeedLane.TEXT)),
  REASONING("reasoning", listOf(FeedLane.TEXT)),
  TOOL("tool", listOf(FeedLane.OUTPUT)),
  DIFF("diff", emptyList()),
  PLAN("plan", emptyList()),
  APPROVAL("approval", emptyList()),
  SUBAGENT("subagent", emptyList()),
  ARTIFACT("artifact", emptyList()),
  MEDIA("media", emptyList()),
  STATUS("status", listOf(FeedLane.TEXT)),
  SEPARATOR("separator", emptyList()),
  BOT_ACTIVITY("botActivity", emptyList()),
  HTML_RENDER("htmlRender", emptyList()),
  MCP_APP("mcpApp", emptyList());

  val isWebView: Boolean get() = this == HTML_RENDER || this == MCP_APP

  companion object {
    internal val ENTRIES: Array<FeedKind> = values()
    private val byWire = ENTRIES.associateBy { it.wire }
    fun of(wire: String?): FeedKind? = wire?.let { byWire[it] }
  }
}

enum class FeedLane(val wire: String) {
  TEXT("text"),
  OUTPUT("output");

  companion object {
    fun of(wire: String?): FeedLane? = when (wire) {
      "text" -> TEXT
      "output" -> OUTPUT
      else -> null
    }
  }
}

/** `{ base, value }` projected by Rust `goat2-client-core`. */
data class TextLane(val base: Long, val value: String)

data class FeedRow(
  val id: String,
  val kind: FeedKind,
  val text: TextLane?,
  val output: TextLane?,
  val fields: Map<String, JsonValue>,
) {
  fun lane(name: FeedLane): TextLane? = if (name == FeedLane.TEXT) text else output

  fun withLane(name: FeedLane, lane: TextLane?): FeedRow =
    if (name == FeedLane.TEXT) copy(text = lane) else copy(output = lane)

  fun string(key: String): String? = fields[key]?.string
  fun bool(key: String): Boolean? = fields[key]?.bool
  fun number(key: String): Double? = fields[key]?.number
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
  val changesContentSize: Boolean
    get() = reset || inserted.isNotEmpty() || removed.isNotEmpty() || reloaded.isNotEmpty() || updated.isNotEmpty() || text.isNotEmpty()
}

enum class FeedRejection(val wire: String) {
  REVISION_GAP("revision_gap"),
  OFFSET_MISMATCH("offset_mismatch"),
  UNKNOWN_ID("unknown_id"),
  DUPLICATE_ID("duplicate_id"),
  INVALID("invalid"),
}

data class FeedRowPosition(val id: String, val position: Int)

data class FeedTextLaneUpdate(val id: String, val lane: FeedLane, val position: Int)

sealed class FeedTextLaneDelta {
  data class Append(
    val id: String,
    val lane: FeedLane,
    val position: Int,
    val text: String,
    val base: Long,
  ) : FeedTextLaneDelta()

  data class Replace(
    val id: String,
    val lane: FeedLane,
    val position: Int,
    val base: Long,
    val value: String,
  ) : FeedTextLaneDelta()
}

/** Precomputed native view commands projected by Rust `goat2-client-core::FeedReducer`. */
data class FeedViewCommands(
  val reset: Boolean = false,
  val structural: Boolean = false,
  val resetForgottenIds: List<String> = emptyList(),
  val resetKindChangedIds: List<String> = emptyList(),
  val resetKeptSameKindCount: Int = 0,
  val resetRemovedPositionsDesc: List<Int> = emptyList(),
  val resetInsertedPositionsAsc: List<FeedRowPosition> = emptyList(),
  val resetReboundPositionsAsc: List<Int> = emptyList(),
  val removedPositionsDesc: List<Int> = emptyList(),
  val insertedPositionsAsc: List<FeedRowPosition> = emptyList(),
  val updatedPositions: List<FeedRowPosition> = emptyList(),
  val textUpdates: List<FeedTextLaneUpdate> = emptyList(),
  val prepended: Boolean = false,
  val changesContentSize: Boolean = false,
)

data class FeedAppliedDelta(
  val fromRevision: Long,
  val revision: Long,
  val diff: FeedDiff,
  val commands: FeedViewCommands,
  val resetRows: List<FeedRow> = emptyList(),
  val orderedIds: List<String> = emptyList(),
  val changedRows: List<FeedRow> = emptyList(),
  val textDeltas: List<FeedTextLaneDelta> = emptyList(),
)

sealed class FeedBackendOutcome {
  data class Applied(val delta: FeedAppliedDelta) : FeedBackendOutcome()
  data class Rejected(val revision: Long, val reason: FeedRejection, val opIndex: Int) : FeedBackendOutcome()
}

class FeedBackendException(
  val code: String,
  message: String,
  val poisoned: Boolean = false,
  cause: Throwable? = null,
) : RuntimeException(message, cause)

interface FeedReducerBackend {
  fun applyBatchStructured(batch: Map<String, Any?>): FeedBackendOutcome
  fun applyBatchJson(rawJson: String): FeedBackendOutcome
  fun reset()
}

/** Process-wide registry populated lazily by `GoatPenRsModule.OnCreate` (never calls into Rust at registration). */
object FeedReducerRegistry {
  private val factoryRef = AtomicReference<(() -> FeedReducerBackend)?>(null)

  fun register(factory: () -> FeedReducerBackend) {
    factoryRef.set(factory)
  }

  fun clearForTesting() {
    factoryRef.set(null)
  }

  val isAvailable: Boolean get() = factoryRef.get() != null

  fun makeBackend(): FeedReducerBackend? = factoryRef.get()?.invoke()
}

val FEED_APPROVAL_DECISIONS = listOf("accept", "acceptForSession", "decline", "cancel")

/** Dumb view mirror of Rust's `FeedReducer` state: holds only projected rows and applies Rust deltas in O(touched)/O(N). */
class FeedModel {
  var revision: Long = 0L
    private set
  private var heldRows = ArrayList<FeedRow>()
  val rows: List<FeedRow> get() = heldRows
  private var positions = HashMap<String, Int>()

  fun row(id: String): FeedRow? = positions[id]?.let { heldRows[it] }

  fun position(id: String): Int? = positions[id]

  fun reset() {
    revision = 0L
    heldRows.clear()
    positions.clear()
  }

  private fun mapCapacity(expectedSize: Int): Int = maxOf(4, (expectedSize * 4) / 3 + 1)

  /** Commits a Rust-projected delta into the local view mirror. Returns `false` atomically on mismatch. */
  fun commit(delta: FeedAppliedDelta): Boolean {
    if (delta.fromRevision != revision) return false

    if (delta.diff.reset) {
      val nextRows = ArrayList<FeedRow>(delta.resetRows.size)
      nextRows.addAll(delta.resetRows)
      val nextPositions = HashMap<String, Int>(mapCapacity(nextRows.size))
      for (i in nextRows.indices) {
        nextPositions[nextRows[i].id] = i
      }
      heldRows = nextRows
      positions = nextPositions
      revision = delta.revision
      return true
    }

    if (!delta.commands.structural) {
      val updatedPositions = delta.commands.updatedPositions
      val textDeltas = delta.textDeltas
      // Zero-allocation fast path for pure streaming text deltas.
      if (updatedPositions.isEmpty()) {
        for (i in textDeltas.indices) {
          if (!canApplyTextDelta(textDeltas[i], heldRows.size) { pos -> heldRows[pos].id }) return false
        }
        for (i in textDeltas.indices) {
          applyTextDelta(textDeltas[i], heldRows)
        }
        revision = delta.revision
        return true
      }

      val resolvedUpdates = Array<FeedRow?>(updatedPositions.size) { null }
      if (updatedPositions.size == 1 && delta.changedRows.size == 1) {
        val item = updatedPositions[0]
        val row = delta.changedRows[0]
        if (item.position !in heldRows.indices || heldRows[item.position].id != item.id || row.id != item.id) return false
        resolvedUpdates[0] = row
      } else {
        val changedById = HashMap<String, FeedRow>(mapCapacity(delta.changedRows.size))
        for (row in delta.changedRows) changedById[row.id] = row
        for (i in updatedPositions.indices) {
          val item = updatedPositions[i]
          if (item.position !in heldRows.indices || heldRows[item.position].id != item.id) return false
          val updated = changedById[item.id] ?: return false
          resolvedUpdates[i] = updated
        }
      }
      // Pre-validate textDeltas against post-update row identities before mutating heldRows.
      for (i in textDeltas.indices) {
        if (!canApplyTextDelta(textDeltas[i], heldRows.size) { pos ->
            var id = heldRows[pos].id
            for (u in updatedPositions.indices) {
              if (updatedPositions[u].position == pos) {
                id = resolvedUpdates[u]!!.id
                break
              }
            }
            id
          }
        ) return false
      }
      for (i in updatedPositions.indices) {
        heldRows[updatedPositions[i].position] = resolvedUpdates[i]!!
      }
      for (i in textDeltas.indices) {
        applyTextDelta(textDeltas[i], heldRows)
      }
      revision = delta.revision
      return true
    }

    // O(inserted + updated + textDeltas) atomic fast path for append-only tail inserts.
    val commands = delta.commands
    val insertedPositions = commands.insertedPositionsAsc
    val baseSize = heldRows.size
    if (
      commands.removedPositionsDesc.isEmpty() &&
      delta.diff.removed.isEmpty() &&
      delta.diff.reloaded.isEmpty() &&
      insertedPositions.isNotEmpty() &&
      delta.orderedIds.size == baseSize + insertedPositions.size &&
      isContiguousTailInsert(baseSize, insertedPositions, delta.orderedIds)
    ) {
      val changedById = HashMap<String, FeedRow>(mapCapacity(delta.changedRows.size))
      for (row in delta.changedRows) changedById[row.id] = row
      val resolvedInserts = Array<FeedRow?>(insertedPositions.size) { null }
      val seenNewIds = if (insertedPositions.size > 1) HashSet<String>(mapCapacity(insertedPositions.size)) else null
      for (k in insertedPositions.indices) {
        val id = insertedPositions[k].id
        if (positions.containsKey(id)) return false
        if (seenNewIds != null && !seenNewIds.add(id)) return false
        val row = changedById[id] ?: return false
        resolvedInserts[k] = row
      }
      val updatedPositions = commands.updatedPositions
      val resolvedUpdates = Array<FeedRow?>(updatedPositions.size) { null }
      for (i in updatedPositions.indices) {
        val item = updatedPositions[i]
        if (item.position !in 0 until baseSize || heldRows[item.position].id != item.id) return false
        val row = changedById[item.id] ?: return false
        resolvedUpdates[i] = row
      }
      val finalSize = baseSize + insertedPositions.size
      val textDeltas = delta.textDeltas
      for (i in textDeltas.indices) {
        if (!canApplyTextDelta(textDeltas[i], finalSize) { pos ->
            if (pos >= baseSize) {
              resolvedInserts[pos - baseSize]!!.id
            } else {
              var id = heldRows[pos].id
              for (u in updatedPositions.indices) {
                if (updatedPositions[u].position == pos) {
                  id = resolvedUpdates[u]!!.id
                  break
                }
              }
              id
            }
          }
        ) return false
      }
      // All validations passed: commit atomically in O(inserted + updated + textDeltas).
      heldRows.ensureCapacity(finalSize)
      for (k in resolvedInserts.indices) {
        val row = resolvedInserts[k]!!
        positions[row.id] = baseSize + k
        heldRows.add(row)
      }
      for (i in updatedPositions.indices) {
        heldRows[updatedPositions[i].position] = resolvedUpdates[i]!!
      }
      for (i in textDeltas.indices) {
        applyTextDelta(textDeltas[i], heldRows)
      }
      revision = delta.revision
      return true
    }

    val changedById = HashMap<String, FeedRow>(mapCapacity(delta.changedRows.size))
    for (row in delta.changedRows) changedById[row.id] = row
    val nextRows = ArrayList<FeedRow>(delta.orderedIds.size)
    val nextPositions = HashMap<String, Int>(mapCapacity(delta.orderedIds.size))
    for (i in delta.orderedIds.indices) {
      val id = delta.orderedIds[i]
      val resolved = changedById[id] ?: positions[id]?.let { heldRows[it] } ?: return false
      nextRows.add(resolved)
      nextPositions[id] = i
    }
    for (laneDelta in delta.textDeltas) {
      if (!applyTextDelta(laneDelta, nextRows)) return false
    }
    heldRows = nextRows
    positions = nextPositions
    revision = delta.revision
    return true
  }

  private fun isContiguousTailInsert(
    baseSize: Int,
    insertedPositions: List<FeedRowPosition>,
    orderedIds: List<String>,
  ): Boolean {
    for (k in insertedPositions.indices) {
      val expectedPos = baseSize + k
      val item = insertedPositions[k]
      if (item.position != expectedPos || orderedIds[expectedPos] != item.id) return false
    }
    return true
  }

  private inline fun canApplyTextDelta(
    laneDelta: FeedTextLaneDelta,
    size: Int,
    idAt: (Int) -> String,
  ): Boolean {
    return when (laneDelta) {
      is FeedTextLaneDelta.Append -> laneDelta.position in 0 until size && idAt(laneDelta.position) == laneDelta.id
      is FeedTextLaneDelta.Replace -> laneDelta.position in 0 until size && idAt(laneDelta.position) == laneDelta.id
    }
  }

  private fun applyTextDelta(laneDelta: FeedTextLaneDelta, target: ArrayList<FeedRow>): Boolean {
    return when (laneDelta) {
      is FeedTextLaneDelta.Append -> {
        if (laneDelta.position !in target.indices) return false
        val row = target[laneDelta.position]
        if (row.id != laneDelta.id) return false
        val existing = row.lane(laneDelta.lane)
        val nextValue = (existing?.value ?: "") + laneDelta.text
        target[laneDelta.position] = row.withLane(laneDelta.lane, TextLane(laneDelta.base, nextValue))
        true
      }
      is FeedTextLaneDelta.Replace -> {
        if (laneDelta.position !in target.indices) return false
        val row = target[laneDelta.position]
        if (row.id != laneDelta.id) return false
        target[laneDelta.position] = row.withLane(laneDelta.lane, TextLane(laneDelta.base, laneDelta.value))
        true
      }
    }
  }
}
