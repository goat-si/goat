package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Path 5 Inbox & inline request resolution actions extracted from [LiveGoatCoreClient] to keep
 * every Kotlin file well under 600 lines.
 */
internal class LiveGoatCoreClientActions(
    private val runtime: LiveGoatCoreClientRuntime,
    private val bridge: NativeClientBridge,
    private val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val clockMs: () -> Long,
) {
    suspend fun respondToInboxItem(itemId: String, approve: Boolean): CoreActionResult {
        val meta = runtime.inboxResolutionMeta(itemId)
        val threadTarget = if (meta == null) runtime.threadRequestTarget(itemId) else null
        val fallbackScoped = workspaceFlow.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        val envId = meta?.environmentId?.ifBlank { null } ?: threadTarget?.first?.ifBlank { null } ?: fallbackScoped?.environmentId?.ifBlank { null }
        val rawThreadId = meta?.threadId?.takeIf { it.isNotEmpty() } ?: threadTarget?.second?.takeIf { it.isNotEmpty() } ?: fallbackScoped?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreActionResult.Rejected("Cannot resolve approval: thread context is unavailable.")
        val requestId = meta?.requestId?.takeIf { it.isNotEmpty() } ?: itemId
        val params = JSONObject().apply {
            put("threadId", rawThreadId); put("requestId", requestId); put("outcome", if (approve) "accept" else "decline")
        }
        return resolveRequestOrQueue(envId, rawThreadId, params)
    }

    suspend fun answerInboxQuestion(itemId: String, answer: String): CoreActionResult {
        val trimmed = answer.trim()
        if (trimmed.isEmpty()) return CoreActionResult.Rejected("Enter an answer before submitting.")
        val meta = runtime.inboxResolutionMeta(itemId)
        val threadTarget = if (meta == null) runtime.threadRequestTarget(itemId) else null
        val fallbackScoped = workspaceFlow.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        val envId = meta?.environmentId?.ifBlank { null } ?: threadTarget?.first?.ifBlank { null } ?: fallbackScoped?.environmentId?.ifBlank { null }
        val rawThreadId = meta?.threadId?.takeIf { it.isNotEmpty() } ?: threadTarget?.second?.takeIf { it.isNotEmpty() } ?: fallbackScoped?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreActionResult.Rejected("Cannot answer question: thread context is unavailable.")
        val requestId = meta?.requestId?.takeIf { it.isNotEmpty() } ?: itemId
        val matchedOptionId = meta?.options?.firstOrNull { (id, label) ->
            id.equals(trimmed, ignoreCase = true) || label.equals(trimmed, ignoreCase = true)
        }?.first
        val params = JSONObject().apply {
            put("threadId", rawThreadId)
            put("requestId", requestId)
            if (meta?.source == "decision" && matchedOptionId != null) {
                put("outcome", "decided")
                put("optionId", matchedOptionId)
                put("text", trimmed)
            } else {
                put("outcome", "answered")
                put("text", trimmed)
                if (!meta?.firstQuestionId.isNullOrBlank()) {
                    put("answers", JSONObject().apply { put(meta!!.firstQuestionId!!, trimmed) })
                }
            }
        }
        return resolveRequestOrQueue(envId, rawThreadId, params)
    }

    suspend fun respondToInlineApproval(threadId: String, approvalId: String, approve: Boolean): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("requestId", approvalId)
            put("outcome", if (approve) "accept" else "decline")
        }
        val result = resolveRequestOrQueue(scoped.environmentId.ifBlank { null }, scoped.threadId, params)
        if (result == CoreActionResult.Accepted) {
            val nextState = if (approve) InlineDecisionState.APPROVED else InlineDecisionState.DENIED
            updateThreadItems(scoped.compositeId) { item ->
                if (item.approval?.approvalId == approvalId) {
                    item.copy(approval = item.approval.copy(decisionState = nextState))
                } else {
                    item
                }
            }
        }
        return result
    }

    suspend fun answerInlineAsk(
        threadId: String,
        askId: String,
        answer: String,
        attachments: List<ComposerAttachment> = emptyList(),
    ): CoreActionResult {
        val trimmed = answer.trim()
        if (trimmed.isEmpty() && attachments.isEmpty()) {
            return CoreActionResult.Rejected("Select or type an answer first.")
        }
        val scoped = runtime.resolveScopedThreadId(threadId)
        val questionId = threadFlows[scoped.compositeId]?.value?.items
            ?.firstOrNull { it.ask?.askId == askId }?.ask?.questionId
            ?.takeIf { it.isNotBlank() }
            ?: runtime.frames.askQuestionId(askId)
            ?: askId
        val answerValue = trimmed.ifEmpty { attachments.joinToString(", ") { it.name } }
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("requestId", askId)
            put("outcome", "answered")
            put("text", answerValue)
            put("answers", JSONObject().apply { put(questionId, answerValue) })
        }
        val result = resolveRequestOrQueue(scoped.environmentId.ifBlank { null }, scoped.threadId, params)
        if (result == CoreActionResult.Accepted) {
            updateThreadItems(scoped.compositeId) { item ->
                if (item.ask?.askId == askId) item.copy(ask = item.ask.copy(selectedAnswer = answerValue)) else item
            }
        }
        return result
    }

    suspend fun dismissInlineAsk(threadId: String, askId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("requestId", askId)
            put("outcome", "cancel")
        }
        val result = resolveRequestOrQueue(scoped.environmentId.ifBlank { null }, scoped.threadId, params)
        if (result == CoreActionResult.Accepted) {
            updateThreadItems(scoped.compositeId) { item ->
                if (item.ask?.askId == askId) item.copy(ask = item.ask.copy(selectedAnswer = "Dismissed")) else item
            }
        }
        return result
    }

    suspend fun rpcToAction(envId: String?, method: String, params: JSONObject): CoreActionResult =
        when (val res = runtime.performCanonicalRpc(envId, method, params, UUID.randomUUID().toString())) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message)
        }

    suspend fun resolveRequestOrQueue(environmentId: String?, rawThreadId: String, params: JSONObject): CoreActionResult {
        val envId = environmentId ?: runtime.activeEnvironmentId.orEmpty()
        val cid = "crq-${UUID.randomUUID()}"
        if (envId.isNotEmpty() && !runtime.isConnected(envId)) {
            val outboxId = "approval-${UUID.randomUUID()}"
            val payload = JSONObject().apply { put("rpcMethod", LiveGoatCoreClient.METHOD_RESOLVE_REQUEST); put("params", params) }.toString()
            bridge.enqueueOutboxMessage(outboxId, cid, envId, rawThreadId, payload, clockMs(), NativeOutboxKind.OFFLINE_APPROVAL)
            return CoreActionResult.QueuedOffline(outboxId, "Queued offline approval; will deliver on reconnect.")
        }
        return rpcToAction(environmentId, LiveGoatCoreClient.METHOD_RESOLVE_REQUEST, params)
    }

    private fun updateThreadItems(scopedCompositeId: String, transform: (ThreadFeedItem) -> ThreadFeedItem) {
        threadFlows[scopedCompositeId]?.update { current ->
            current?.copy(items = current.items.map(transform))
        }
    }
}
