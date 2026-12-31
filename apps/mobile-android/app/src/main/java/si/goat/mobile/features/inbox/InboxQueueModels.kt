package si.goat.mobile.features.inbox

import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.agentapprovals.HumanApprovalCardView
import si.goat.mobile.features.threads.CodeCellApproval
import si.goat.mobile.features.threads.responseCapability

/** RN state/threads/decisionInbox, presented by features/workspace/InboxTabScreen.tsx:745-768. */
enum class InboxQueueKind { APPROVAL, QUESTION, DECISION, HANDOFF, SECRET }
enum class InboxResponseCapability { LIVE, NOT_RESUMABLE, OTHER }
enum class InboxApprovalRequestKind { COMMAND, FILE_READ, FILE_CHANGE, MCP_ELICITATION, PERMISSION }
enum class InboxApprovalFullAccessOverride { ASK_RULE, PROVIDER_CHECK }

data class InboxApprovalOption(val decision: String, val label: String, val warning: String? = null)
data class InboxRequestRef(
    val itemId: String,
    val machineId: String,
    val environmentId: String,
    val threadId: String,
    val requestId: String,
)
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
enum class InboxHandoffAction { OPENED, COMPLETED, ALLOW_SESSION, ALLOW_ALWAYS, DECLINED, CANCELLED }
enum class InboxHandoffKind { STEP, APPROVAL, SSH_KEY, TRUST_HOST, UPDATE, PROVIDER, COMPUTER_APPS, BROWSER }

/** RN `HandoffHuman` (`HumanHandoffCard.tsx:354-404`): returned after `handoff_take_over`. */
data class InboxHandoffHuman(
    val location: String,
    val fingerprint: String? = null,
    val url: String? = null,
    val userCode: String? = null,
    val command: String? = null,
    val expiresAt: String? = null,
) {
    companion object {
        const val DEFAULT_LOCATION = "The agent's workspace"
    }
}
data class InboxSecretProvider(val id: String, val label: String)
enum class InboxSecretKind { SECRET, LOGIN, CARD }
class InboxSecretReply private constructor(val kind: String, val fields: Map<String, String>) {
    companion object {
        fun Save(value: String) = InboxSecretReply("save", mapOf("secret" to value.trim()))
        fun Reference(provider: String, path: String) = InboxSecretReply("reference",
            mapOf("provider" to provider, "reference" to path.trim()))
        fun Login(username: String, password: String, key: String) = InboxSecretReply("save_login", buildMap {
            put("username", username.trim())
            put("password", password)
            if (key.isNotBlank()) put("authenticatorSetupKey",
                if (key.trim().startsWith("otpauth:", ignoreCase = true)) key else key.trim())
        })
        fun Card(fields: Map<String, String>) = InboxSecretReply("save_card", buildMap {
            put("number", fields["number"].orEmpty().replace(" ", "").replace("-", ""))
            val year = fields["expiryYear"].orEmpty()
            put("expiryYear", if (year.length == 2) "20$year" else year)
            for (key in listOf("expiryMonth", "cvc", "name")) put(key, fields[key].orEmpty())
        })
        fun SavedCard(id: String, cvc: String) = InboxSecretReply("use_saved_card", mapOf("vaultItemId" to id, "cvc" to cvc))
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
    /** The end of the text may be missing, so [approvalOptions] has nothing that allows it. */
    val isTextCut: Boolean = false,
    /** The call of a script that waits, once its thread said which one. */
    val codeCell: CodeCellApproval? = null,
    /** Structured `human_approval/1` signed display fields, when present on the request. */
    val humanApproval: HumanApprovalCardView? = null,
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
    /** How far the request is. Unless it is on this phone, its thread has to be read before the person can answer. */
    val requestState: InboxPhase = InboxPhase.READY,
    val decisionOptions: List<InboxDecisionOption> = emptyList(),
    val decisionRecommended: String? = null,
    val handoffActions: Set<InboxHandoffAction> = emptySet(),
    val handoffOpened: Boolean = false,
    val handoffLocation: String? = null,
    val handoffHuman: InboxHandoffHuman? = null,
    val handoffKind: InboxHandoffKind = InboxHandoffKind.STEP,
    /** Why only a person can do the step, in the word of the host, and the agent's browser tab that waits. */
    val handoffNeed: String? = null,
    val handoffTabId: String? = null,
    val handoffCanTarget: Boolean = false,
    val handoffApps: List<String> = emptyList(),
    val secretKind: InboxSecretKind = InboxSecretKind.SECRET,
    val secretPendingHandoff: Boolean = false,
    /** Only permitted one_password providers reported by the client for this request. */
    val secretProviders: List<InboxSecretProvider> = emptyList(),
    val secretPlaceholder: String? = null,
    val secretCanAnswer: Boolean = false,
    val secretPrivacyNote: String? = null,
    /** Explicit sensitive/secret policy gate; routine approvals never force BiometricPrompt (RN InboxTabScreen.tsx:530). */
    val requiresBiometricApproval: Boolean = false,
) {
    /** True only when an explicit sensitive/secret policy requires biometric verification before approval. */
    fun requiresBiometricPolicy(): Boolean = requiresBiometricApproval || kind == InboxQueueKind.SECRET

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

    /** Reads the request of a card that shows only a summary, for as long as the card is open. */
    fun openInboxRequest(itemId: String) = Unit
    fun closeInboxRequest(itemId: String) = Unit
    fun retryInboxRequest(itemId: String) = Unit
    suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult
    suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>): CoreActionResult
    suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String): CoreActionResult = throw UnsupportedOperationException("Inbox decisions are unsupported")
    suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction): CoreActionResult = throw UnsupportedOperationException("Inbox handoffs are unsupported")
    suspend fun openInboxHandoff(ref: InboxRequestRef): CoreValueResult<InboxHandoffHuman> =
        when (val result = respondInboxHandoff(ref, InboxHandoffAction.OPENED)) {
            CoreActionResult.Accepted -> {
                val liveItem = inboxQueue.value.items.firstOrNull { it.requestRef() == ref }
                val human = liveItem?.handoffHuman
                    ?: InboxHandoffHuman(liveItem?.handoffLocation ?: InboxHandoffHuman.DEFAULT_LOCATION)
                CoreValueResult.Success(human)
            }
            is CoreActionResult.Rejected -> CoreValueResult.Failure(result.message)
            is CoreActionResult.Unavailable -> CoreValueResult.Failure(result.reason, isUnavailable = true)
            is CoreActionResult.QueuedOffline -> CoreValueResult.Failure(result.message, isUnavailable = true)
        }
    suspend fun openInboxSecret(ref: InboxRequestRef): CoreActionResult = throw UnsupportedOperationException("Opening private handoffs is unsupported")
    suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply): CoreActionResult = throw UnsupportedOperationException("Inbox secrets are unsupported")
}
