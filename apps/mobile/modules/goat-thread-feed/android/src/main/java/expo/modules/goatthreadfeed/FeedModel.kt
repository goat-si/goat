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
    private val byWire = values().associateBy { it.wire }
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
  private val heldRows = ArrayList<FeedRow>()
  val rows: List<FeedRow> get() = heldRows
  private val positions = HashMap<String, Int>()

  fun row(id: String): FeedRow? = positions[id]?.let { heldRows[it] }

  fun position(id: String): Int? = positions[id]

  fun reset() {
    revision = 0L
    heldRows.clear()
    positions.clear()
  }

  /** Commits a Rust-projected delta into the local view mirror. Returns `false` if `fromRevision` does not match. */
  fun commit(delta: FeedAppliedDelta): Boolean {
    if (delta.fromRevision != revision) return false

    if (delta.diff.reset) {
      heldRows.clear()
      heldRows.addAll(delta.resetRows)
      positions.clear()
      for (i in heldRows.indices) {
        positions[heldRows[i].id] = i
      }
      revision = delta.revision
      return true
    }

    if (!delta.commands.structural) {
      val changedById = HashMap<String, FeedRow>(delta.changedRows.size * 2)
      for (row in delta.changedRows) changedById[row.id] = row
      for (item in delta.commands.updatedPositions) {
        if (item.position !in heldRows.indices) return false
        val updated = changedById[item.id] ?: return false
        heldRows[item.position] = updated
      }
      for (laneDelta in delta.textDeltas) {
        if (!applyTextDelta(laneDelta, heldRows)) return false
      }
      revision = delta.revision
      return true
    }

    val changedById = HashMap<String, FeedRow>(delta.changedRows.size * 2)
    for (row in delta.changedRows) changedById[row.id] = row
    val nextRows = ArrayList<FeedRow>(delta.orderedIds.size)
    val nextPositions = HashMap<String, Int>(delta.orderedIds.size * 2)
    for (i in delta.orderedIds.indices) {
      val id = delta.orderedIds[i]
      val resolved = changedById[id] ?: positions[id]?.let { heldRows[it] } ?: return false
      nextRows.add(resolved)
      nextPositions[id] = i
    }
    for (laneDelta in delta.textDeltas) {
      if (!applyTextDelta(laneDelta, nextRows)) return false
    }
    heldRows.clear()
    heldRows.addAll(nextRows)
    positions.clear()
    positions.putAll(nextPositions)
    revision = delta.revision
    return true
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
