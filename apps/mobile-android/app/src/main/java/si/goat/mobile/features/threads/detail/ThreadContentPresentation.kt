package si.goat.mobile.features.threads.detail

enum class ThreadConnectionPhase { CONNECTED, CONNECTING, RECONNECTING, DISCONNECTED }
enum class ThreadSyncStatus { EMPTY, CACHED, SYNCHRONIZING, READY }
sealed interface ThreadContentPresentation {
    data object Ready : ThreadContentPresentation
    data object Loading : ThreadContentPresentation
    data class Unavailable(val title: String, val detail: String) : ThreadContentPresentation
}

private const val UNAVAILABLE_TITLE_EN = "Thread unavailable"
private const val UNAVAILABLE_TITLE_KO = "스레드를 사용할 수 없음"

/** RN `apps/mobile/src/features/threads/threadContentPresentation.ts:17-58` with EN/KO copy. */
fun projectThreadContentPresentation(
    hasDetail: Boolean,
    detailError: String?,
    detailDeleted: Boolean,
    connectionState: ThreadConnectionPhase,
): ThreadContentPresentation {
    val ko = ComposerCopy.isKorean()
    return when {
        hasDetail -> ThreadContentPresentation.Ready
        detailDeleted -> if (ko) {
            ThreadContentPresentation.Unavailable(UNAVAILABLE_TITLE_KO, "이 스레드가 삭제되었거나 더 이상 사용할 수 없습니다.")
        } else {
            ThreadContentPresentation.Unavailable(UNAVAILABLE_TITLE_EN, "This thread was deleted or is no longer available.")
        }
        detailError != null -> if (ko) {
            ThreadContentPresentation.Unavailable("대화를 불러올 수 없음", detailError)
        } else {
            ThreadContentPresentation.Unavailable("Could not load conversation", detailError)
        }
        connectionState != ThreadConnectionPhase.DISCONNECTED -> ThreadContentPresentation.Loading
        ko -> ThreadContentPresentation.Unavailable("오프라인 · 캐시된 메시지 없음", "이 환경에 다시 연결되면 대화를 자동으로 불러옵니다.")
        else -> ThreadContentPresentation.Unavailable("Messages not cached", "Reconnect this environment to load the conversation.")
    }
}

fun canRetryThreadContentPresentation(presentation: ThreadContentPresentation) =
    presentation is ThreadContentPresentation.Unavailable &&
        presentation.title != UNAVAILABLE_TITLE_EN &&
        presentation.title != UNAVAILABLE_TITLE_KO

fun threadSyncStatusLabel(status: ThreadSyncStatus, presentation: ThreadContentPresentation): String? {
    if (status == ThreadSyncStatus.READY) return null
    val ko = ComposerCopy.isKorean()
    return when (presentation) {
        ThreadContentPresentation.Ready -> if (ko) "메시지 동기화 중…" else "Syncing messages…"
        ThreadContentPresentation.Loading -> if (ko) "메시지 불러오는 중…" else "Loading messages…"
        is ThreadContentPresentation.Unavailable -> null
    }
}
