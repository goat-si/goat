package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import org.json.JSONObject

/** `ThreadCard.workspace.preparation` while the computer makes the thread's worktree. */
internal data class ThreadWorktreePreparation(val branch: String?, val baseRef: String?, val sinceMs: Long)

/**
 * The threads whose worktree is being made. The host only says so on the card (goat2-host-core worktree/wiring.rs). It
 * sends no run and no steps for it.
 */
internal object ThreadWorktreePreparations {
    private val byThread = MutableStateFlow<Map<String, ThreadWorktreePreparation>>(emptyMap())

    fun observe(threadKey: String): Flow<ThreadWorktreePreparation?> = byThread.map { it[threadKey] }.distinctUntilChanged()

    fun of(threadKey: String): ThreadWorktreePreparation? = byThread.value[threadKey]

    fun recordCard(threadKey: String, card: JSONObject, nowMs: Long = System.currentTimeMillis()) {
        val workspace = card.optJSONObject("workspace")
        val isPreparing = workspace?.text("preparation")?.lowercase() == "preparing"
        if (!isPreparing && threadKey !in byThread.value) return
        byThread.update { known ->
            if (!isPreparing) known - threadKey
            else known + (threadKey to ThreadWorktreePreparation(
                workspace?.text("branch"), workspace?.text("baseRef"), known[threadKey]?.sinceMs ?: nowMs,
            ))
        }
    }

    /** The setup card of a worktree in the making. Its steps stay open: which one runs is not known. */
    fun snapshot(rawThreadId: String, preparation: ThreadWorktreePreparation) = WorktreeSetupSnapshot(
        threadId = rawThreadId, phase = WorktreeSetupPhase.RUNNING, startedAtMs = preparation.sinceMs, endedAtMs = null,
        branch = preparation.branch, baseRef = preparation.baseRef, worktreePath = null, setupScript = null,
        stages = PREPARING_STAGES, error = null, sequence = 0,
    )

    internal fun clearForTests() { byThread.value = emptyMap() }

    private fun JSONObject.text(key: String): String? = if (isNull(key)) null else optString(key, "").trim().ifEmpty { null }
}
