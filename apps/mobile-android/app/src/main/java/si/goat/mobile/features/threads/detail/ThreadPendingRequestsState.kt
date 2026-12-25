package si.goat.mobile.features.threads.detail

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.answerValue
import si.goat.mobile.features.threads.responseCapability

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
    canOperate && !responding && !closed && !request.isItemOnly

/** RN `packages/goat2-client/src/shared/userInputDraft.ts:34-206`. */
class ThreadPendingRequestsState {
    private data class Draft(val selected: List<String> = emptyList(), val custom: String? = null)
    private val drafts = mutableMapOf<Pair<String, String>, Draft>()
    private val attachments = mutableMapOf<Pair<String, String>, List<ComposerAttachment>>()
    private val versions = mutableMapOf<String, Long>()

    /** The choices and words, without files, for a screen that is built anew. */
    fun saved(): String = JSONArray().apply {
        drafts.forEach { (key, draft) -> put(JSONObject().put("request", key.first).put("question", key.second).put("selected", JSONArray(draft.selected)).putOpt("custom", draft.custom)) }
    }.toString()

    /** Takes over what was chosen or written before the request was here. A choice that is no longer offered is dropped. */
    fun adopt(request: PendingUserInput) {
        val before = request.itemOnlyId?.takeIf { it != request.requestId } ?: return
        for (question in request.questions) {
            val offered = question.options.map { it.answerValue() }
            val key = request.requestId to question.id
            drafts.remove(before to question.id)?.let { draft -> drafts.putIfAbsent(key, draft.copy(selected = draft.selected.filter { it in offered })) }
            attachments.remove(before to question.id)?.let { attachments.putIfAbsent(key, it) }
        }
    }

    private fun changed(requestId: String) { versions[requestId] = (versions[requestId] ?: 0) + 1 }
    fun version(requestId: String): Long = versions[requestId] ?: 0
    fun attachments(requestId: String, questionId: String): List<ComposerAttachment> = attachments[requestId to questionId].orEmpty()
    fun attachmentsFor(request: PendingUserInput): Map<String, List<ComposerAttachment>> =
        request.questions.filter { it.allowCustomAnswer }.mapNotNull { q ->
            attachments(request.requestId, q.id).takeIf { it.isNotEmpty() }?.let { q.id to it }
        }.toMap()
    fun addAttachments(request: PendingUserInput, questionId: String, added: List<ComposerAttachment>): Int {
        if (request.questions.none { it.id == questionId && it.allowCustomAnswer }) return added.size
        val count = attachments.filterKeys { it.first == request.requestId }.values.sumOf { it.size }
        val accepted = added.take((si.goat.mobile.features.threads.attach.COMPOSER_MAX_ATTACHMENTS - count).coerceAtLeast(0))
        if (accepted.isNotEmpty()) {
            val key = request.requestId to questionId
            attachments[key] = attachments[key].orEmpty() + accepted
            changed(request.requestId)
        }
        return added.size - accepted.size
    }
    fun removeAttachment(requestId: String, questionId: String, attachmentId: String) {
        val key = requestId to questionId
        val before = attachments[key].orEmpty()
        val after = before.filterNot { it.id == attachmentId }
        if (before != after) { attachments[key] = after; changed(requestId) }
    }
    fun clearIfUnchanged(requestId: String, version: Long) {
        if (version != version(requestId)) return
        drafts.keys.removeAll { it.first == requestId }
        attachments.keys.removeAll { it.first == requestId }
        changed(requestId)
    }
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
        changed(requestId)
    }
    fun changeUserInputCustomAnswer(requestId: String, questionId: String, answer: String) {
        val key = requestId to questionId
        drafts[key] = Draft(if (answer.isBlank()) drafts[key]?.selected.orEmpty() else emptyList(), answer)
        changed(requestId)
    }
    /** Selected option values of one question's draft (RN `userInputDraft.ts`). */
    fun selectedValues(requestId: String, questionId: String): List<String> =
        drafts[requestId to questionId]?.selected.orEmpty()

    /** Typed custom answer of one question's draft. */
    fun customAnswer(requestId: String, questionId: String, initialAnswer: String? = null): String =
        drafts[requestId to questionId]?.custom ?: initialAnswer.orEmpty()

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
                if (question.allowCustomAnswer && attachments(request.requestId, question.id).isNotEmpty()) {
                    result[question.id] = emptyList()
                    continue
                }
                if (question.required) return null
                continue
            }
            result[question.id] = answer
        }
        return result
    }

    companion object {
        fun restored(saved: String) = ThreadPendingRequestsState().apply {
            val rows = JSONArray(saved)
            for (i in 0 until rows.length()) {
                val row = rows.getJSONObject(i)
                val selected = row.getJSONArray("selected")
                drafts[row.getString("request") to row.getString("question")] = Draft(List(selected.length(), selected::getString), row.opt("custom") as? String)
            }
        }
    }
}
