package si.goat.mobile.ui.features.thread

import si.goat.mobile.core.*

/** RN `PendingApprovalCard.tsx:153-170,253-285`; pending membership protects stale requests. */
fun canRespondToApproval(
    request: PendingApproval,
    canOperate: Boolean,
    responding: Boolean,
    closed: Boolean,
    pendingIds: Set<String>,
): Boolean = request.requestId in pendingIds && request.responseCapability == RequestResponseCapability.LIVE &&
    canOperate && !responding && !closed

/** RN `PendingUserInputBody.tsx:106-128,240-249`: only a live, open request accepts an answer. */
fun canRespondToUserInput(
    request: PendingUserInput,
    canOperate: Boolean,
    responding: Boolean,
    closed: Boolean,
    pendingIds: Set<String>,
): Boolean = request.requestId in pendingIds && request.responseCapability == RequestResponseCapability.LIVE &&
    canOperate && !responding && !closed

/** RN `packages/goat2-client/src/shared/userInputDraft.ts:34-206`. */
class ThreadPendingRequestsState {
    private data class Draft(val selected: List<String> = emptyList(), val custom: String? = null)
    private val drafts = mutableMapOf<Pair<String, String>, Draft>()
    fun selectUserInputOption(requestId: String, question: UserInputQuestion, value: String) {
        val resolved = question.options.firstOrNull { it.value == value }?.value
            ?: question.options.firstOrNull {
                it.value == null && it.label.trim() == value.trim() && value.isNotBlank()
            }?.label?.trim()
            ?: return
        val key = requestId to question.id
        val selected = drafts[key]?.selected.orEmpty()
        val next = when {
            !question.multiSelect -> listOf(resolved)
            resolved in selected -> selected - resolved
            else -> selected + resolved
        }
        drafts[key] = Draft(next, "")
    }
    fun changeUserInputCustomAnswer(requestId: String, questionId: String, answer: String) {
        val key = requestId to questionId
        drafts[key] = Draft(if (answer.isBlank()) drafts[key]?.selected.orEmpty() else emptyList(), answer)
    }
    /** Selected option values of one question's draft (RN `userInputDraft.ts`). */
    fun selectedValues(requestId: String, questionId: String): List<String> =
        drafts[requestId to questionId]?.selected.orEmpty()

    /** Typed custom answer of one question's draft. */
    fun customAnswer(requestId: String, questionId: String): String = drafts[requestId to questionId]?.custom.orEmpty()

    fun answersOrNull(request: PendingUserInput): Map<String, List<String>>? {
        val result = linkedMapOf<String, List<String>>()
        for (question in request.questions) {
            val draft = drafts[request.requestId to question.id]
            val custom = when {
                !question.allowCustomAnswer -> null
                question.initialAnswer != null -> draft?.custom ?: question.initialAnswer
                else -> draft?.custom?.trim()
            }
            val answer = if (!custom.isNullOrEmpty()) listOf(custom) else draft?.selected.orEmpty()
            if (answer.isEmpty()) {
                if (question.required) return null
                continue
            }
            result[question.id] = answer
        }
        return result
    }
}
