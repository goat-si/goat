package si.goat.mobile.features.devtools.terminal

import kotlinx.coroutines.CancellationException
import si.goat.mobile.features.devtools.CoreValueResult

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
