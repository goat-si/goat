package si.goat.mobile.features.threads.detail

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.OutboxMessageItem

private val UNCONFIRMED_DELIVERY = Regex("before (delivery )?ack|after max delivery attempts exhausted", RegexOption.IGNORE_CASE)

/** Nobody knows whether the message arrived. These are all the reasons `outbox_delivery/dispatch.rs` and `snapshot.rs` write for that. */
internal fun isDeliveryUnconfirmed(item: OutboxMessageItem): Boolean = isDeliveryUnconfirmed(item.errorReason)

/** [error] is the outbox's text for a send that got no answer. The core does not send such a message again by itself. */
internal fun isDeliveryUnconfirmed(error: String?): Boolean = error?.let(UNCONFIRMED_DELIVERY::containsMatchIn) == true

/** Request ids of the inputs hosts accepted. A message whose id is here arrived, whatever happened to the answer. */
internal object AcceptedRequestIds {
    private const val LIMIT = 2_000

    private val inputs = boundedMap<Unit>(LIMIT)

    /** The id the computer gave a message, to the request that sent it. */
    private val requests = boundedMap<String>(LIMIT)

    fun record(line: JSONObject) {
        if (line.optString("type") != "input.accepted" || line.isNull("clientRequestId")) return
        val request = line.optString("clientRequestId", "").trim()
        if (request.isEmpty()) return
        val input = listOf("inputId", "id").map { line.optString(it, "").trim() }.filter(String::isNotEmpty)
        synchronized(this) {
            inputs[request] = Unit
            input.forEach { requests[it] = request }
        }
    }

    fun contains(id: String?): Boolean = id != null && synchronized(this) { id in inputs }

    /** The request that sent message [messageId], or null when the log did not name one. */
    fun requestOf(messageId: String): String? = synchronized(this) { requests[messageId] }
}

/** Request ids of the messages this phone sent since the app started. */
internal object SentRequests {
    private val ids = boundedMap<Unit>(500)

    fun note(id: String) = synchronized(this) { ids[id] = Unit }

    fun contains(id: String?): Boolean = id != null && synchronized(this) { id in ids }
}

private fun <V> boundedMap(limit: Int): MutableMap<String, V> = object : LinkedHashMap<String, V>() {
    override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, V>?) = size > limit
}

enum class ThreadPendingNotice { CHECKING, NOT_FOUND, CHECK_FAILED, ARRIVED }

/** "Check" under a message nobody confirmed, and what it found. */
class ThreadPendingMessageActions(
    private val coreClient: GoatCoreClient,
    private val threadKey: String,
    private val scope: CoroutineScope,
    private val refresh: suspend () -> CoreActionResult = { ThreadRefresher(coreClient, threadKey).refresh() },
) {
    private val _checks = MutableStateFlow<Map<String, ThreadPendingNotice>>(emptyMap())
    val checks: StateFlow<Map<String, ThreadPendingNotice>> = _checks.asStateFlow()
    private val running = ConcurrentHashMap.newKeySet<String>()

    /** Loads the thread again and looks for the message. One that arrived leaves the list of waiting messages. */
    fun check(item: OutboxMessageItem) {
        if (!running.add(item.id)) return
        _checks.update { it + (item.id to ThreadPendingNotice.CHECKING) }
        scope.launch {
            try {
                val refreshed = refresh() == CoreActionResult.Accepted
                val notice = when {
                    AcceptedRequestIds.contains(item.clientRequestId) -> {
                        coreClient.cancelOutboxItem(threadKey, item.id)
                        ThreadPendingNotice.ARRIVED
                    }
                    refreshed -> ThreadPendingNotice.NOT_FOUND
                    else -> ThreadPendingNotice.CHECK_FAILED
                }
                _checks.update { it + (item.id to notice) }
            } finally {
                running.remove(item.id)
                _checks.update { notes -> if (notes[item.id] == ThreadPendingNotice.CHECKING) notes - item.id else notes }
            }
        }
    }
}
