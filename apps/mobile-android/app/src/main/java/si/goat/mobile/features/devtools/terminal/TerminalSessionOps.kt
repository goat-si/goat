package si.goat.mobile.features.devtools.terminal

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot

/** One step in the order the person asked for it. Reconnecting can give a terminal a new id, which waiting steps follow. */
internal sealed interface SessionOp {
    val sessionId: String
    val clientEpoch: Long
    fun movedTo(id: String): SessionOp

    data class SendInput(
        override val sessionId: String,
        override val clientEpoch: Long,
        val payload: String,
        val restoreDraftOnFailure: String? = null,
        /** Answers a question of the running program. Of no use later, so it is never kept. */
        val isReply: Boolean = false,
    ) : SessionOp {
        override fun movedTo(id: String) = copy(sessionId = id)
    }

    data class ClearScrollback(override val sessionId: String, override val clientEpoch: Long) : SessionOp {
        override fun movedTo(id: String) = copy(sessionId = id)
    }

    data class Reconnect(override val sessionId: String, override val clientEpoch: Long) : SessionOp {
        override fun movedTo(id: String) = copy(sessionId = id)
    }

    data class Restart(override val sessionId: String, override val clientEpoch: Long) : SessionOp {
        override fun movedTo(id: String) = copy(sessionId = id)
    }
}

/** Turns what [block] throws into a failure to show. Only the end of the screen itself still cancels. */
internal suspend fun <T> runTerminalOp(screenIsActive: () -> Boolean, block: suspend () -> CoreValueResult<T>): CoreValueResult<T> =
    try {
        block()
    } catch (cancel: CancellationException) {
        if (!screenIsActive()) throw cancel
        CoreValueResult.Failure(cancel.message ?: "Terminal operation cancelled.")
    } catch (ex: Exception) {
        CoreValueResult.Failure(ex.message ?: "Terminal operation failed.")
    }

/** The client keeps no subscription it could not send, so this sends it again until one goes out or the host answers. */
internal suspend fun subscribeWhenConnected(output: TerminalRawOutput, subscribe: suspend () -> Boolean) {
    val attachments = output.attachment.value.count
    do delay(SUBSCRIBE_RETRY_MS) while (output.attachment.value.count == attachments && !subscribe())
}

private const val SUBSCRIBE_RETRY_MS = 1_000L

/** The store's copy of [item]. The store does not know worktrees, so that path is carried over. */
internal fun RustTerminalStoreAdapter.upsertPreservingWorktree(item: TerminalSessionItem): TerminalSessionItem =
    upsertItem(item).let { clamped ->
        if (clamped.worktreePath == null && item.worktreePath != null) clamped.copy(worktreePath = item.worktreePath) else clamped
    }

/** Makes the store hold exactly the sessions of [snap], and returns them as the store has them. */
internal fun RustTerminalStoreAdapter.replaceAll(snap: TerminalSnapshot, activeId: String?): TerminalSnapshot {
    clear()
    val sessions = snap.sessions.map(::upsertPreservingWorktree)
    val active = activeId?.takeIf { id -> sessions.any { it.sessionId == id } } ?: sessions.firstOrNull()?.sessionId
    setActiveSession(active)
    return snap.copy(activeSessionId = active, sessions = sessions)
}
