package si.goat.mobile.core

import kotlinx.coroutines.flow.StateFlow

/** RN state/threads/decisionInbox, presented by features/workspace/InboxTabScreen.tsx:745-768. */
enum class InboxQueueKind { APPROVAL, QUESTION, DECISION, HANDOFF, SECRET }
enum class InboxResponseCapability { LIVE, NOT_RESUMABLE, OTHER }
enum class InboxApprovalRequestKind { COMMAND, FILE_READ, FILE_CHANGE, MCP_ELICITATION, PERMISSION }
enum class InboxApprovalFullAccessOverride { ASK_RULE, PROVIDER_CHECK }

data class InboxApprovalOption(val decision: String, val label: String, val warning: String? = null)
data class InboxQuestionOption(val label: String, val value: String? = null, val description: String? = null)
sealed interface InboxQuestionAnswer {
    data class Single(val value: String) : InboxQuestionAnswer
    data class Multiple(val values: List<String>) : InboxQuestionAnswer
}
data class InboxQuestion(
    val id: String,
    val text: String,
    val options: List<InboxQuestionOption> = emptyList(),
    val multiSelect: Boolean = false,
    val allowCustomAnswer: Boolean = true,
    val optional: Boolean = false,
    val initialAnswer: String? = null,
)
data class InboxRouting(val parent: String? = null, val escalationBy: String? = null, val reason: String? = null)

/** RN features/workspace/InboxTabScreen.tsx:95-110, 1230-1330. */
data class InboxQueueItem(
    val id: String,
    val kind: InboxQueueKind,
    val machineId: String,
    val machineLabel: String,
    val threadTitle: String,
    val title: String,
    val requestId: String? = null,
    val threadId: String = "",
    val detail: String? = null,
    val routing: InboxRouting = InboxRouting(),
    val approvalOptions: List<InboxApprovalOption>? = null,
    val approvalAppName: String? = null,
    val approvalReason: String? = null,
    val approvalRequestKind: InboxApprovalRequestKind? = null,
    val approvalFullAccessOverride: InboxApprovalFullAccessOverride? = null,
    val questions: List<InboxQuestion> = emptyList(),
    val routedToAgent: Boolean = false,
    val desktopHandoff: Boolean = false,
    val handoffStateLabel: String? = null,
    val handoffKindLabel: String? = null,
    val canOperate: Boolean = false,
    val paused: Boolean = false,
    val responding: Boolean = false,
    val responseCapability: InboxResponseCapability? = null,
) {
    /** Grouped-row defaults; explicit empty options remain empty. RN InboxTabScreen.tsx:101-110, 1299. */
    val groupedApprovalOptions: List<InboxApprovalOption> get() = approvalOptions ?: if (kind == InboxQueueKind.APPROVAL) listOf(
        InboxApprovalOption("accept", "Allow once"),
        InboxApprovalOption("acceptForSession", "Allow session"),
        InboxApprovalOption("decline", "Decline"),
    ) else emptyList()
}

data class InboxUnreachableMachine(val machineId: String, val message: String)
data class InboxQueueSnapshot(
    val items: List<InboxQueueItem> = emptyList(),
    val isLoading: Boolean = false,
    val unreachable: List<InboxUnreachableMachine> = emptyList(),
    val checkingItem: InboxQueueItem? = null,
)

/** Optional queue feed. An unbound client does not implement this interface. */
interface InboxQueueClient {
    val inboxQueue: StateFlow<InboxQueueSnapshot>
    suspend fun respondInboxApproval(itemId: String, requestId: String, decision: String): CoreActionResult
    suspend fun answerInboxQuestions(itemId: String, requestId: String, answers: Map<String, InboxQuestionAnswer>): CoreActionResult
}
