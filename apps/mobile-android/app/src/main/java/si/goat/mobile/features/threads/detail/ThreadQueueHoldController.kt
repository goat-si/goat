package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.rpc.ThreadQueueSnapshot
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadQueueOperationsClient

/** What the queue strip knows about the host's hold flag. [held] stays null until the host has answered once. */
internal data class ThreadQueueHoldState(
    val held: Boolean? = null,
    val queueRevision: Long? = null,
    val busy: Boolean = false,
)

/**
 * Holds and releases a thread's queue (list_queued, hold_queue), the phone's version of the web queue banner toggle
 * (apps/web/src/composer/ComposerQueuedMessages.tsx).
 *
 * [resolveClient] runs on every call because the live client only exists after the cutover has finished.
 */
internal class ThreadQueueHoldController(
    private val threadKey: String,
    private val resolveClient: () -> ThreadQueueOperationsClient?,
    private val scope: CoroutineScope,
    private val onFeedback: (String) -> Unit,
) {
    private val _state = MutableStateFlow(ThreadQueueHoldState())
    val state: StateFlow<ThreadQueueHoldState> = _state.asStateFlow()

    val isAvailable: Boolean get() = resolveClient() != null

    /** The newest revision either source has seen, so an edit right after a hold does not conflict with itself. */
    fun newestRevision(cardRevision: Long?): Long? =
        listOfNotNull(cardRevision, _state.value.queueRevision).maxOrNull()

    fun refresh() {
        val client = resolveClient() ?: return
        scope.launch { load(client) }
    }

    fun setHeld(held: Boolean) {
        val client = resolveClient() ?: return onFeedback(ThreadQueueHoldCopy.unavailable())
        if (_state.value.busy) return
        _state.update { it.copy(busy = true) }
        scope.launch {
            try {
                val expected = newestRevision(ServerQueueAndHoldStore.queueRevisionFor(threadKey))
                when (val result = client.holdQueue(threadKey, held, expected)) {
                    is CoreValueResult.Success -> apply(result.value)
                    is CoreValueResult.Failure -> {
                        if (isRevisionConflict(result)) load(client)
                        onFeedback(ComposerCopy.formatBlockerError(result.message, result.errorCode))
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                onFeedback(ThreadQueueHoldCopy.failed(held))
            } finally {
                _state.update { it.copy(busy = false) }
            }
        }
    }

    private suspend fun load(client: ThreadQueueOperationsClient) {
        val result = try {
            client.listQueued(threadKey)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            return // A background read: the strip keeps the last state it had.
        }
        if (result is CoreValueResult.Success) apply(result.value)
    }

    /** A slow list_queued answer must not undo a newer hold_queue answer. */
    private fun apply(snapshot: ThreadQueueSnapshot) = _state.update { current ->
        if (snapshot.queueRevision < (current.queueRevision ?: 0L)) {
            current
        } else {
            current.copy(held = snapshot.held, queueRevision = snapshot.queueRevision)
        }
    }

    private fun isRevisionConflict(failure: CoreValueResult.Failure): Boolean {
        val message = failure.message.lowercase()
        return failure.errorCode == "queue_revision_mismatch" ||
            message.contains("queue revision") || message.contains("queue changed")
    }
}

/** Same words as the web banner (composer.queued.* in apps/web/src/i18n/translations). */
internal object ThreadQueueHoldCopy {
    fun held(ko: Boolean = ComposerCopy.isKorean()): String = if (ko) "보류됨" else "Held"
    fun hold(ko: Boolean = ComposerCopy.isKorean()): String = if (ko) "보류" else "Hold"
    fun unavailable(ko: Boolean = ComposerCopy.isKorean()): String =
        if (ko) "대기열을 변경하려면 호스트에 연결하세요." else "Connect to a host to change the queue."

    fun failed(holding: Boolean, ko: Boolean = ComposerCopy.isKorean()): String = when {
        ko && holding -> "대기 중인 메시지를 보류하지 못했습니다."
        ko -> "대기 중인 메시지를 재개하지 못했습니다."
        holding -> "Could not hold queued messages."
        else -> "Could not resume queued messages."
    }
}
