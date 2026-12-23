package si.goat.mobile.features.secrets

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.features.threads.detail.ThreadPendingSecretRequest

/** Why the request behind an open sheet cannot be answered right now. */
enum class SecretRequestGone { CONNECTION_LOST, CLOSED }

data class HeldSecretRequest(val request: ThreadPendingSecretRequest?, val gone: SecretRequestGone? = null)

/** Far below any stored position, so the thread goes to its first request. */
private const val TO_FIRST = -1_000_000
private const val SELECT_WAIT_MS = 1_000L

internal data class ShownSecretRequest(val index: Int, val key: SecretRequestKey?)

private fun ThreadPendingSecretRequest.key() = SecretRequestKey.of(environmentId, threadId, requestId)

/**
 * The request the slot shows. The thread picks it by position, so a new request or a lost connection would take the sheet away while
 * someone is typing. While its sheet is open, the same request stays, and [select] moves the thread's own choice back to it.
 */
@Composable
internal fun rememberHeldSecretRequest(
    current: ThreadPendingSecretRequest?,
    index: Int,
    count: Int,
    isOffline: Boolean,
    select: (offset: Int) -> Unit,
): HeldSecretRequest {
    val store = LocalPendingSecretsStore.current
    val openKey = store.openSheet
    val memory = remember { arrayOfNulls<ThreadPendingSecretRequest>(1) }
    val currentKey = current?.key()
    val shown by rememberUpdatedState(ShownSecretRequest(index, currentKey))
    val lostConnection = remember(openKey) { booleanArrayOf(false) }
    val kept = memory[0]?.takeIf { openKey != null && it.key() == openKey && currentKey != openKey }
    SideEffect { if (kept == null) memory[0] = current }

    LaunchedEffect(kept?.requestId, count, isOffline) {
        if (kept == null) return@LaunchedEffect
        if (isOffline) lostConnection[0] = true
        val wasSending = store.draft(kept.key(), kept.kind).busy
        if (count > 1) returnToRequest(kept.key(), count, snapshotFlow { shown }, select)
        // An answer was on its way and the request is gone while connected: nothing is left to do here. After a lost connection the
        // list can still be on its way, so the sheet stays and says what is known.
        if (shown.key != openKey && wasSending && !lostConnection[0]) store.openSheet = null
    }
    if (kept == null) return HeldSecretRequest(current)
    return HeldSecretRequest(kept, if (isOffline) SecretRequestGone.CONNECTION_LOST else SecretRequestGone.CLOSED)
}

/** Walks through the open requests from the first one until [wanted] is selected, or once to the end. */
internal suspend fun returnToRequest(wanted: SecretRequestKey, count: Int, shown: Flow<ShownSecretRequest>, select: (offset: Int) -> Unit) {
    for (position in 0 until count) {
        select(if (position == 0) TO_FIRST else 1)
        // The thread shows a selection some time later. Without waiting for it, a slow phone would walk past the request.
        val now = withTimeoutOrNull(SELECT_WAIT_MS) { shown.first { it.index == position } } ?: return
        if (now.key == wanted) return
    }
}
