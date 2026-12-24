package si.goat.mobile.features.threads

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject

/** `ThreadCard.runStop`: someone asked this run to stop, on this phone or on another device. */
data class ThreadRunStopRequest(val runId: String, val unresponsive: Boolean)

/** The turn control fields of a thread's card (`crates/goat2-contracts/src/card.rs:336-344,567-582`). */
data class ThreadCardState(
    val followUpMode: String? = null,
    val runStop: ThreadRunStopRequest? = null,
    /** Whether the computer can put a queued message into the turn that runs now. Null when it did not say. */
    val canPromoteToSteer: Boolean? = null,
) {
    /** Bot threads queue a message sent during a turn instead of steering with it. */
    val queuesFollowUps: Boolean get() = followUpMode == "followup" || followUpMode == "collect"
}

internal object ThreadCardStateStore {
    /** One of these is on every card the computer serves (is_full_served_card in goat2-client-core). */
    private val WHOLE_CARD_FIELDS = listOf("id", "status", "cardSeq", "appliedSeq", "engine", "kind")
    private val states = ConcurrentHashMap<String, MutableStateFlow<ThreadCardState>>()

    private fun flowFor(scopedThreadId: String) = states.computeIfAbsent(scopedThreadId) { MutableStateFlow(ThreadCardState()) }

    fun observe(scopedThreadId: String): StateFlow<ThreadCardState> = flowFor(scopedThreadId).asStateFlow()

    /** [isSaved]: the card of a checkpoint. The computer stores it without the fields that are only true for a moment. */
    fun recordCard(scopedThreadId: String, card: JSONObject, isSaved: Boolean = false) {
        val stop = card.optJSONObject("runStop")?.let { obj ->
            obj.text("runId")?.let { ThreadRunStopRequest(it, unresponsive = obj.text("unresponsiveAt") != null) }
        }
        val canPromote = card.opt("canPromoteToSteer") as? Boolean
        flowFor(scopedThreadId).update {
            // Like turn_signals.rs in goat2-client-core: a whole card without the field takes the answer back, a saved or partial one does not say.
            val keepsAnswer = canPromote == null && (isSaved || (WHOLE_CARD_FIELDS.none(card::has) && !card.has("canPromoteToSteer")))
            it.copy(
                followUpMode = card.text("followUpMode")?.lowercase() ?: it.followUpMode, runStop = stop,
                canPromoteToSteer = if (keepsAnswer) it.canPromoteToSteer else canPromote,
            )
        }
    }

    fun recordLine(scopedThreadId: String, line: JSONObject) {
        when (line.text("type")) {
            "thread.changed" -> line.text("followUpMode")?.let { mode -> flowFor(scopedThreadId).update { it.copy(followUpMode = mode.lowercase()) } }
            "run.finished", "run.started" -> states[scopedThreadId]?.update { state ->
                val finished = line.text("runId")
                val isEnd = line.text("type") == "run.finished"
                val next = if (isEnd) state.copy(canPromoteToSteer = null) else state
                if (next.runStop == null || isEnd != (finished == next.runStop.runId)) next else next.copy(runStop = null)
            }
        }
    }

    /** Observers keep their flow; the thread they watch is only cleared. */
    fun remove(scopedThreadId: String) {
        states[scopedThreadId]?.value = ThreadCardState()
    }

    private fun JSONObject.text(key: String): String? =
        if (isNull(key)) null else optString(key, "").trim().ifEmpty { null }
}
