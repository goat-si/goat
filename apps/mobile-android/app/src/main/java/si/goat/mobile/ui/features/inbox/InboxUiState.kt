package si.goat.mobile.ui.features.inbox

import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.InboxBucket
import si.goat.mobile.core.InboxItem

data class InboxBucketSection(
    val bucket: InboxBucket,
    val items: List<InboxItem>,
)

data class InboxUiState(
    val connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
    val isLoading: Boolean = false,
    val selectedBucketFilter: InboxBucket? = null,
    val allItems: List<InboxItem> = emptyList(),
    val sections: List<InboxBucketSection> = emptyList(),
    val needsYouCount: Int = 0,
    val runningCount: Int = 0,
    val unreadDoneCount: Int = 0,
    val snoozedCount: Int = 0,
    val draftAnswers: Map<String, String> = emptyMap(),
    val feedbackMessage: String? = null,
) {
    val hasUnreadDone: Boolean
        get() = unreadDoneCount > 0

    fun countForBucket(bucket: InboxBucket): Int = when (bucket) {
        InboxBucket.NEEDS_YOU -> needsYouCount
        InboxBucket.RUNNING -> runningCount
        InboxBucket.UNREAD_DONE -> unreadDoneCount
        InboxBucket.SNOOZED -> snoozedCount
    }
}

internal val INBOX_BUCKET_ORDER: List<InboxBucket> = listOf(
    InboxBucket.NEEDS_YOU,
    InboxBucket.RUNNING,
    InboxBucket.UNREAD_DONE,
    InboxBucket.SNOOZED,
)

internal fun buildInboxSections(
    items: List<InboxItem>,
    selectedFilter: InboxBucket?,
): List<InboxBucketSection> {
    val buckets = if (selectedFilter != null) listOf(selectedFilter) else INBOX_BUCKET_ORDER
    return buckets.mapNotNull { bucket ->
        val matching = items.filter { it.bucket == bucket }
        if (matching.isEmpty()) null else InboxBucketSection(bucket = bucket, items = matching)
    }
}
