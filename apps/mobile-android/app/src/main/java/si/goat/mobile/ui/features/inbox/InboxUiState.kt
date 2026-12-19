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

data class InboxEmptyPresentation(
    val headline: String,
    val detail: String,
    val isLoading: Boolean = false,
    val isError: Boolean = false,
    val showRetry: Boolean = false,
    val showPairing: Boolean = false,
    val retryIsPrimary: Boolean = false,
)

data class InboxConnectionBanner(
    val message: String,
    val isDanger: Boolean,
    val isWarning: Boolean,
    val actionLabel: String = "Retry",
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

/**
 * Surfaces an inline cached-data warning + `"Retry"` action whenever the Inbox has cached items
 * but the underlying host connection is in `Error`, `AuthExpired`, `Disconnected`, or
 * `Reconnecting` state (C-Gate R1 P1).
 */
internal fun resolveInboxConnectionBanner(
    connectionState: CoreConnectionState,
): InboxConnectionBanner? = when (connectionState) {
    is CoreConnectionState.Error -> InboxConnectionBanner(
        message = "Connection error · showing cached inbox. ${connectionState.message}",
        isDanger = true,
        isWarning = false,
    )
    is CoreConnectionState.AuthExpired -> InboxConnectionBanner(
        message = "Session expired on ${connectionState.environmentName} · ${connectionState.message}",
        isDanger = true,
        isWarning = false,
    )
    CoreConnectionState.Disconnected -> InboxConnectionBanner(
        message = "Host disconnected · showing cached inbox.",
        isDanger = false,
        isWarning = true,
    )
    is CoreConnectionState.Reconnecting -> InboxConnectionBanner(
        message = "Reconnecting to ${connectionState.targetLabel} (attempt ${connectionState.attempt})...",
        isDanger = false,
        isWarning = true,
    )
    is CoreConnectionState.Connected,
    is CoreConnectionState.Connecting,
    is CoreConnectionState.Unbound,
    -> null
}

/**
 * Pure presentation mapping for the empty/error Inbox state (Audit-N1 P0-6).
 * Always surfaces `Error` / `AuthExpired` (even if `isLoading == true`) and never swallows error
 * or disconnected states as `"All caught up"`.
 */
internal fun resolveInboxEmptyPresentation(
    connectionState: CoreConnectionState,
    isLoading: Boolean,
): InboxEmptyPresentation = when (connectionState) {
    is CoreConnectionState.Error -> InboxEmptyPresentation(
        headline = "Could not load inbox",
        detail = connectionState.message,
        isLoading = isLoading,
        isError = true,
        showRetry = true,
        showPairing = true,
        retryIsPrimary = true,
    )
    is CoreConnectionState.AuthExpired -> InboxEmptyPresentation(
        headline = "Session expired on ${connectionState.environmentName}",
        detail = connectionState.message,
        isLoading = isLoading,
        isError = true,
        showRetry = true,
        showPairing = true,
        retryIsPrimary = false,
    )
    is CoreConnectionState.Unbound -> if (isLoading) {
        InboxEmptyPresentation(
            headline = "Loading inbox",
            detail = "Checking approvals, questions, and running threads.",
            isLoading = true,
        )
    } else {
        InboxEmptyPresentation(
            headline = "Inbox awaiting connection",
            detail = connectionState.reason,
            showPairing = true,
        )
    }
    CoreConnectionState.Disconnected -> InboxEmptyPresentation(
        headline = "Host disconnected",
        detail = "Reconnect or pair a host to check pending approvals, questions, and handoffs.",
        isLoading = isLoading,
        showRetry = true,
        showPairing = true,
        retryIsPrimary = false,
    )
    is CoreConnectionState.Connecting -> InboxEmptyPresentation(
        headline = "Connecting to ${connectionState.targetLabel}",
        detail = "Checking approvals, questions, and running threads.",
        isLoading = true,
    )
    is CoreConnectionState.Reconnecting -> InboxEmptyPresentation(
        headline = "Reconnecting to ${connectionState.targetLabel}",
        detail = "Restoring connection to check pending approvals and questions.",
        isLoading = true,
        showRetry = true,
        retryIsPrimary = true,
    )
    is CoreConnectionState.Connected -> if (isLoading) {
        InboxEmptyPresentation(
            headline = "Loading inbox",
            detail = "Checking approvals, questions, and running threads.",
            isLoading = true,
        )
    } else {
        InboxEmptyPresentation(
            headline = "All caught up",
            detail = "Approvals, questions, failures, and completed handoffs appear here by priority.",
        )
    }
}
