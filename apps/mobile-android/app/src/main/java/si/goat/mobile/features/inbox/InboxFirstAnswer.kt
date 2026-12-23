package si.goat.mobile.features.inbox

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.features.threads.resolveLiveThreadRuntime

/** An older computer may never send its requests. Then the Inbox reads as empty after this long. */
private const val MAX_WAIT_MS = 20_000L

/**
 * True until a computer sent its requests for the first time. Until then an empty Inbox means that nobody answered yet,
 * and it must not read as "Nothing needs you".
 */
@Composable
internal fun rememberInboxAwaitsFirstAnswer(client: GoatCoreClient, connection: CoreConnectionState): Boolean {
    val frames = remember(client) { resolveLiveThreadRuntime(client)?.frames } ?: return false
    val canAnswer = connection is CoreConnectionState.Connected || connection is CoreConnectionState.Connecting ||
        connection is CoreConnectionState.Reconnecting
    var waits by remember(frames) { mutableStateOf(!frames.hasAuthoritativeInbox()) }
    LaunchedEffect(frames, canAnswer) {
        if (!waits || !canAnswer) return@LaunchedEffect
        val answered = CompletableDeferred<Unit>()
        val stop = HostLiveFeatureFrameBus.register { _, frame -> if (frame.optString("type") == "inbox") answered.complete(Unit) }
        try {
            // It can have arrived just before the listener did.
            if (!frames.hasAuthoritativeInbox()) withTimeoutOrNull(MAX_WAIT_MS) { answered.await() }
            waits = false
        } finally {
            stop()
        }
    }
    return waits && canAnswer
}
