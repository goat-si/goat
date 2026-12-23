package si.goat.mobile.features.threads

/** Pending thread request values from RN `features/threads/PendingApprovalCard.tsx:46-75`. */
enum class ProviderRequestKind { COMMAND, FILE_READ, FILE_CHANGE, MCP_ELICITATION, PERMISSION }
enum class ProviderApprovalDecision { ACCEPT, ACCEPT_FOR_SESSION, ACCEPT_ALWAYS, DECLINE, CANCEL }
enum class RequestResponseCapability { LIVE, NOT_RESUMABLE }

data class ProviderApprovalOption(
    val decision: ProviderApprovalDecision,
    val label: String,
    val warning: String? = null,
)

data class PendingApproval(
    val requestId: String,
    val kind: ProviderRequestKind,
    val appName: String? = null,
    val detail: String? = null,
    val reason: String? = null,
    val options: List<ProviderApprovalOption>? = null,
    val responseCapability: RequestResponseCapability = RequestResponseCapability.LIVE,
    /** The app an agent asks to control (`request.opened` `computerUseApp`). */
    val computerUseApp: String? = null,
    /** One blocked call of a script (`codeCellApproval`), which can only be allowed once. */
    val isSingleCall: Boolean = false,
)

/** RN `features/threads/PendingUserInputBody.tsx:110-161`. */
data class UserInputOption(val label: String, val value: String? = null, val description: String? = null, val preview: String? = null)
data class UserInputQuestion(
    val id: String,
    val header: String,
    val question: String,
    val options: List<UserInputOption>,
    val multiSelect: Boolean = false,
    val allowCustomAnswer: Boolean = true,
    val initialAnswer: String? = null,
    val required: Boolean = true,
)
data class PendingUserInput(
    val requestId: String,
    val questions: List<UserInputQuestion>,
    val dismissible: Boolean = false,
    val responseCapability: RequestResponseCapability = RequestResponseCapability.LIVE,
)
