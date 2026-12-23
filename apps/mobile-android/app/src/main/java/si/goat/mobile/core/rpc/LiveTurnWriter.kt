package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem

/** Puts what the agents write right now into the threads that phones show: [text] holds the words, the snapshots hold the rows. */
internal class LiveTurnWriter(
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val shownFlows: ConcurrentHashMap<String, MutableStateFlow<String>>,
    private val clockMs: () -> Long,
) {
    val text = LiveTurnText(shownFlows)
    @Volatile var onGap: ((transportEnvId: String, subId: String, itemId: String) -> Unit)? = null

    /** The log holds [items], so nothing is written into them any more. Returns the rows that showed them until now. */
    fun logHolds(scopedId: String, items: List<ThreadFeedItem>): Set<String> {
        val open = openRunId(scopedId)
        return items.filter { !it.isUnlogged && (open == null || it.runId == null || it.runId == open) }
            .mapNotNullTo(HashSet()) { text.finish(scopedId, it.id, it.runId) }
    }

    private fun openRunId(scopedId: String): String? = threadFlows[scopedId]?.value?.runBoundaries?.openRun()?.runId

    fun answer(scopedId: String, itemId: String): String? = text.entry(scopedId, itemId)?.takeIf { it.isAnswer }?.text
    fun isFinished(scopedId: String, itemId: String): Boolean = itemId.isNotEmpty() && text.isFinished(scopedId, itemId, openRunId(scopedId))

    /** The whole answer came another way than through the log. */
    fun finishAnswer(scopedId: String, itemId: String) { text.finish(scopedId, itemId, openRunId(scopedId)) }

    /** An append is shown only when its offset continues the text held. A lost one is asked for again. */
    fun step(transportEnvId: String, scopedId: String, itemId: String, root: JSONObject): TextAppendStep {
        val offset = if (root.has("offset")) root.optLong("offset", 0L) else null
        val piece = root.optNonNullString("text")
        val replace = root.optBoolean("replace", false)
        val step = text.step(scopedId, itemId, piece, offset, replace)
        val subId = root.optNonNullString("subId").trim()
        if (step is TextAppendStep.Gap && step.isNew && subId.isNotEmpty()) onGap?.invoke(transportEnvId, subId, itemId)
        return step
    }

    /** Adds a piece to the item's text and shows the item, with its first words, in the turn that runs. */
    fun write(scopedId: String, itemId: String, isAnswer: Boolean, step: TextAppendStep) {
        val runId = threadFlows[scopedId]?.value?.let { it.forLiveItem() ?: it }?.runBoundaries?.openRun()?.runId
        val entry = text.write(scopedId, itemId, isAnswer, step) {
            // An item of an older turn can have the same id, and a list cannot hold two rows of one id.
            val isTaken = threadFlows[scopedId]?.value?.items?.any { it.id == itemId && !it.isUnlogged } == true
            if (isTaken) "$itemId@${runId.orEmpty()}" else itemId
        } ?: return
        val hasRow = itemId.isNotEmpty() && entry.text.isNotBlank() && !(isAnswer && Beta18NoReplySuppression.isSuppressedStreamingAssistant(entry.text))
        threadFlows[scopedId]?.update { current ->
            val base = current?.let { it.forLiveItem() ?: it }
            when {
                base == null -> null
                !hasRow -> if (base.isStreaming) base else base.copy(isStreaming = true)
                isAnswer -> base.withLiveAnswer(entry.rowId, runId, text.heldAnswers(scopedId), clockMs())
                else -> base.withLiveReasoning(entry.rowId, runId, entry.text, clockMs())
            }
        }
    }

    /** Ends the live text of what [lines] finish, and returns the rows that showed it. */
    fun end(
        scopedId: String, lines: List<JSONObject>, starts: Map<String, Long>, finishes: Map<String, Long>, endsAll: Boolean, hasAnswer: Boolean,
        clear: () -> Unit,
    ): Set<String> {
        val open = ThreadPageMerge.liveRuns(threadFlows[scopedId]?.value?.runBoundaries.orEmpty(), starts, finishes, endsAll, clockMs()).openRun()
        val rows = HashSet<String>()
        if (starts.isNotEmpty() || ((finishes.isNotEmpty() || endsAll) && open == null)) {
            rows += text.rowIds(scopedId)
            clear()
            if (starts.isNotEmpty()) text.begin(scopedId, starts.keys)
        }
        for (line in lines) {
            if (!line.optNonNullString("type").equals("item.completed", ignoreCase = true)) continue
            val item = line.optJSONObject("item") ?: continue
            val itemId = item.optNonNullString("id").trim().ifEmpty { null } ?: continue
            val runId = line.optNonNullString("runId").trim().ifEmpty { item.optNonNullString("runId").trim() }.ifEmpty { null }
            // A later turn can use the id again. The end of the older item says nothing about it.
            if (runId != null && open != null && runId != open.runId) continue
            text.finish(scopedId, itemId, runId)?.let(rows::add)
        }
        if (hasAnswer) {
            // Text that names no item ends with any answer.
            text.finish(scopedId, "", null)
            if (text.rowIds(scopedId).isEmpty()) shownFlows[scopedId]?.value = ""
        }
        return rows
    }
}
