package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.features.reviewdecisions.DecisionEnvironment
import si.goat.mobile.features.reviewdecisions.DecisionHistoryPage
import si.goat.mobile.features.reviewdecisions.DecisionHistoryQuery
import si.goat.mobile.features.reviewdecisions.DecisionProjectScope
import si.goat.mobile.features.reviewdecisions.DecisionRecord
import si.goat.mobile.features.reviewdecisions.ReviewFile

/**
 * Kind of pending item surfaced in the live Decisions route.
 * RN truth: apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:251-281.
 */
enum class LiveDecisionKind {
    DECISION,
    APPROVAL,
    USER_INPUT,
    HANDOFF,
    SECRET,
}

/** One approval decision button option (PendingApprovalCard.tsx:48-72). */
data class LiveApprovalOption(
    val decision: String,
    val label: String,
)

/** One selectable option on a pending user-input question (PendingUserInputBody.tsx). */
data class LiveUserInputOption(
    val value: String,
    val label: String,
    val description: String? = null,
)

/** One question inside a pending user-input request (DecisionsRouteScreen.tsx:334-394). */
data class LiveUserInputQuestion(
    val id: String,
    val question: String,
    val options: List<LiveUserInputOption> = emptyList(),
    val initialAnswer: String? = null,
)

/** Thread surfaced in the overflow list when the capped feed omits older requests. */
data class LiveOverflowThreadRef(
    val environmentId: String,
    val environmentLabel: String,
    val threadId: String,
    val threadTitle: String,
    val projectTitle: String? = null,
)

/**
 * One pending request in the live Decisions inbox.
 * RN truth: apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:205-299.
 */
data class LiveDecisionItem(
    val id: String,
    val environmentId: String,
    val environmentLabel: String,
    val threadId: String,
    val threadTitle: String,
    val kind: LiveDecisionKind,
    val title: String,
    val body: String? = null,
    val record: DecisionRecord? = null,
    val parentTitle: String? = null,
    val canOperate: Boolean = true,
    val requestId: String = id,
    val routedToParent: Boolean = false,
    val escalationBy: String? = null,
    val escalationReason: String? = null,
    val approvalOptions: List<LiveApprovalOption> = emptyList(),
    val userInputQuestions: List<LiveUserInputQuestion> = emptyList(),
    val isNotResumable: Boolean = false,
)

/**
 * Per-thread load error surfaced on the live Decisions route.
 * RN truth: apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:169-189.
 */
data class LiveDecisionError(
    val environmentId: String,
    val threadId: String,
    val code: String? = null,
    val message: String,
    val environmentLabel: String = environmentId,
)

/**
 * Summary of the live pending decision inbox for entry rows.
 * RN truth: packages/client-runtime/src/state/decisionInbox.ts:454-460.
 *
 * @property count Items the person should act on now.
 * @property total Everything listed, including items a parent agent is handling first.
 */
data class DecisionInboxSummary(
    val count: Int = 0,
    val total: Int = 0,
)

/**
 * Live pending decision queue across connected environments.
 * RN truth: apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:87-204.
 */
data class LiveDecisionInboxSnapshot(
    val items: List<LiveDecisionItem> = emptyList(),
    val errors: List<LiveDecisionError> = emptyList(),
    val unlistedApprovals: Int = 0,
    val overflowThreads: List<LiveOverflowThreadRef> = emptyList(),
)

/**
 * One diff section for inline review on a thread.
 * RN truth: apps/mobile/src/features/review/reviewModel.ts:190-412.
 */
data class ThreadReviewSection(
    val id: String,
    val title: String,
    val files: List<ReviewFile>,
)

/**
 * Wave 12G review and decisions host calls. Defaults fail closed as not attached until the live
 * client (`M3-INT`) overrides them.
 */
interface Wave12GReviewCoreCalls {
    /** RN: apps/mobile/src/features/settings/settings-environment-filter.tsx:28-38,123-129. */
    suspend fun loadDecisionHistoryEnvironments(): CoreValueResult<List<DecisionEnvironment>> =
        reviewNotAttached()

    /** RN: apps/mobile/src/features/settings/settings-environment-filter.tsx:119-139. */
    suspend fun loadDecisionHistoryProjects(): CoreValueResult<List<DecisionProjectScope>> =
        reviewNotAttached()

    /** RN: apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:128-136. */
    suspend fun loadDecisionHistory(query: DecisionHistoryQuery): CoreValueResult<DecisionHistoryPage> =
        reviewNotAttached()

    /** RN: apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:87-204. */
    suspend fun loadLiveDecisionInbox(): CoreValueResult<LiveDecisionInboxSnapshot> =
        reviewNotAttached()

    /**
     * Observable stream of the live pending decision inbox. Default emits the not-attached
     * failure state once until the live client (`M3-INT`) attaches a live projection.
     *
     * RN truth: apps/mobile/src/features/decisions/useDecisionInbox.ts:118-121.
     */
    fun observeLiveDecisionInbox(): StateFlow<CoreValueResult<LiveDecisionInboxSnapshot>> =
        LIVE_DECISION_INBOX_NOT_ATTACHED_FLOW

    /**
     * Observable summary of the live pending decision inbox (`count` awaiting the person, `total`
     * including parent-handled items). Default emits an empty summary so entry rows stay hidden on
     * a live client until transport binds it.
     *
     * RN truth: packages/client-runtime/src/state/decisionInbox.ts:454-460,
     * apps/mobile/src/features/decisions/DecisionInboxRow.tsx:7-15.
     */
    fun observeDecisionInboxSummary(): StateFlow<DecisionInboxSummary> =
        DECISION_INBOX_SUMMARY_NOT_ATTACHED_FLOW

    /** RN: apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:100,270. */
    suspend fun answerLiveDecision(
        environmentId: String,
        decisionId: String,
        answer: String,
    ): CoreActionResult = reviewActionNotAttached()

    /** RN: apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:99,277. */
    suspend fun respondLiveApproval(
        environmentId: String,
        threadId: String,
        requestId: String,
        decision: String,
    ): CoreActionResult = reviewActionNotAttached()

    /** RN: apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:340,385. */
    suspend fun submitLiveUserInput(
        environmentId: String,
        threadId: String,
        requestId: String,
        answers: Map<String, String>,
    ): CoreActionResult = reviewActionNotAttached()

    /** RN: apps/mobile/src/features/review/reviewModel.ts:190-412. */
    suspend fun loadThreadReviewSections(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<List<ThreadReviewSection>> = reviewNotAttached()
}

private fun reviewNotAttached(): CoreValueResult<Nothing> =
    CoreValueResult.Failure(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON, isUnavailable = true)

private val LIVE_DECISION_INBOX_NOT_ATTACHED_FLOW: StateFlow<CoreValueResult<LiveDecisionInboxSnapshot>> =
    MutableStateFlow<CoreValueResult<LiveDecisionInboxSnapshot>>(reviewNotAttached()).asStateFlow()

private val DECISION_INBOX_SUMMARY_NOT_ATTACHED_FLOW: StateFlow<DecisionInboxSummary> =
    MutableStateFlow(DecisionInboxSummary()).asStateFlow()

private fun reviewActionNotAttached(): CoreActionResult =
    CoreActionResult.Unavailable(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON)
