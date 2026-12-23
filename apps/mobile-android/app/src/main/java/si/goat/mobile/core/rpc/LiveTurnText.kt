package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow

/**
 * What the agents write right now, for each thread and item. A thread can write several items at once, so the end of one must not
 * touch the others. The words of the answer that is written last go to [shownFlows], which the feed and Bot Chat draw from.
 */
internal class LiveTurnText(private val shownFlows: ConcurrentHashMap<String, MutableStateFlow<String>>) {
    /** [rowId] is the item's id, unless an item of an older run has that id already. */
    class Entry(val rowId: String, val isAnswer: Boolean, val text: String)

    private class Turn {
        val live = LinkedHashMap<String, Entry>()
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
    fun entry(scopedId: String, itemId: String): Entry? = turns[scopedId]?.live?.get(itemId)

    /** Row id to words of every answer that is written now. */
    @Synchronized
    fun answersByRow(scopedId: String): Map<String, String> =
        turns[scopedId]?.live?.values?.filter { it.isAnswer }?.associate { it.rowId to it.text }.orEmpty()

    /** The rows that show unfinished text. */
    @Synchronized
    fun rowIds(scopedId: String): Set<String> = turns[scopedId]?.live?.values?.mapTo(HashSet()) { it.rowId }.orEmpty()

    /**
     * Adds [step] and returns the item's entry. With [isAnswer] its words are the ones shown. The answer that was shown before keeps
     * its words in its own row, see [heldAnswers].
     */
    @Synchronized
    fun write(scopedId: String, itemId: String, isAnswer: Boolean, step: TextAppendStep, rowId: () -> String): Entry? {
        val turn = turns.getOrPut(scopedId) { Turn() }
        val held = turn.live[itemId]
        val text = when (step) {
            is TextAppendStep.Add -> held?.text.orEmpty() + step.text
            is TextAppendStep.Replace -> step.text
            is TextAppendStep.Gap -> return held
        }
        val entry = Entry(held?.rowId ?: rowId(), isAnswer, text)
        turn.live[itemId] = entry
        if (isAnswer) {
            turn.shownItem = itemId
            publish(scopedId, text)
        }
        return entry
    }

    /** Row id to words of the answers that are written, but not shown because a later one is. */
    @Synchronized
    fun heldAnswers(scopedId: String): Map<String, String> = turns[scopedId]?.let { turn ->
        turn.live.filter { (id, entry) -> entry.isAnswer && id != turn.shownItem }.values.associate { it.rowId to it.text }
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
        publish(scopedId, next?.value?.text.orEmpty())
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
