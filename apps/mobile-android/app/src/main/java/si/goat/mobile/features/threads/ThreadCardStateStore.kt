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
) {
    /** Bot threads queue a message sent during a turn instead of steering with it. */
    val queuesFollowUps: Boolean get() = followUpMode == "followup" || followUpMode == "collect"
}

internal object ThreadCardStateStore {
    private val states = ConcurrentHashMap<String, MutableStateFlow<ThreadCardState>>()

    private fun flowFor(scopedThreadId: String) = states.computeIfAbsent(scopedThreadId) { MutableStateFlow(ThreadCardState()) }

    fun observe(scopedThreadId: String): StateFlow<ThreadCardState> = flowFor(scopedThreadId).asStateFlow()

    fun recordCard(scopedThreadId: String, card: JSONObject) {
        val stop = card.optJSONObject("runStop")?.let { obj ->
            obj.text("runId")?.let { ThreadRunStopRequest(it, unresponsive = obj.text("unresponsiveAt") != null) }
        }
        flowFor(scopedThreadId).update { it.copy(followUpMode = card.text("followUpMode")?.lowercase() ?: it.followUpMode, runStop = stop) }
    }

    fun recordLine(scopedThreadId: String, line: JSONObject) {
        when (line.text("type")) {
            "thread.changed" -> line.text("followUpMode")?.let { mode -> flowFor(scopedThreadId).update { it.copy(followUpMode = mode.lowercase()) } }
            "run.finished", "run.started" -> states[scopedThreadId]?.update { state ->
                val finished = line.text("runId")
                if (state.runStop == null || (line.text("type") == "run.finished") != (finished == state.runStop.runId)) state
                else state.copy(runStop = null)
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
