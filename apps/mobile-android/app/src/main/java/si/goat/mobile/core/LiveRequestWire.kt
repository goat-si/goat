package si.goat.mobile.core

import org.json.JSONArray
import org.json.JSONObject

internal object LiveRequestWire {
    private fun base(threadId: String, requestId: String, outcome: String) = JSONObject().apply {
        put("threadId", threadId)
        put("requestId", requestId)
        put("outcome", outcome)
    }

    fun approval(threadId: String, requestId: String, decision: ProviderApprovalDecision): JSONObject =
        base(threadId, requestId, when (decision) {
            ProviderApprovalDecision.ACCEPT -> "accept"
            ProviderApprovalDecision.ACCEPT_FOR_SESSION -> "acceptForSession"
            ProviderApprovalDecision.DECLINE -> "decline"
            ProviderApprovalDecision.CANCEL -> "cancel"
        })

    fun answers(threadId: String, requestId: String, answers: Map<String, List<String>>): JSONObject =
        base(threadId, requestId, "answered").apply {
            put("answers", JSONObject().apply {
                answers.forEach { (questionId, values) -> put(questionId, JSONArray(values)) }
            })
        }

    fun dismiss(threadId: String, requestId: String): JSONObject = base(threadId, requestId, "cancel")

    fun hasAttachments(attachments: Map<String, List<ComposerAttachment>>): Boolean =
        attachments.values.any { it.isNotEmpty() }
}
