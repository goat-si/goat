package si.goat.mobile.features.devtools

import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import org.json.JSONObject

/** The host ended a subscription. It names only the subscription, not what it was for. */
internal data class HostSubscriptionError(val subId: String, val code: String, val message: String)

/** The subscription errors of every connected host, in order. */
internal class HostSubscriptionErrors {
    private val received = MutableSharedFlow<HostSubscriptionError>(extraBufferCapacity = 64, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val all: SharedFlow<HostSubscriptionError> = received.asSharedFlow()

    fun accept(frame: JSONObject) {
        val subId = frame.optString("subId").ifBlank { return }
        received.tryEmit(HostSubscriptionError(subId, frame.optString("code"), frame.optString("message")))
    }
}
