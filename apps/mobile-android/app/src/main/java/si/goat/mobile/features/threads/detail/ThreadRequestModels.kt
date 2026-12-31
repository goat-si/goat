package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretProvider
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

/** Target kind for a pending in-thread human handoff (`crates/goat2-contracts/src/handoff_request.rs`). */
enum class ThreadHandoffTargetKind {
    BROWSER,
    DESKTOP,
    PHONE,
    OTHER,
}

/** Human-only takeover details returned by `handoff_take_over` (never logged or persisted). */
data class ThreadHandoffHumanDetails(
    val location: String,
    val fingerprint: String? = null,
    val url: String? = null,
    val userCode: String? = null,
    val command: String? = null,
)

/** In-thread pending secret request (`B18-DTL-01` / `S2-13`, RN `SecretRequestCard.tsx`). */
data class ThreadPendingSecretRequest(
    val requestId: String,
    val threadId: String,
    val environmentId: String,
    val label: String,
    val reason: String = "",
    val kind: InboxSecretKind = InboxSecretKind.SECRET,
    val placeholder: String? = null,
    val pendingHandoff: Boolean = false,
    val providers: List<InboxSecretProvider> = emptyList(),
    val privacyNote: String = DEFAULT_SECRET_PRIVACY_NOTE,
    val responseCapability: RequestResponseCapability = RequestResponseCapability.LIVE,
    val inboxItem: InboxQueueItem? = null,
) {
    /** False while only the summary of a hub is here. [requestId] is then the id of the Inbox card, which no computer takes as an answer. */
    val isNamed: Boolean get() = inboxItem == null || !inboxItem.requestId.isNullOrBlank()
}

/** In-thread pending human handoff request (`B18-DTL-01` / `S2-13`, RN `HumanHandoffCard.tsx`). */
data class ThreadPendingHandoffRequest(
    val requestId: String,
    val threadId: String,
    val environmentId: String,
    val title: String,
    val reason: String = "",
    val targetKind: ThreadHandoffTargetKind = ThreadHandoffTargetKind.OTHER,
    val location: String? = null,
    val expiresAt: String? = null,
    val opened: Boolean = false,
    val humanDetails: ThreadHandoffHumanDetails? = null,
    /** Why only a person can do it, in the word of the host. */
    val need: String? = null,
    /** The agent's browser tab that waits for the person. */
    val tabId: String? = null,
    val isSignIn: Boolean = false,
    val isAppRequest: Boolean = false,
    val apps: List<String> = emptyList(),
    val canCancel: Boolean = true,
    val allowsDecline: Boolean = false,
    val responseCapability: RequestResponseCapability = RequestResponseCapability.LIVE,
    val inboxItem: InboxQueueItem? = null,
) {
    /** As [ThreadPendingSecretRequest.isNamed]. */
    val isNamed: Boolean get() = inboxItem == null || !inboxItem.requestId.isNullOrBlank()
}

/** In-thread usage limit recovery model (`B18-DTL-01` / `S2-13`, RN `UsageLimitRecoveryCard.tsx`). */
data class ThreadUsageLimitRecoveryModel(
    val requestId: String?,
    val runId: String?,
    val threadId: String,
    val environmentId: String,
    val summary: String,
    val resetAt: String? = null,
    val resetUnknown: Boolean = false,
    val errorCode: String? = null,
    val isChatGptLimit: Boolean = false,
    val isWorkspaceLimit: Boolean = false,
    val canSchedule: Boolean = false,
    val autoResume: Boolean = false,
    val snoozed: Boolean = false,
)

/** Parsed attribution & automation metadata for a wire `user_message` or `input.accepted`. */
internal data class ThreadUserAttribution(
    val isAutomation: Boolean,
    val isAgent: Boolean,
    val scheduledTaskId: String?,
    val taskTitle: String?,
    val displayText: String,
    val agentSenderLabel: String?,
)

/** Stands in for a usage limit that came without words. The card shows it in the phone's language. */
internal const val USAGE_LIMIT_SUMMARY = "Usage limit reached."

/** Said for a limit whose reset the provider did not name. */
internal const val USAGE_LIMIT_RESET_UNSAID = "The provider did not say when this limit resets."

/**
 * The computer's own words for such a limit go on with "GOAT checks again at the time shown" (USAGE_LIMIT_RESET_UNKNOWN_CONTEXT,
 * goat2-host-ports). A phone shows no such time, so it says only the first half.
 */
internal fun usageLimitContext(context: String): String = if (context.startsWith(USAGE_LIMIT_RESET_UNSAID.dropLast(1))) USAGE_LIMIT_RESET_UNSAID else context

internal const val DEFAULT_SECRET_PRIVACY_NOTE =
    "Stored encrypted on your computer. Never sent to the model or logs."
internal const val AUTOMATION_AUTHOR_LABEL = "Automation"
internal const val SCHEDULED_TASK_REVISION_PREFIX = "scheduledTask:"
internal const val CHECKPOINT_TURN_REVISION_PREFIX = "checkpointTurn:"
internal const val HELD_TURN_REVISION_PREFIX = "heldTurn:"
internal const val SECRET_REQUEST_AUTHOR_LABEL = "Secret request"
internal const val HANDOFF_REQUEST_AUTHOR_LABEL = "Handoff"
internal const val CHATGPT_USAGE_LIMIT_CODE = "chatgpt_usage_limit"
internal const val CHATGPT_WORKSPACE_USAGE_LIMIT_CODE = "chatgpt_workspace_usage_limit"

/** True when [item] is an automation-triggered prompt (`createdBy == "automation"` or `scheduledTaskId`). */
fun isAutomationFeedItem(item: ThreadFeedItem): Boolean =
    item.kind == ThreadMessageKind.USER &&
        (item.authorLabel == AUTOMATION_AUTHOR_LABEL ||
            item.revision?.startsWith(SCHEDULED_TASK_REVISION_PREFIX) == true)

/** Extracts the `scheduledTaskId` carried by an automation [ThreadFeedItem], or null. */
fun resolveAutomationScheduledTaskId(item: ThreadFeedItem): String? =
    item.revision
        ?.takeIf { it.startsWith(SCHEDULED_TASK_REVISION_PREFIX) }
        ?.removePrefix(SCHEDULED_TASK_REVISION_PREFIX)
        ?.trim()
        ?.takeIf { it.isNotEmpty() }
