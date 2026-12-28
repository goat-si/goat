package si.goat.mobile.features.threads

import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.settings.agentapprovals.HumanApprovalCardView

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
    /** The request came without the item that has its text, its reason and its answers. */
    val isItemMissing: Boolean = false,
    /** The log left out a part of the item, and the computer still has all of it. */
    val isItemShortened: Boolean = false,
    /** [detail] is the request's own explanation, and not the text of its item. */
    val hasOwnText: Boolean = false,
    /** That explanation is cut itself, and the computer has no more of it. */
    val isContextCut: Boolean = false,
    /** The summary of the request may be cut. It counts only for an item that has no text. */
    val isSummaryCut: Boolean = false,
    /** A part of what is asked may be missing. Nobody may allow what is not on screen. */
    val isTextCut: Boolean = false,
    /** One blocked call of a script (`codeCellApproval`), which can only be allowed once. */
    val isSingleCall: Boolean = false,
    /** Which call of the script that is, and with what. */
    val codeCell: CodeCellApproval? = null,
    /** Structured `human_approval/1` signed display fields when present on the request. */
    val humanApproval: HumanApprovalCardView? = null,
) {
    /** The computer still has all of the text (`get_turn_item`). */
    val canLoadWhole: Boolean get() = isItemMissing || isItemShortened
}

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
    /** The computer sent no question, only a summary, and this one shows it. It takes words, because the computer knows no question to file an answer under. */
    val isFromSummary: Boolean = false,
)
data class PendingUserInput(
    val requestId: String,
    val questions: List<UserInputQuestion>,
    val dismissible: Boolean = false,
    val responseCapability: RequestResponseCapability = RequestResponseCapability.LIVE,
    /** A decision takes the id of one option or words, and never answers by question. */
    val isDecision: Boolean = false,
    /** Only the item of the turn is here, not the request. The computer takes no answer yet. */
    val isItemOnly: Boolean = false,
    /** What [requestId] was while only the item was here. A choice made then is kept under it. */
    val itemOnlyId: String? = null,
)

/** What answers a request. The computer takes a list only from a question that takes several, and every other answer as a text. */
internal sealed interface RequestAnswer {
    val outcome: String

    data class Option(val id: String) : RequestAnswer { override val outcome = "decided" }
    data class Words(val text: String) : RequestAnswer { override val outcome = "answered" }
    /** The computer sent no question and reads the text. One between them that is older lets the text pass only with "answers", under the id of the request. */
    data class ToSummary(val requestId: String, val text: String) : RequestAnswer { override val outcome = "answered" }
    data class ByQuestion(val answers: Map<String, InboxQuestionAnswer>) : RequestAnswer { override val outcome = "answered" }

    companion object {
        fun toSummary(requestId: String, answers: Map<String, InboxQuestionAnswer>) = ToSummary(
            requestId, answers.values.joinToString(", ") { if (it is InboxQuestionAnswer.Multiple) it.values.joinToString(", ") else (it as InboxQuestionAnswer.Single).value },
        )
    }
}

/** [answers] go by question, each with the values of its options or the person's own words. */
internal fun PendingUserInput.answeredWith(answers: Map<String, List<String>>, isOwnWords: Boolean = false): RequestAnswer {
    if (isDecision) {
        val answer = answers.values.flatten().joinToString(", ")
        val option = questions.flatMap { it.options }.firstOrNull { it.value == answer }?.value
        return if (option != null && !isOwnWords) RequestAnswer.Option(option) else RequestAnswer.Words(answer)
    }
    val byQuestion = answers.mapValues { (id, values) ->
        val question = questions.firstOrNull { it.id == id }
        val offered = question?.options.orEmpty().map { it.answerValue() }
        if (question?.multiSelect == true && !isOwnWords && offered.containsAll(values)) InboxQuestionAnswer.Multiple(values)
        else InboxQuestionAnswer.Single(values.joinToString(", "))
    }
    return if (questions.all { it.isFromSummary }) RequestAnswer.toSummary(requestId, byQuestion) else RequestAnswer.ByQuestion(byQuestion)
}

/** Words typed where no option can be tapped, as in a notification. The label of one option chooses it, and for a decision its id too. */
internal fun PendingUserInput.answeredInWords(text: String): RequestAnswer {
    val question = questions.first()
    val named = question.options.filter { it.label.trim().equals(text, ignoreCase = true) }
    val option = when {
        isDecision -> question.options.firstOrNull { it.value.equals(text, ignoreCase = true) } ?: named.firstOrNull()
        named.isEmpty() -> question.options.singleOrNull { it.value == text }
        else -> named.singleOrNull()
    }
    return answeredWith(mapOf(question.id to listOf(option?.answerValue() ?: text)), isOwnWords = option == null)
}
