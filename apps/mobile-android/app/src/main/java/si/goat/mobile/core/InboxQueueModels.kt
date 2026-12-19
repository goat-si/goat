package si.goat.mobile.core

import kotlinx.coroutines.flow.StateFlow

/** RN state/threads/decisionInbox, presented by features/workspace/InboxTabScreen.tsx:745-768. */
enum class InboxQueueKind { APPROVAL, QUESTION, DECISION, HANDOFF, SECRET }

data class InboxApprovalOption(val decision: String, val label: String)
data class InboxQuestion(val id: String, val text: String, val options: List<String> = emptyList())
data class InboxRouting(val parent: String? = null, val escalationBy: String? = null, val reason: String? = null)

/** RN features/workspace/InboxTabScreen.tsx:1230-1330. */
data class InboxQueueItem(
    val id: String,
    val kind: InboxQueueKind,
    val machineId: String,
    val machineLabel: String,
    val threadTitle: String,
    val title: String,
    val threadId: String = "",
    val detail: String? = null,
    val routing: InboxRouting = InboxRouting(),
    val approvalOptions: List<InboxApprovalOption> = if (kind == InboxQueueKind.APPROVAL) listOf(
        InboxApprovalOption("accept", "Allow once"),
        InboxApprovalOption("acceptForSession", "Allow session"),
        InboxApprovalOption("decline", "Decline"),
    ) else emptyList(),
    val questions: List<InboxQuestion> = emptyList(),
    val routedToAgent: Boolean = false,
)

data class InboxUnreachableMachine(val machineId: String, val message: String)
data class InboxQueueSnapshot(
    val items: List<InboxQueueItem> = emptyList(),
    val isLoading: Boolean = false,
    val unreachable: List<InboxUnreachableMachine> = emptyList(),
)

/** Optional queue feed. An unbound client does not implement this interface. */
interface InboxQueueClient {
    val inboxQueue: StateFlow<InboxQueueSnapshot>
}
