package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow

/**
 * What the agents write right now, for each thread and item. A thread can write several items at once, so the end of one must not
 * touch the others. The words of the answer that is written last go to [shownFlows], which the feed and Bot Chat draw from.
 */
internal class LiveTurnText(private val shownFlows: ConcurrentHashMap<String, MutableStateFlow<String>>) {
    /** [rowId] is the item's id, unless an item of an older run has that id already. */
    class Entry(
        val rowId: String,
        val isAnswer: Boolean,
        val text: String,
        val isNotBlank: Boolean = text.isNotBlank(),
    )

    private class LiveBuffer(
        val rowId: String,
        var isAnswer: Boolean,
        val buffer: StringBuilder = StringBuilder(),
        var cachedText: String? = null,
        var hasNonWhitespace: Boolean = false,
    ) {
        fun append(chunk: String) {
            if (chunk.isEmpty()) return
            buffer.append(chunk)
            cachedText = null
            if (!hasNonWhitespace && chunk.any { !it.isWhitespace() }) hasNonWhitespace = true
        }

        fun replace(text: String) {
            buffer.setLength(0)
            buffer.append(text)
            cachedText = text
            hasNonWhitespace = text.isNotBlank()
        }

        fun snapshotText(): String = cachedText ?: buffer.toString().also { cachedText = it }

        fun toEntry(materializeText: Boolean): Entry = Entry(
            rowId = rowId,
            isAnswer = isAnswer,
            text = if (materializeText) snapshotText() else "",
            isNotBlank = hasNonWhitespace,
        )
    }

    private class Turn {
        val live = LinkedHashMap<String, LiveBuffer>()
        /** Run and item id, because a later run may use the id of an item again. */
        val finished = HashSet<Pair<String?, String>>()
        var shownItem: String? = null
    }

    private val turns = HashMap<String, Turn>()
    /** Threads whose shown words wait for [show] to end, with the words that come then. */
    private val waiting = HashMap<String, String?>()
    private val offsets = TextStreamOffsets()

    /** What a piece adds to the text held. An item without a live text starts at its beginning. */
    fun step(scopedId: String, itemId: String, text: String, offset: Long?, replace: Boolean): TextAppendStep = when {
        itemId.isNotEmpty() -> offsets.step("$scopedId::$itemId", text, offset, replace)
        replace -> TextAppendStep.Replace(text)
        else -> TextAppendStep.Add(text)
    }

    @Synchronized
    fun entry(scopedId: String, itemId: String): Entry? =
        turns[scopedId]?.live?.get(itemId)?.toEntry(materializeText = true)

    /** Row id to words of every answer that is written now. */
    @Synchronized
    fun answersByRow(scopedId: String): Map<String, String> =
        turns[scopedId]?.live?.values?.filter { it.isAnswer }?.associate { it.rowId to it.snapshotText() }.orEmpty()

    /** The rows that show unfinished text. */
    @Synchronized
    fun rowIds(scopedId: String): Set<String> = turns[scopedId]?.live?.values?.mapTo(HashSet()) { it.rowId }.orEmpty()

    /**
     * Adds [step] and returns the item's entry. With [isAnswer] its words are the ones shown. The answer that was shown before keeps
     * its words in its own row, see [heldAnswers]. Uses an incremental [StringBuilder] buffer to avoid O(N^2) copies per chunk.
     */
    @Synchronized
    fun write(scopedId: String, itemId: String, isAnswer: Boolean, step: TextAppendStep, rowId: () -> String): Entry? {
        val turn = turns.getOrPut(scopedId) { Turn() }
        val held = turn.live[itemId]
        if (step is TextAppendStep.Gap) return held?.toEntry(materializeText = isAnswer)
        val live = held ?: LiveBuffer(rowId(), isAnswer).also { turn.live[itemId] = it }
        live.isAnswer = isAnswer
        when (step) {
            is TextAppendStep.Add -> live.append(step.text)
            is TextAppendStep.Replace -> live.replace(step.text)
            is TextAppendStep.Gap -> Unit
        }
        if (isAnswer) {
            turn.shownItem = itemId
            val text = live.snapshotText()
            publish(scopedId, text)
            return Entry(live.rowId, true, text, live.hasNonWhitespace)
        }
        // Reasoning / non-answer chunks coalesce in LiveTurnWriter over 48ms; avoid O(N) toString() per chunk.
        return live.toEntry(materializeText = false)
    }

    /** Row id to words of the answers that are written, but not shown because a later one is. */
    @Synchronized
    fun heldAnswers(scopedId: String): Map<String, String> = turns[scopedId]?.let { turn ->
        val hasOther = turn.live.any { (id, buf) -> buf.isAnswer && id != turn.shownItem }
        if (!hasOther) return@let emptyMap()
        turn.live.filter { (id, buf) -> buf.isAnswer && id != turn.shownItem }.values.associate { it.rowId to it.snapshotText() }
    }.orEmpty()

    /** The log holds the item now. Returns the id of the row that showed it until then. */
    @Synchronized
    fun finish(scopedId: String, itemId: String, runId: String?): String? {
        val turn = turns.getOrPut(scopedId) { Turn() }
        turn.finished += runId to itemId
        offsets.forgetItem("$scopedId::$itemId")
        val gone = turn.live.remove(itemId) ?: return null
        if (turn.shownItem == itemId) show(scopedId, turn)
        return gone.rowId
    }

    @Synchronized
    fun isFinished(scopedId: String, itemId: String, runId: String?): Boolean {
        val finished = turns[scopedId]?.finished ?: return false
        return (runId to itemId) in finished || (null to itemId) in finished || (runId == null && finished.any { it.second == itemId })
    }

    /** Nothing is written any more: the run ended, or another one began. */
    @Synchronized
    fun end(scopedId: String) {
        turns[scopedId]?.let {
            it.live.clear()
            it.shownItem = null
        }
        offsets.forget("$scopedId::")
        publish(scopedId, "")
    }

    /** [end], and the items of earlier runs are forgotten. */
    @Synchronized
    fun begin(scopedId: String, runIds: Set<String>) {
        end(scopedId)
        turns[scopedId]?.finished?.removeAll { it.first !in runIds }
    }

    @Synchronized
    fun forget(scopedId: String) {
        end(scopedId)
        turns.remove(scopedId)
    }

    private fun show(scopedId: String, turn: Turn) {
        val next = turn.live.entries.lastOrNull { it.value.isAnswer }
        turn.shownItem = next?.key
        publish(scopedId, next?.value?.snapshotText().orEmpty())
    }

    /** Clears words that no item holds any more. */
    @Synchronized
    fun clearShown(scopedId: String) = publish(scopedId, "")

    private fun publish(scopedId: String, words: String) {
        if (scopedId in waiting) waiting[scopedId] = words
        else if (words.isEmpty()) shownFlows[scopedId]?.value = "" else shownFlows.getOrPut(scopedId) { MutableStateFlow("") }.value = words
    }

    /**
     * Leaves the words on screen as they are until [change] put the finished answer into its row. Without this the row would show
     * nothing between the two.
     */
    fun <T> keepShownDuring(scopedId: String, change: () -> T): T {
        val isOwner = synchronized(this) { if (scopedId in waiting) false else { waiting[scopedId] = null; true } }
        try {
            return change()
        } finally {
            if (isOwner) synchronized(this) { waiting.remove(scopedId)?.let { publish(scopedId, it) } }
        }
    }
}
