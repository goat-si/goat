package si.goat.mobile.features.inbox

import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.models.InboxItemKind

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

enum class InboxViewMode(val label: String) {
    GROUPED("Grouped"),
    FOCUS("Focus"),
}

enum class InboxKindFilter(val label: String) {
    ALL("All"),
    APPROVALS("Approvals"),
    QUESTIONS("Questions"),
    DECISIONS("Decisions"),
    SNOOZED("Snoozed"),
}

data class InboxMachineGroup(
    val environmentName: String,
    val items: List<InboxItem>,
)

data class InboxBucketSection(
    val bucket: InboxBucket,
    val items: List<InboxItem>,
)

data class InboxUiState(
    val connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
    val isLoading: Boolean = false,
    val viewMode: InboxViewMode = InboxViewMode.GROUPED,
    val kindFilter: InboxKindFilter = InboxKindFilter.ALL,
    val selectedMachine: String? = null,
    val selectedBucketFilter: InboxBucket? = null,
    val hosts: List<HostConnectionSummary> = emptyList(),
    val allItems: List<InboxItem> = emptyList(),
    val waitingItems: List<InboxItem> = emptyList(),
    val machineGroups: List<InboxMachineGroup> = emptyList(),
    val sections: List<InboxBucketSection> = emptyList(),
    val expandedItemId: String? = null,
    val focusIndex: Int = 0,
    val needsYouCount: Int = 0,
    val approvalCount: Int = 0,
    val questionCount: Int = 0,
    val decisionCount: Int = 0,
    val runningCount: Int = 0,
    val unreadDoneCount: Int = 0,
    val snoozedCount: Int = 0,
    val threadTitlesById: Map<String, String> = emptyMap(),
    val inFlightItemIds: Set<String> = emptySet(),
    val isMarkingAllRead: Boolean = false,
    val draftAnswers: Map<String, String> = emptyMap(),
    val selectedOptions: Map<String, String> = emptyMap(),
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

    fun countForKindFilter(filter: InboxKindFilter): Int = when (filter) {
        InboxKindFilter.ALL -> needsYouCount
        InboxKindFilter.APPROVALS -> approvalCount
        InboxKindFilter.QUESTIONS -> questionCount
        InboxKindFilter.DECISIONS -> decisionCount
        InboxKindFilter.SNOOZED -> snoozedCount
    }
}

internal val INBOX_BUCKET_ORDER: List<InboxBucket> = listOf(
    InboxBucket.NEEDS_YOU,
    InboxBucket.RUNNING,
    InboxBucket.UNREAD_DONE,
    InboxBucket.SNOOZED,
)

internal fun inboxItemKindDisplayLabel(kind: InboxItemKind): String = when (kind) {
    InboxItemKind.APPROVAL -> "Approval"
    InboxItemKind.QUESTION -> "Question"
    InboxItemKind.DECISION -> "Decision"
    InboxItemKind.FAILURE -> "Failed"
    InboxItemKind.RUN_ACTIVE -> "Running"
    InboxItemKind.RUN_DONE -> "Update"
    InboxItemKind.MENTION -> "Update"
}

internal fun filterInboxWaitingItems(
    items: List<InboxItem>,
    kindFilter: InboxKindFilter,
    selectedMachine: String?,
): List<InboxItem> {
    val machineFiltered = if (selectedMachine == null) {
        items
    } else {
        items.filter { it.environmentName == selectedMachine }
    }
    return when (kindFilter) {
        InboxKindFilter.ALL -> machineFiltered.filter { it.bucket == InboxBucket.NEEDS_YOU }
        InboxKindFilter.APPROVALS -> machineFiltered.filter {
            it.bucket == InboxBucket.NEEDS_YOU && it.kind == InboxItemKind.APPROVAL
        }
        InboxKindFilter.QUESTIONS -> machineFiltered.filter {
            it.bucket == InboxBucket.NEEDS_YOU && it.kind == InboxItemKind.QUESTION
        }
        InboxKindFilter.DECISIONS -> machineFiltered.filter {
            it.bucket == InboxBucket.NEEDS_YOU && it.kind == InboxItemKind.DECISION
        }
        InboxKindFilter.SNOOZED -> machineFiltered.filter { it.bucket == InboxBucket.SNOOZED }
    }
}

internal fun groupInboxItemsByMachine(items: List<InboxItem>): List<InboxMachineGroup> =
    items
        .groupBy { it.environmentName.ifBlank { "Paired host" } }
        .entries
        .map { (env, groupItems) -> InboxMachineGroup(environmentName = env, items = groupItems) }

/**
 * Resolves the active Focus mode item and its 1-based position within [items].
 */
internal fun resolveFocusInboxItem(
    items: List<InboxItem>,
    focusIndex: Int,
): Pair<InboxItem, Int>? {
    if (items.isEmpty()) return null
    val safeIdx = ((focusIndex % items.size) + items.size) % items.size
    return items[safeIdx] to (safeIdx + 1)
}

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
