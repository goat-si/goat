package si.goat.mobile.ui.features.inbox

import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.InboxBucket
import si.goat.mobile.core.InboxItem
import si.goat.mobile.core.InboxItemKind

/**
 * Biometric verification outcome for protected Inbox approvals (mirror of iOS
 * `BiometricAuthorizationOutcome` and M4-C `M4CBiometricOutcome`).
 */
sealed interface InboxBiometricOutcome {
    data object Authorized : InboxBiometricOutcome
    data object Cancelled : InboxBiometricOutcome
    data class Denied(val detail: String) : InboxBiometricOutcome
    data class Unavailable(val detail: String) : InboxBiometricOutcome
}

/**
 * Security gate invoked before dispatching protected Inbox approvals.
 */
fun interface InboxBiometricAuthorizer {
    suspend fun authorizeApproval(reason: String): InboxBiometricOutcome
}

/**
 * Fail-closed default authorizer: refuses protected approvals unless a real device BiometricPrompt
 * authorizer (or explicit test stub) is supplied.
 */
class FailClosedInboxBiometricAuthorizer(
    private val reason: String = "Biometric authentication is required to approve protected requests.",
) : InboxBiometricAuthorizer {
    override suspend fun authorizeApproval(reason: String): InboxBiometricOutcome =
        InboxBiometricOutcome.Unavailable(this.reason)
}

/**
 * Returns true when approving this inbox item requires verified biometric authorization and live
 * snapshot revalidation before dispatch.
 */
fun InboxItem.requiresBiometricProtection(): Boolean =
    requiresAction && (kind == InboxItemKind.APPROVAL || !commandPreview.isNullOrBlank())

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
    val inFlightItemIds: Set<String> = emptySet(),
    val isMarkingAllRead: Boolean = false,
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
