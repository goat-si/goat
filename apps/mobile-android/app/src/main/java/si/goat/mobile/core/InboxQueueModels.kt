package si.goat.mobile.core

import kotlinx.coroutines.flow.StateFlow

/** RN state/threads/decisionInbox, presented by features/workspace/InboxTabScreen.tsx:745-768. */
enum class InboxQueueKind { APPROVAL, QUESTION, DECISION, HANDOFF, SECRET }
enum class InboxResponseCapability { LIVE, NOT_RESUMABLE, OTHER }
enum class InboxApprovalRequestKind { COMMAND, FILE_READ, FILE_CHANGE, MCP_ELICITATION, PERMISSION }
enum class InboxApprovalFullAccessOverride { ASK_RULE, PROVIDER_CHECK }

data class InboxApprovalOption(val decision: String, val label: String, val warning: String? = null)
data class InboxRequestRef(val itemId: String, val machineId: String, val environmentId: String, val threadId: String, val requestId: String)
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
data class InboxDecisionOption(val id: String, val label: String, val consequence: String? = null)
enum class InboxHandoffAction { OPENED, COMPLETED, DECLINED, CANCELLED }
enum class InboxSecretKind { SECRET, LOGIN, CARD }
class InboxSecretReply private constructor(val kind: String, val fields: Map<String, String>) {
    companion object {
        fun Save(value: String) = InboxSecretReply("save", mapOf("secret" to value))
        fun Login(username: String, password: String, key: String) = InboxSecretReply("save_login", mapOf("username" to username, "password" to password, "authenticatorSetupKey" to key))
        fun Card(fields: Map<String, String>) = InboxSecretReply("save_card", fields)
        fun Decline() = InboxSecretReply("decline", emptyMap())
    }
    override fun toString() = "InboxSecretReply([redacted])"
}

/** RN features/workspace/InboxTabScreen.tsx:95-110, 1230-1330. */
data class InboxQueueItem(
    val id: String,
    val kind: InboxQueueKind,
    val machineId: String,
    val machineLabel: String,
    val threadTitle: String,
    val title: String,
    val environmentId: String? = null,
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
    val decisionOptions: List<InboxDecisionOption> = emptyList(),
    val decisionRecommended: String? = null,
    val handoffActions: Set<InboxHandoffAction> = emptySet(),
    val handoffOpened: Boolean = false,
    val handoffLocation: String? = null,
    val secretKind: InboxSecretKind = InboxSecretKind.SECRET,
    val secretCanAnswer: Boolean = false,
    val secretPrivacyNote: String? = null,
) {
    /** RN useDecisionInbox.ts:340-351 sends the environment, thread and request together. */
    fun requestRef(): InboxRequestRef? {
        val environment = environmentId?.takeIf { it.isNotBlank() } ?: return null
        val request = requestId?.takeIf { it.isNotBlank() } ?: return null
        if (id.isBlank() || machineId.isBlank() || threadId.isBlank()) return null
        return InboxRequestRef(id, machineId, environment, threadId, request)
    }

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
    suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult
    suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>): CoreActionResult
    suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String): CoreActionResult = throw UnsupportedOperationException("Inbox decisions are unsupported")
    suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction): CoreActionResult = throw UnsupportedOperationException("Inbox handoffs are unsupported")
    suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply): CoreActionResult = throw UnsupportedOperationException("Inbox secrets are unsupported")
}
