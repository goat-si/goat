package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.detail.withLiveCommandOutput

/**
 * Puts what the agents write right now into the threads that phones show: [text] holds the words, the snapshots hold the rows.
 *
 * Every new snapshot draws the whole feed again. So thoughts and the output of commands reach it at most once every
 * [ROW_WINDOW_MS] for each thread: the first piece at once, what follows when the window ends or when [flush] is called. Without a
 * [scope] nothing waits. Answers do not need this, their words go to a flow of their own.
 */
internal class LiveTurnWriter(
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    shownFlows: ConcurrentHashMap<String, MutableStateFlow<String>>,
    private val clockMs: () -> Long,
    private val scope: CoroutineScope? = null,
) {
    /** What the rows of one thread do not show yet. */
    private class Waiting {
        /** Item ids. Their words are in [text]. */
        val thoughts = LinkedHashSet<String>()
        val outputs = LinkedHashMap<String, Output>()
        var isWindowOpen = false
        /** The thread was closed or started over, so nothing may wait here any more. */
        var isForgotten = false
        val isEmpty get() = thoughts.isEmpty() && outputs.isEmpty()
    }

    private class Output(val replaces: Boolean) {
        val text = StringBuilder()
    }

    val text = LiveTurnText(shownFlows)
    private val waitingByThread = ConcurrentHashMap<String, Waiting>()
    @Volatile var onGap: ((transportEnvId: String, subId: String, itemId: String) -> Unit)? = null

    /** The log holds [items], so nothing is written into them any more. Returns the rows that showed them until now. */
    fun logHolds(scopedId: String, items: List<ThreadFeedItem>): Set<String> {
        flush(scopedId)
        val open = openRunId(scopedId)
        return items.filter { !it.isUnlogged && (open == null || it.runId == null || it.runId == open) }
            .mapNotNullTo(HashSet()) { text.finish(scopedId, ThreadItemIds.source(rawThreadId(scopedId), it.id)?.itemId ?: it.id, it.runId) }
    }

    private fun rawThreadId(scopedId: String): String = HostScopedThreadId.parse(scopedId).threadId

    /** The id of the row that shows [itemId] of the turn that runs. */
    fun rowId(scopedId: String, itemId: String, runId: String? = openRunId(scopedId)): String = ThreadItemIds.rowId(rawThreadId(scopedId), itemId, runId)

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
            val row = rowId(scopedId, itemId, runId)
            val isTaken = runId == null && threadFlows[scopedId]?.value?.items?.any { it.id == row && !it.isUnlogged } == true
            if (isTaken) "$itemId@${runId.orEmpty()}" else row
        } ?: return
        val shownSnapshot = threadFlows[scopedId]?.value
        val existingVisibleRow = isAnswer &&
            step !is TextAppendStep.Replace &&
            shownSnapshot != null &&
            shownSnapshot.isStreaming &&
            shownSnapshot.items.any { it.id == entry.rowId && it.isUnlogged && it.body.isEmpty() } &&
            text.heldAnswers(scopedId).isEmpty()
        val hasRow = itemId.isNotEmpty() &&
            entry.isNotBlank &&
            (existingVisibleRow || !(isAnswer && Beta18NoReplySuppression.isSuppressedStreamingAssistant(entry.text)))
        if (hasRow && !isAnswer) {
            // A new row shows at once, so that rows stay in the order in which they began. So does a piece that says the turn goes on.
            val isUrgent = shownSnapshot != null && (!shownSnapshot.isStreaming || shownSnapshot.items.none { it.id == entry.rowId })
            return pace(scopedId, isUrgent) { it.thoughts += itemId }
        }
        if (existingVisibleRow && hasRow) return
        threadFlows[scopedId]?.update { current ->
            val base = current?.let { it.forLiveItem() ?: it }
            when {
                base == null -> null
                !hasRow -> if (base.isStreaming) base else base.copy(isStreaming = true)
                else -> base.withLiveAnswer(entry.rowId, runId, text.heldAnswers(scopedId), clockMs())
            }
        }
    }

    /** Adds a piece to the output of the command that runs as [itemId]. */
    fun writeOutput(scopedId: String, itemId: String, step: TextAppendStep) {
        when (step) {
            is TextAppendStep.Add -> if (step.text.isNotEmpty()) pace(scopedId) { it.outputs.getOrPut(itemId) { Output(replaces = false) }.text.append(step.text) }
            is TextAppendStep.Replace -> pace(scopedId) { it.outputs[itemId] = Output(replaces = true).apply { text.append(step.text) } }
            is TextAppendStep.Gap -> Unit
        }
    }

    private fun pace(scopedId: String, isUrgent: Boolean = false, add: (Waiting) -> Unit) {
        val waiting = waitingByThread.computeIfAbsent(scopedId) { Waiting() }
        val timer = scope?.takeIf { it.isActive }
        synchronized(waiting) {
            if (waiting.isForgotten) return // Its rows are gone too.
            add(waiting)
            if (isUrgent || timer == null || !waiting.isWindowOpen) draw(scopedId, waiting, isLate = false)
            if (timer == null || waiting.isWindowOpen) return
            waiting.isWindowOpen = true
        }
        timer?.launch {
            do delay(ROW_WINDOW_MS) while (drawWindow(scopedId, waiting))
        }
    }

    /** The end of a window. Another one follows when there was something to draw. */
    private fun drawWindow(scopedId: String, waiting: Waiting): Boolean = synchronized(waiting) {
        waiting.isWindowOpen = !waiting.isEmpty
        if (waiting.isWindowOpen) draw(scopedId, waiting, isLate = true)
        waiting.isWindowOpen
    }

    /** Shows what waits. The caller is about to end an item or a turn, or to read its row. */
    fun flush(scopedId: String) {
        val waiting = waitingByThread[scopedId] ?: return
        synchronized(waiting) { if (!waiting.isEmpty) draw(scopedId, waiting, isLate = true) }
    }

    /** The thread is closed or starts over, and what waits goes with its rows. */
    fun forget(scopedId: String) {
        waitingByThread.remove(scopedId)?.let { synchronized(it) { it.isForgotten = true; it.thoughts.clear(); it.outputs.clear() } }
        text.forget(scopedId)
    }

    /** With [isLate] the pieces waited. The turn can have ended since, and they do not bring it back. */
    private fun draw(scopedId: String, waiting: Waiting, isLate: Boolean) {
        val thoughts = waiting.thoughts.toList()
        val outputs = waiting.outputs.toList()
        waiting.thoughts.clear()
        waiting.outputs.clear()
        threadFlows[scopedId]?.update { current ->
            val shown = thoughts.fold(current) { thread, itemId -> if (isLate && thread?.isStreaming == false) thread else thread?.withThought(scopedId, itemId) }
            outputs.fold(shown) { thread, (itemId, output) -> thread?.withLiveCommandOutput(rowId(scopedId, itemId, thread.runBoundaries.openRun()?.runId), output.text.toString(), output.replaces) }
        }
    }

    /** Read again for every try: a thought that the log holds by now has no words here, and its row stays as it is. */
    private fun ThreadDetailSnapshot.withThought(scopedId: String, itemId: String): ThreadDetailSnapshot {
        val entry = text.entry(scopedId, itemId) ?: return this
        val base = forLiveItem() ?: return this
        return base.withLiveReasoning(entry.rowId, base.runBoundaries.openRun()?.runId, entry.text, clockMs())
    }

    /** Ends the live text of what [lines] finish, and returns the rows that showed it. */
    fun end(
        scopedId: String, lines: List<JSONObject>, starts: Map<String, Long>, finishes: Map<String, Long>, endsAll: Boolean, hasAnswer: Boolean,
        clear: () -> Unit,
    ): Set<String> {
        flush(scopedId)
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
            if (text.rowIds(scopedId).isEmpty()) text.clearShown(scopedId)
        }
        return rows
    }

    companion object {
        /** As often as an answer that is written is read and drawn again. */
        const val ROW_WINDOW_MS = 48L
    }
}
