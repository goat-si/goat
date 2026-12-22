package si.goat.mobile.features.threads.detail

import android.content.ContentResolver
import kotlin.coroutines.AbstractCoroutineContextElement
import kotlin.coroutines.CoroutineContext
import si.goat.mobile.features.threads.ComposerAttachment

/**
 * Travels with one send into the core client. Once the durable outbox holds the message, the draft is no longer the only
 * copy: a restart must not bring it back, or the person sends it twice.
 */
internal class ThreadDraftHandOver(
    private val store: ThreadDraftStore,
    private val threadId: String,
    private val reservation: ThreadSendReservation,
) : AbstractCoroutineContextElement(Key) {
    @Volatile
    var isAccepted: Boolean = false
        private set

    fun onOutboxAccepted() {
        isAccepted = true
        store.markHandedOver(threadId, reservation)
    }

    companion object Key : CoroutineContext.Key<ThreadDraftHandOver>
}

/** Android withdraws the permission to read this address with the process, so a saved draft cannot use it. */
internal val ComposerAttachment.hasTemporaryAddress: Boolean
    get() = uriString?.startsWith("${ContentResolver.SCHEME_CONTENT}://", ignoreCase = true) == true
