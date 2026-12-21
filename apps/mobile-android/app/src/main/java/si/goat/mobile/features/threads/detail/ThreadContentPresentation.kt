package si.goat.mobile.features.threads.detail

enum class ThreadConnectionPhase { CONNECTED, CONNECTING, RECONNECTING, DISCONNECTED }
enum class ThreadSyncStatus { EMPTY, CACHED, SYNCHRONIZING, READY }
sealed interface ThreadContentPresentation {
    data object Ready : ThreadContentPresentation
    data object Loading : ThreadContentPresentation
    data class Unavailable(val title: String, val detail: String) : ThreadContentPresentation
}

/** RN `apps/mobile/src/features/threads/threadContentPresentation.ts:17-58`. */
fun projectThreadContentPresentation(hasDetail: Boolean, detailError: String?, detailDeleted: Boolean, connectionState: ThreadConnectionPhase): ThreadContentPresentation = when {
    hasDetail -> ThreadContentPresentation.Ready
    detailDeleted -> ThreadContentPresentation.Unavailable("Thread unavailable", "This thread was deleted or is no longer available.")
    detailError != null -> ThreadContentPresentation.Unavailable("Could not load conversation", detailError)
    connectionState != ThreadConnectionPhase.DISCONNECTED -> ThreadContentPresentation.Loading
    else -> ThreadContentPresentation.Unavailable("Messages not cached", "Reconnect this environment to load the conversation.")
}

fun canRetryThreadContentPresentation(presentation: ThreadContentPresentation) =
    presentation is ThreadContentPresentation.Unavailable && presentation.title != "Thread unavailable"

fun threadSyncStatusLabel(status: ThreadSyncStatus, presentation: ThreadContentPresentation): String? {
    if (status == ThreadSyncStatus.READY) return null
    return when (presentation) {
        ThreadContentPresentation.Ready -> "Syncing messages…"
        ThreadContentPresentation.Loading -> "Loading messages…"
        is ThreadContentPresentation.Unavailable -> null
    }
}
