package si.goat.mobile.features.bots.chat

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.launch

/** [connection] is a new number for each connection of the computer that carries the chat, and 0 when it never had one. */
data class GoatBotLink(val isForeground: Boolean = true, val connection: Long = 0L)

/**
 * Loads a chat again by itself. Over a new connection it does so at once, whatever the last load still waits for. After a load
 * that failed it tries again after 0.5, 1, 2, 4 and then every 8 seconds, only while the app is in front and [MAX_ATTEMPTS] times
 * at most. A new connection, coming back to the app and a load the person asked for start over.
 */
internal class GoatBotLoadRetry(
    private val scope: CoroutineScope,
    private val state: () -> GoatBotFullUiState,
    private val isWriting: () -> Boolean,
    private val reload: () -> Unit,
) {
    /** Null for a service that says nothing about its connection. Then nothing is loaded again here. */
    private var link: GoatBotLink? = null
    private var loadedOver: Long? = null
    private var attempts = 0
    private var timer: Job? = null

    fun follow(links: Flow<GoatBotLink>) {
        scope.launch { links.collect(::onLink) }
    }

    /** [isAsked]: somebody wants it now, and it is no retry of this class. */
    fun follow(load: Job, isAsked: Boolean) {
        timer?.cancel()
        if (isAsked) attempts = 0
        loadedOver = link?.connection
        load.invokeOnCompletion { cause -> if (cause == null) ended() }
    }

    private fun ended() {
        timer?.cancel()
        if (!isDegraded()) {
            attempts = 0
            return
        }
        if (link?.isForeground != true || attempts >= MAX_ATTEMPTS) return
        val pauseMs = PAUSES_MS[attempts.coerceAtMost(PAUSES_MS.lastIndex)]
        attempts += 1
        startIn(pauseMs) { isDegraded() }
    }

    private fun onLink(next: GoatBotLink) {
        val before = link
        link = next
        if (!next.isForeground) {
            timer?.cancel()
            return
        }
        val isNew = next.connection > 0L && next.connection != before?.connection
        if (before == null || !(isNew || !before.isForeground)) return
        attempts = 0
        // The chat can have started a load for this connection already.
        startIn(SETTLE_MS) { (next.connection > 0L && loadedOver != null && loadedOver != next.connection) || isDegraded() }
    }

    private fun startIn(pauseMs: Long, isNeeded: () -> Boolean) {
        timer?.cancel()
        timer = scope.launch {
            delay(pauseMs)
            // The answer to a message being sent brings the chat with it.
            while (isWriting()) delay(SETTLE_MS)
            if (isNeeded()) {
                timer = null
                reload()
            }
        }
    }

    private fun isDegraded(): Boolean = state().let { it.loadState is GoatBotLoadState.Failed || it.snapshot?.historyFailed == true }

    private companion object {
        val PAUSES_MS = longArrayOf(500L, 1_000L, 2_000L, 4_000L, 8_000L)
        const val MAX_ATTEMPTS = 20
        const val SETTLE_MS = 150L
    }
}
