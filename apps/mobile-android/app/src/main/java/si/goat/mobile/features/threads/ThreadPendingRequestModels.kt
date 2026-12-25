package si.goat.mobile.features.threads

import si.goat.mobile.features.inbox.InboxQuestionAnswer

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
    /** A decision takes the id of one option or words, and never answers by question. */
    val isDecision: Boolean = false,
)

/** What answers a request. The computer takes a list only from a question that takes several, and every other answer as a text. */
internal sealed interface RequestAnswer {
    val outcome: String

    data class Option(val id: String) : RequestAnswer { override val outcome = "decided" }
    data class Words(val text: String) : RequestAnswer { override val outcome = "answered" }
    data class ByQuestion(val answers: Map<String, InboxQuestionAnswer>) : RequestAnswer { override val outcome = "answered" }
}

/** [answers] go by question, each with the values of its options or the person's own words. */
internal fun PendingUserInput.answeredWith(answers: Map<String, List<String>>, isOwnWords: Boolean = false): RequestAnswer {
    if (isDecision) {
        val answer = answers.values.flatten().joinToString(", ")
        val option = questions.flatMap { it.options }.firstOrNull { it.value == answer }?.value
        return if (option != null && !isOwnWords) RequestAnswer.Option(option) else RequestAnswer.Words(answer)
    }
    return RequestAnswer.ByQuestion(
        answers.mapValues { (id, values) ->
            val question = questions.firstOrNull { it.id == id }
            val offered = question?.options.orEmpty().map { it.answerValue() }
            if (question?.multiSelect == true && !isOwnWords && offered.containsAll(values)) InboxQuestionAnswer.Multiple(values)
            else InboxQuestionAnswer.Single(values.joinToString(", "))
        },
    )
}
