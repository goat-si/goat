package si.goat.mobile.features.threads

import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult

/** What "Open side chat" and a bare /side open: the side chat the thread has, else a new one. A question starts a new one. */
internal suspend fun ThreadExtendedActionsClient.openSideChat(threadKey: String, prompt: String?): Pair<CoreActionResult, String?> {
    if (prompt.isNullOrBlank()) when (val found = resumableSideChat(threadKey)) {
        is CoreValueResult.Failure -> return found.asActionResult() to null
        is CoreValueResult.Success -> found.value?.let { return CoreActionResult.Accepted to it }
    }
    return createSideChat(threadKey, prompt)
}

internal fun CoreValueResult.Failure.asActionResult(): CoreActionResult =
    if (isUnavailable) CoreActionResult.Unavailable(message) else CoreActionResult.Rejected(message, reason = errorCode)
