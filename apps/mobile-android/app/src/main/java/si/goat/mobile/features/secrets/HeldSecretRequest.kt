package si.goat.mobile.features.secrets

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import kotlinx.coroutines.delay
import si.goat.mobile.features.threads.detail.ThreadPendingSecretRequest

/** Why the request behind an open sheet cannot be answered right now. */
enum class SecretRequestGone { CONNECTION_LOST, CLOSED }

data class HeldSecretRequest(val request: ThreadPendingSecretRequest?, val gone: SecretRequestGone? = null)

private const val SELECT_SETTLE_MS = 60L

private fun ThreadPendingSecretRequest.key() = SecretRequestKey.of(environmentId, threadId, requestId)

/**
 * The request the slot shows. The thread picks it by position, so a new request or a lost connection would take the sheet away while
 * someone is typing. While its sheet is open, the same request stays, and [select] moves the thread's own choice back to it.
 */
@Composable
internal fun rememberHeldSecretRequest(
    current: ThreadPendingSecretRequest?,
    count: Int,
    isOffline: Boolean,
    select: (offset: Int) -> Unit,
): HeldSecretRequest {
    val store = LocalPendingSecretsStore.current
    val openKey = store.openSheet
    val memory = remember { arrayOfNulls<ThreadPendingSecretRequest>(1) }
    val currentKey = current?.key()
    val latestKey by rememberUpdatedState(currentKey)
    val kept = memory[0]?.takeIf { openKey != null && it.key() == openKey && currentKey != openKey }
    SideEffect { if (kept == null) memory[0] = current }

    LaunchedEffect(kept?.requestId, count, isOffline) {
        if (kept == null) return@LaunchedEffect
        val wasSending = store.draft(kept.key(), kept.kind).busy
        if (count > 1) returnToRequest(kept.key(), count, { latestKey }, select)
        // An answer was on its way and the request is gone while connected: nothing is left to do here.
        if (latestKey != openKey && !isOffline && wasSending) store.openSheet = null
    }
    if (kept == null) return HeldSecretRequest(current)
    return HeldSecretRequest(kept, if (isOffline) SecretRequestGone.CONNECTION_LOST else SecretRequestGone.CLOSED)
}

/** Walks through the open requests from the first one until [wanted] is selected. */
internal suspend fun returnToRequest(wanted: SecretRequestKey, count: Int, selected: () -> SecretRequestKey?, select: (offset: Int) -> Unit) {
    select(-count)
    repeat(count) {
        delay(SELECT_SETTLE_MS)
        if (selected() == wanted) return
        select(1)
    }
}
