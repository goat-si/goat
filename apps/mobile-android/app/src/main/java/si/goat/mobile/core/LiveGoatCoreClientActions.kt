package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Path 4/5 composer, usage summary, Inbox & inline request resolution actions extracted from
 * [LiveGoatCoreClient] to keep every Kotlin file well under 600 lines.
 */
internal class LiveGoatCoreClientActions(
    private val runtime: LiveGoatCoreClientRuntime,
    private val bridge: NativeClientBridge,
    private val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val allHostsProvider: () -> List<PersistedPairedHost>,
    private val clockMs: () -> Long,
) {
    private val lastSyncedSelectionByThread = ConcurrentHashMap<String, ComposerSelection>()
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

    suspend fun sendMessageWithOptions(
        threadId: String,
        text: String,
        selection: ComposerSelection,
        attachments: List<ComposerAttachment>,
    ): CoreActionResult {
        if (text.isBlank() && attachments.isEmpty()) {
            return CoreActionResult.Rejected("Message text cannot be empty.")
        }
        val scoped = runtime.resolveScopedThreadId(threadId)
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        if (envId.isEmpty()) {
            return CoreActionResult.Unavailable("Pair a MacBook Pro host before sending messages.")
        }
        val encodedAttachments = if (attachments.isNotEmpty()) {
            val arr = JSONArray()
            for (attachment in attachments) {
                val wire = LiveGoatCoreClientUsageAndCatalog.encodeAttachmentWire(attachment)
                    ?: return CoreActionResult.Rejected(
                        "Attachment '${attachment.name}' is missing uploaded metadata and cannot be sent.",
                    )
                arr.put(wire)
            }
            arr
        } else {
            null
        }
        threadFlows.getOrPut(scoped.compositeId) {
            MutableStateFlow(runtime.defaultThreadSnapshot(scoped.compositeId))
        }.update { current ->
            (current ?: runtime.defaultThreadSnapshot(scoped.compositeId)).copy(
                composerSelection = selection,
                modelLabel = selection.modelLabel,
            )
        }
        val prevSynced = lastSyncedSelectionByThread[scoped.compositeId]
        val needsConfigSync = runtime.isConnected(envId) &&
            (selection != ComposerSelection() || prevSynced != null) &&
            prevSynced != selection
        if (needsConfigSync) {
            val changeParams = runtime.frames.usageAndCatalog.buildChangeThreadParams(envId, scoped.threadId, selection)
            val syncRes = runtime.performCanonicalRpc(envId, LiveGoatCoreClient.METHOD_CHANGE_THREAD, changeParams, UUID.randomUUID().toString())
            if (syncRes is CoreValueResult.Failure && !syncRes.isUnavailable) {
                return CoreActionResult.Rejected(syncRes.message)
            }
            if (syncRes is CoreValueResult.Success) {
                lastSyncedSelectionByThread[scoped.compositeId] = selection
            }
        }
        val entryId = "outbox-${UUID.randomUUID()}"
        val clientRequestId = "crq-${UUID.randomUUID()}"
        val payload = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("text", text.trim())
            put("mode", LiveGoatCoreClientProjections.mapComposerModeToInputMode(selection.mode))
            if (encodedAttachments != null) put("attachments", encodedAttachments)
        }
        bridge.enqueueOutboxMessage(
            entryId = entryId,
            clientRequestId = clientRequestId,
            environmentId = envId,
            threadId = scoped.threadId,
            payloadJson = payload.toString(),
            nowMs = clockMs(),
            kind = NativeOutboxKind.THREAD_MESSAGE,
        )
        runtime.refreshOutboxSnapshots()
        val attached = runtime.resolveAttachedSocket(envId)
            ?: return CoreActionResult.QueuedOffline(entryId, "Queued in offline outbox; will send when host reconnects.")
        return runtime.dispatchReadyOutbox(attached, targetClientRequestId = clientRequestId, targetEntryId = entryId)
    }

    suspend fun updateComposerSelection(threadId: String, selection: ComposerSelection): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        threadFlows.getOrPut(scoped.compositeId) {
            MutableStateFlow(runtime.defaultThreadSnapshot(scoped.compositeId))
        }.update { current ->
            (current ?: runtime.defaultThreadSnapshot(scoped.compositeId)).copy(
                composerSelection = selection,
                modelLabel = selection.modelLabel,
            )
        }
        if (envId.isNotEmpty() && runtime.isConnected(envId)) {
            val changeParams = runtime.frames.usageAndCatalog.buildChangeThreadParams(envId, scoped.threadId, selection)
            val res = runtime.performCanonicalRpc(envId, LiveGoatCoreClient.METHOD_CHANGE_THREAD, changeParams, UUID.randomUUID().toString())
            if (res is CoreValueResult.Failure && !res.isUnavailable) {
                return CoreActionResult.Rejected(res.message)
            }
            if (res is CoreValueResult.Success) {
                lastSyncedSelectionByThread[scoped.compositeId] = selection
            }
        }
        return CoreActionResult.Accepted
    }

    suspend fun loadUsageSummary(
        window: UsageWindowRequest,
        environmentIds: Set<String>?,
        refresh: Boolean,
    ): CoreValueResult<UsageSnapshotData> {
        val allHosts = allHostsProvider()
        if (allHosts.isEmpty()) {
            return CoreValueResult.Failure("Pair a host to view subscription usage.", isUnavailable = true)
        }
        val targets = if (environmentIds.isNullOrEmpty()) allHosts else allHosts.filter { it.environmentId in environmentIds }
        if (targets.isEmpty()) {
            return CoreValueResult.Failure("Selected host is not paired.", isUnavailable = true)
        }
        val connectedIds = targets.map { it.environmentId }.filter { runtime.isConnected(it) }.toSet()
        val fetchedLedgers = LinkedHashMap<String, JSONObject>()
        for (envId in connectedIds) {
            val params = JSONObject().apply { if (refresh) put("refresh", true) }
            val res = runtime.performCanonicalRpc(envId, LiveGoatCoreClient.METHOD_QUERY_USAGE, params, clientRequestId = null)
            if (res is CoreValueResult.Success) {
                runCatching { JSONObject(res.value) }.getOrNull()?.let { root ->
                    runtime.frames.usageAndCatalog.handleUsageFrame(envId, root)
                    val ledger = root.optJSONObject("usageLedger")
                        ?: root.optJSONObject("value")?.optJSONObject("usageLedger")
                        ?: root.optJSONObject("snapshot")
                    if (ledger != null) fetchedLedgers[envId] = ledger
                }
            }
        }
        val snapshot = runtime.frames.usageAndCatalog.buildUsageSnapshot(
            window = window,
            targetHosts = targets,
            connectedEnvIds = connectedIds,
            fetchedLedgers = fetchedLedgers,
        )
        if (connectedIds.isEmpty() && snapshot.environments.none { it.hasSummary }) {
            return CoreValueResult.Failure("Paired host is currently offline.", isUnavailable = false)
        }
        return CoreValueResult.Success(snapshot)
    }

    // Keep the mirrored #6558 request state in sync until request.resolved arrives.
    private suspend fun resolveThreadRequest(threadId: String, params: JSONObject): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val result = resolveRequestOrQueue(scoped.environmentId.ifBlank { null }, scoped.threadId, params)
        if (result == CoreActionResult.Accepted) {
            threadFlows[scoped.compositeId]?.update { current ->
                current?.let {
                    val updated = it.items.toMutableList()
                    LiveGoatCoreClientFeedParser.applyRequestResolution(params, updated)
                    it.copy(items = updated)
                }
            }
        }
        return result
    }

    suspend fun respondToApproval(
        threadId: String,
        requestId: String,
        decision: ProviderApprovalDecision,
    ): CoreActionResult = resolveThreadRequest(
        threadId, LiveRequestWire.approval(runtime.resolveScopedThreadId(threadId).threadId, requestId, decision),
    )

    suspend fun submitUserInput(
        threadId: String, requestId: String, answers: Map<String, List<String>>,
        attachmentsByQuestionId: Map<String, List<ComposerAttachment>> = emptyMap(),
    ): CoreActionResult {
        if (LiveRequestWire.hasAttachments(attachmentsByQuestionId)) {
            // ResolveRequest in client_frame_thread_lifecycle.rs has no attachment metadata field.
            return CoreActionResult.Rejected(
                "Files can't be attached to an answer yet. Answer without the file, " +
                    "then send the file as a normal message in this thread.",
            )
        }
        return resolveThreadRequest(
            threadId, LiveRequestWire.answers(runtime.resolveScopedThreadId(threadId).threadId, requestId, answers),
        )
    }

    suspend fun dismissUserInput(threadId: String, requestId: String): CoreActionResult =
        resolveThreadRequest(threadId, LiveRequestWire.dismiss(runtime.resolveScopedThreadId(threadId).threadId, requestId))

    private fun updateThreadItems(scopedCompositeId: String, transform: (ThreadFeedItem) -> ThreadFeedItem) {
        threadFlows[scopedCompositeId]?.update { current ->
            current?.copy(items = current.items.map(transform))
        }
    }
}
