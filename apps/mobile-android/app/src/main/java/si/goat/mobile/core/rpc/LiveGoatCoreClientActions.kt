package si.goat.mobile.core.rpc

import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.core.ffi.RustComposerSendPath
import si.goat.mobile.core.transport.LiveSideChats
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.detail.REQUEST_NOT_FOUND_REASON
import si.goat.mobile.features.threads.asRequest
import si.goat.mobile.features.threads.isMyAnswerInLog
import si.goat.mobile.features.threads.openQuestions
import si.goat.mobile.features.threads.answeredWith
import si.goat.mobile.features.threads.answeredInWords
import si.goat.mobile.features.threads.RequestAnswer
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.withLock
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.features.threads.ChatApprovalBinding
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ComposerContextWire
import si.goat.mobile.features.threads.detail.ComposerContextWireContext
import si.goat.mobile.features.threads.detail.ComposerDispatchMode
import si.goat.mobile.features.threads.detail.ComposerDispatchModeContext
import si.goat.mobile.features.threads.detail.SentRequests
import si.goat.mobile.features.threads.detail.ThreadDraftHandOver
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.core.models.WorkspaceSnapshot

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
    private val uploader: ((String) -> LiveAttachmentUpload)? = null,
    private val onAttachmentBoundToLogicalEnv: ((logicalEnvId: String, transportEnvId: String, rawThreadId: String, attachmentId: String) -> Unit)? = null,
    private val answerAttachmentError: () -> String = { "Files can't be attached to an answer yet. Answer without the file, then send the file as a normal message in this thread." },
) {
    val sideChats = LiveSideChats(runtime)
    private val resolutionKeys = StableResolutionRequestKeys()

    init {
        runtime.outboxSync.attachmentUploader = uploader
        runtime.outboxSync.onAttachmentBoundToLogicalEnv = onAttachmentBoundToLogicalEnv
    }
    /** Answers a request that only its thread shows. An id that several computers or threads use says nothing about which one is meant. */
    suspend fun respondToThreadRequest(requestId: String, outcome: String, content: JSONObject.() -> Unit = {}): CoreActionResult {
        val (environmentId, rawThreadId) = runtime.threadRequestTarget(requestId)
            ?: return CoreActionResult.Rejected("Cannot resolve the request: thread context is unavailable.")
        val params = JSONObject().put("threadId", rawThreadId).put("requestId", requestId).put("outcome", outcome).apply(content)
        return resolveRequestOrQueue(environmentId.ifBlank { null }, rawThreadId, params)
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
        /** Known to be no decision, which takes only words. */
        isQuestion: Boolean = false,
        listed: UserInputQuestion? = null,
    ): CoreActionResult {
        val trimmed = answer.trim()
        if (attachments.isNotEmpty()) return CoreActionResult.Rejected(answerAttachmentError())
        if (trimmed.isEmpty()) {
            return CoreActionResult.Rejected("Select or type an answer first.")
        }
        val scoped = runtime.resolveScopedThreadId(threadId)
        val ask = threadFlows[scoped.compositeId]?.value?.items?.firstOrNull { it.ask?.askId == askId }?.ask
        val request = ask?.asRequest() ?: threadFlows[scoped.compositeId]?.value?.pendingUserInputs?.firstOrNull { it.requestId == askId }
            ?: listed?.takeIf { isQuestion && it.id != askId }?.let { PendingUserInput(askId, listOf(it)) }
        val answer = request?.answeredInWords(trimmed) ?: run {
            // The thread is not loaded. An engine takes an answer under a wrong id as none given.
            val questionId = runtime.frames.askQuestionId(askId)?.takeIf { it != askId }
            when {
                questionId != null -> RequestAnswer.ByQuestion(mapOf(questionId to InboxQuestionAnswer.Single(trimmed)))
                isQuestion -> RequestAnswer.ToSummary(askId, trimmed)
                else -> RequestAnswer.Words(trimmed)
            }
        }
        val params = LiveRequestWire.answer(scoped.threadId, askId, answer)
        val result = settled(scoped.compositeId, params, resolveRequestOrQueue(scoped.environmentId.ifBlank { null }, scoped.threadId, params))
        if (result == CoreActionResult.Accepted) {
            updateThreadItems(scoped.compositeId) { item ->
                if (item.ask?.askId == askId && item.ask.selectedAnswer == null) item.copy(ask = item.ask.copy(selectedAnswer = (answer as? RequestAnswer.Option)?.id ?: trimmed)) else item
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
        val result = settled(scoped.compositeId, params, resolveRequestOrQueue(scoped.environmentId.ifBlank { null }, scoped.threadId, params))
        if (result == CoreActionResult.Accepted) {
            updateThreadItems(scoped.compositeId) { item ->
                if (item.ask?.askId == askId && item.ask.selectedAnswer == null) item.copy(ask = item.ask.copy(selectedAnswer = LiveGoatCoreClientFeedParser.DISMISSED, isWithdrawn = true)) else item
            }
        }
        return result
    }

    suspend fun rpcToAction(envId: String?, method: String, params: JSONObject, clientRequestId: String? = null): CoreActionResult =
        when (val res = runtime.performRoutedRpc(envId, method, params, clientRequestId ?: UUID.randomUUID().toString())) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> if (res.isUnavailable) {
                CoreActionResult.Unavailable(res.message)
            } else {
                CoreActionResult.Rejected(res.message, reason = res.errorCode)
            }
        }

    suspend fun resolveRequestOrQueue(
        environmentId: String?, rawThreadId: String, params: JSONObject, cid: String? = null,
    ): CoreActionResult {
        val (resolvedTransport, inferredMachine) = if (params.has("machine")) {
            environmentId to null
        } else {
            runtime.resolveTransportAndMachine(environmentId)
        }
        val wireParams = if (inferredMachine != null && !params.has("machine")) {
            JSONObject(params.toString()).put("machine", inferredMachine)
        } else {
            params
        }
        val envId = resolvedTransport ?: runtime.activeEnvironmentId.orEmpty()
        val effectiveCid = cid ?: resolutionKeys.keyFor(envId, rawThreadId, wireParams)
        if (envId.isNotEmpty() && !runtime.isConnected(envId)) {
            val outboxId = "approval-$effectiveCid"
            val payload = JSONObject().apply { put("rpcMethod", LiveGoatCoreClient.METHOD_RESOLVE_REQUEST); put("params", wireParams) }.toString()
            val saved = bridge.enqueueOutboxMessage(outboxId, effectiveCid, envId, rawThreadId, payload, clockMs(), NativeOutboxKind.OFFLINE_APPROVAL)
            if (saved && cid == null) resolutionKeys.settle(envId, rawThreadId, wireParams)
            return runtime.queuedAnswer(saved, outboxId, envId, rawThreadId, wireParams)
        }
        val result = rpcToAction(resolvedTransport, LiveGoatCoreClient.METHOD_RESOLVE_REQUEST, wireParams, effectiveCid)
        if (cid == null && (result == CoreActionResult.Accepted || (result is CoreActionResult.Rejected && !StableResolutionRequestKeys.isAmbiguousRejectionReason(result.reason)))) {
            resolutionKeys.settle(envId, rawThreadId, wireParams)
        }
        return result
    }

    suspend fun sendMessageWithOptions(
        threadId: String,
        text: String,
        selection: ComposerSelection,
        attachments: List<ComposerAttachment>,
        dispatchMode: ComposerDispatchMode? = null,
    ): CoreActionResult {
        if (text.isBlank() && attachments.isEmpty()) {
            return CoreActionResult.Rejected("Message text cannot be empty.")
        }
        val scoped = runtime.resolveScopedThreadId(threadId)
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        if (envId.isEmpty()) {
            return CoreActionResult.Unavailable("Pair a MacBook Pro host before sending messages.")
        }
        val (resolvedTransport, machineRef) = runtime.resolveTransportAndMachine(envId)
        val transportEnvId = resolvedTransport ?: envId
        val remoteMachine = machineRef?.let {
            it.optString("nodeId", "").trim().takeIf(String::isNotEmpty)?.let { nid ->
                nid to it.optString("name", nid).ifBlank { nid }
            }
        }
        val current = runtime.frames.threadModels.current(scoped.compositeId)
        // An ordinary send leaves the host's model and options alone. An explicit change
        // travels with its message so a disconnect cannot turn it into an unconfigured send.
        val isRemotePeer = machineRef != null || (envId.isNotBlank() && envId != transportEnvId)
        val wireNodeId = remoteMachine?.first ?: runtime.frames.remoteCardWireNodeId(envId)
        val change = if (selection == ComposerSelection() || (selection == current && runtime.isConnected(envId))) {
            null
        } else {
            runtime.frames.usageAndCatalog.buildChangeThreadParams(
                environmentId = envId,
                rawThreadId = scoped.threadId,
                selection = selection,
                current = current,
                fallbackEnvId = if (isRemotePeer) wireNodeId else transportEnvId,
            )?.apply {
                machineRef?.let { put("machine", JSONObject(it.toString())) }
            } ?: return CoreActionResult.Rejected("Choose an available model on this computer.")
        }
        var encodedAttachments: JSONArray? = null
        var pendingOfflineAttachments: JSONArray? = null
        if (attachments.isNotEmpty()) {
            if (uploader == null && attachments.any { it.uriString != null }) {
                return CoreActionResult.Unavailable("Connect this computer before sending attachments.")
            }
            // The message is saved with the files on this phone, connected or not. It shows at once, and the outbox uploads them.
            when (val saved = OutboxAttachmentUploadHelper.encodeOfflineAttachments(attachments)) {
                is CoreValueResult.Failure -> return CoreActionResult.Rejected(saved.message)
                is CoreValueResult.Success -> {
                    if (saved.value.uploadedWire.length() > 0) encodedAttachments = saved.value.uploadedWire
                    if (saved.value.pendingLocal.length() > 0) pendingOfflineAttachments = saved.value.pendingLocal
                }
            }
        }
        val entryId = "outbox-${UUID.randomUUID()}"
        val clientRequestId = "crq-${UUID.randomUUID()}"
        val targetNodeId = remoteMachine?.first ?: transportEnvId
        val expectedPoolOwner = resolveExpectedPoolOwnerForBotThread(
            scopedCompositeId = scoped.compositeId,
            rawThreadId = scoped.threadId,
            transportEnvId = transportEnvId,
            targetNodeId = targetNodeId,
        )
        val effectiveDispatchMode = dispatchMode ?: currentCoroutineContext()[ComposerDispatchModeContext]?.dispatchMode
        val inputMode = effectiveDispatchMode?.wireInputMode ?: LiveGoatCoreClientProjections.mapComposerModeToInputMode(selection.mode)
        val picked = currentCoroutineContext()[ComposerContextWireContext]?.records.orEmpty()
        val preparedWire = ComposerContextWire.prepare(text.trim(), picked, RustComposerSendPath.SEND_INPUT, targetNodeId)
            ?: return CoreActionResult.Rejected(ComposerContextWire.REFUSED)
        val quote = currentQuote()
        val payload = JSONObject().apply {
            put("threadId", scoped.threadId); put("text", preparedWire.text); put("mode", inputMode)
            QuotedReplies.outgoing(quote, preparedWire.text)?.let { put(QuotedReplies.FIELD, it) }
            if (encodedAttachments != null) put("attachments", encodedAttachments)
            if (preparedWire.contextRecords.length() > 0) put("contextRecords", preparedWire.contextRecords)
            remoteMachine?.let { (nodeId, name) -> put("machine", JSONObject().put("nodeId", nodeId).put("name", name)) }
            expectedPoolOwner?.let { put("expectedPoolOwner", it) }
        }
        val queued = if (change == null && pendingOfflineAttachments == null) {
            payload
        } else {
            JSONObject().put("params", payload).apply {
                change?.let { put("changeThread", it) }
                pendingOfflineAttachments?.let { put(OutboxAttachmentUploadHelper.KEY_PENDING_ATTACHMENTS, it) }
            }
        }
        val saved = bridge.enqueueOutboxMessage(
            entryId = entryId,
            clientRequestId = clientRequestId,
            environmentId = transportEnvId,
            threadId = scoped.threadId,
            payloadJson = queued.toString(),
            nowMs = clockMs(),
            kind = NativeOutboxKind.THREAD_MESSAGE,
        )
        if (!saved) return CoreActionResult.Rejected("Could not save the message.")
        SentRequests.note(clientRequestId)
        // A message sent before the first page has a thread to show in, too.
        threadFlows.getOrPut(scoped.compositeId) { MutableStateFlow(null) }.update { it ?: runtime.outboxSync.defaultThreadSnapshot(scoped.compositeId) }
        // Before the composer lets go of the text, so the message is always in one of the two places.
        runtime.refreshOutboxSnapshots()
        currentCoroutineContext()[ThreadDraftHandOver]?.onOutboxAccepted(releasesComposer = pendingOfflineAttachments != null)
        return runtime.deliverSavedMessage(transportEnvId, clientRequestId, entryId, scoped.compositeId)
    }

    suspend fun respondToResend(threadId: String, requestId: String, resend: Boolean): CoreActionResult {
        val cleanReqId = requestId.trim()
        if (cleanReqId.isEmpty()) return CoreActionResult.Rejected("Missing resend request ID.")
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("requestId", cleanReqId)
            .put("outcome", if (resend) "resend" else "dropped")
        val result = resolveRequestOrQueue(scoped.environmentId.ifBlank { null }, scoped.threadId, params)
        if (result == CoreActionResult.Accepted || result is CoreActionResult.QueuedOffline) {
            threadFlows[scoped.compositeId]?.update { current ->
                current?.copy(pendingResends = current.pendingResends.filterNot { it.requestId == cleanReqId })
            }
        }
        return result
    }

    suspend fun updateComposerSelection(threadId: String, selection: ComposerSelection): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        if (envId.isEmpty() || !runtime.isConnected(envId)) {
            return CoreActionResult.Unavailable("Connect this computer before changing the model.")
        }
        val (resolvedTransport, machineRef) = runtime.resolveTransportAndMachine(envId)
        val transportEnvId = resolvedTransport ?: envId
        val isRemotePeer = machineRef != null || envId != transportEnvId
        val wireNodeId = machineRef?.optString("nodeId", "")?.trim()?.takeIf { it.isNotEmpty() }
            ?: runtime.frames.remoteCardWireNodeId(envId)
        val models = runtime.frames.threadModels
        return models.delivery(transportEnvId).withLock {
            val params = runtime.frames.usageAndCatalog.buildChangeThreadParams(
                environmentId = envId,
                rawThreadId = scoped.threadId,
                selection = selection,
                current = models.current(scoped.compositeId),
                fallbackEnvId = if (isRemotePeer) wireNodeId else transportEnvId,
            )?.apply { machineRef?.let { put("machine", JSONObject(it.toString())) } }
            if (params == null || params.length() <= 1) return@withLock CoreActionResult.Rejected("Choose an available model on this computer.")
            val resolvedInstanceId = params.optJSONObject("modelSelection")?.optString("instanceId", "")?.takeIf { it.isNotBlank() }
            val optimistic = selection.copy(providerInstanceId = resolvedInstanceId ?: selection.providerInstanceId)
            val token = models.beginLocalSwitch(scoped.compositeId, optimistic)
            try {
                val result = rpcToAction(transportEnvId, LiveGoatCoreClient.METHOD_CHANGE_THREAD, params)
                if (result == CoreActionResult.Accepted) {
                    models.confirmLocalSwitch(scoped.compositeId, token, params)
                } else {
                    models.rollbackLocalSwitch(scoped.compositeId, token)
                }
                result
            } catch (error: Throwable) {
                models.rollbackLocalSwitch(scoped.compositeId, token)
                throw error
            }
        }
    }

    private fun resolveExpectedPoolOwnerForBotThread(
        scopedCompositeId: String,
        rawThreadId: String,
        transportEnvId: String,
        targetNodeId: String,
    ): JSONObject? {
        val summary = workspaceFlow.value.threads.firstOrNull { it.id == scopedCompositeId }
        val knownBotInRoster = runtime.frames.botRoster.machines.value[targetNodeId]?.profiles?.values?.any { prof ->
            prof.session == rawThreadId || prof.chatTabs.any { it.threadId == rawThreadId }
        } == true
        val isBotThread = !summary?.botId.isNullOrBlank() || knownBotInRoster
        if (!isBotThread) return null
        val owner = runtime.frames.fleetState.hostStatus(transportEnvId)?.poolOwner
            ?: runtime.frames.fleetState.hostStatus(targetNodeId)?.poolOwner
            ?: return null
        if (!owner.isReady || owner.nodeId != targetNodeId) return null
        return owner.toExpectedPoolOwnerJson()
    }

    // ---- S2-04 / S2-09: Extended host-backed thread actions ----

    suspend fun clearThreadSession(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return rpcToAction(
            scoped.environmentId.ifBlank { null },
            "clear_session",
            JSONObject().put("threadId", scoped.threadId),
        )
    }

    suspend fun createSideChat(threadId: String, prompt: String?): Pair<CoreActionResult, String?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val rawPrompt = prompt?.trim()?.takeIf { it.isNotEmpty() }
        val trackedRecords = currentCoroutineContext()[ComposerContextWireContext]?.records.orEmpty()
        val prepared = rawPrompt?.let {
            ComposerContextWire.prepare(it, trackedRecords, RustComposerSendPath.CREATE_SIDE_CHAT, scoped.environmentId.ifBlank { null })
                ?: return CoreActionResult.Rejected(ComposerContextWire.REFUSED) to null
        }
        val params = JSONObject().put("threadId", scoped.threadId).apply {
            prepared?.let {
                put("prompt", it.text)
                if (it.contextRecords.length() > 0) put("contextRecords", it.contextRecords)
            }
        }
        return when (val res = runtime.performRoutedRpc(scoped.environmentId.ifBlank { null }, "create_side_chat", params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> (if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message, reason = res.errorCode)) to null
            is CoreValueResult.Success -> {
                val createdId = runCatching {
                    val obj = JSONObject(res.value)
                    obj.optString("threadId", "").ifBlank { obj.optJSONObject("thread")?.optString("id", "").orEmpty() }
                }.getOrDefault("")
                val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
                if (createdId.isNotEmpty()) sideChats.opened(HostScopedThreadId(envId, scoped.threadId), createdId)
                CoreActionResult.Accepted to createdId.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.format(envId, it) }
            }
        }
    }

    suspend fun rewindThreadBranch(
        threadId: String,
        targetRunId: String,
        newText: String? = null,
        clientRequestId: String? = null,
    ): CoreActionResult {
        val cleanRunId = targetRunId.trim()
        if (cleanRunId.isEmpty()) return CoreActionResult.Rejected("Target run ID is required.")
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("targetRunId", cleanRunId)
            .apply { newText?.takeIf { it.isNotBlank() }?.let { put("newText", it.trim()) } }
        return rpcToAction(scoped.environmentId.ifBlank { null }, "rewind_branch", params, clientRequestId)
    }

    suspend fun switchThreadBranch(threadId: String, targetRunId: String): CoreActionResult {
        val cleanRunId = targetRunId.trim()
        if (cleanRunId.isEmpty()) return CoreActionResult.Rejected("Target run ID is required.")
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("targetRunId", cleanRunId)
        return rpcToAction(scoped.environmentId.ifBlank { null }, "switch_branch", params)
    }

    suspend fun preCompactForkThread(threadId: String): Pair<CoreActionResult, String?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId)
        return when (val res = runtime.performRoutedRpc(scoped.environmentId.ifBlank { null }, "pre_compact_fork", params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> (if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message, reason = res.errorCode)) to null
            is CoreValueResult.Success -> {
                val createdId = runCatching { JSONObject(res.value).optString("threadId", "") }.getOrDefault("")
                val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
                val composite = createdId.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.format(envId, it) }
                CoreActionResult.Accepted to composite
            }
        }
    }

    suspend fun sendChatApproval(
        threadId: String,
        text: String,
        binding: ChatApprovalBinding,
    ): CoreActionResult {
        val cleanText = text.trim()
        if (cleanText.isEmpty() || binding.requestId.isBlank() || binding.approvalContentHash.isBlank()) {
            return CoreActionResult.Rejected("Chat approval text and binding are required.")
        }
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("text", cleanText)
            .put(
                "chatApprovalBinding",
                JSONObject()
                    .put("requestId", binding.requestId)
                    .put("approvalContentHash", binding.approvalContentHash)
                    .put("cardRevision", binding.cardRevision)
                    .put("expiresAtMs", binding.expiresAtMs),
            )
        return rpcToAction(scoped.environmentId.ifBlank { null }, "send_chat_approval", params)
    }

    suspend fun stopStalledWork(workerThreadId: String, runId: String, lastActivityAt: String): CoreActionResult {
        val cleanRunId = runId.trim(); val cleanLastActivity = lastActivityAt.trim()
        if (cleanRunId.isEmpty() || cleanLastActivity.isEmpty()) return CoreActionResult.Rejected("Stalled worker runId and lastActivityAt are required.")
        val scoped = runtime.resolveScopedThreadId(workerThreadId)
        val params = JSONObject().put("threadId", scoped.threadId).put("runId", cleanRunId).put("lastActivityAt", cleanLastActivity)
        return rpcToAction(scoped.environmentId.ifBlank { null }, "work_stall_stop", params)
    }

    suspend fun waitOnStalledWork(workerThreadId: String, runId: String, lastActivityAt: String): CoreActionResult {
        val cleanRunId = runId.trim(); val cleanLastActivity = lastActivityAt.trim()
        if (cleanRunId.isEmpty() || cleanLastActivity.isEmpty()) return CoreActionResult.Rejected("Stalled worker runId and lastActivityAt are required.")
        val scoped = runtime.resolveScopedThreadId(workerThreadId)
        val params = JSONObject().put("threadId", scoped.threadId).put("runId", cleanRunId).put("lastActivityAt", cleanLastActivity)
        return rpcToAction(scoped.environmentId.ifBlank { null }, "work_stall_wait", params)
    }

    suspend fun editQueuedInput(threadId: String, inputId: String, text: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("inputId", inputId)
            .put("text", text.trim())
        return rpcToAction(scoped.environmentId.ifBlank { null }, "edit_queued", params)
    }

    suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("inputIds", JSONArray(inputIds))
        return rpcToAction(scoped.environmentId.ifBlank { null }, "reorder_queued", params)
    }

    suspend fun promoteQueuedToSteer(threadId: String, inputId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("inputId", inputId)
        return rpcToAction(scoped.environmentId.ifBlank { null }, "promote_to_steer", params)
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

    /** The log knows best. Mine counts when it has the same answer, and when somebody answered first the log's answer stays and is said. */
    private fun settled(threadKey: String, params: JSONObject, sent: CoreActionResult): CoreActionResult =
        if (sent == CoreActionResult.Accepted || sent is CoreActionResult.QueuedOffline) sent
        else when (threadFlows[threadKey]?.value.isMyAnswerInLog(params.optString("requestId"), params)) {
            true -> CoreActionResult.Accepted
            false -> CoreActionResult.Rejected(runtime.alreadyAnsweredError(), reason = "already_answered")
            null -> sent
        }

    // Keep the mirrored #6558 request state in sync until request.resolved arrives.
    private suspend fun resolveThreadRequest(threadId: String, params: JSONObject): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val resolvedId = params.optString("requestId", "").trim()
        val result = settled(scoped.compositeId, params, resolveRequestOrQueue(scoped.environmentId.ifBlank { null }, scoped.threadId, params))
        if (result == CoreActionResult.Accepted) {
            threadFlows[scoped.compositeId]?.update { current ->
                current?.let {
                    val updated = it.items.toMutableList()
                    if (it.isMyAnswerInLog(resolvedId, params) == null) LiveGoatCoreClientFeedParser.applyRequestResolution(params, updated)
                    it.copy(
                        items = updated,
                        pendingApprovals = if (resolvedId.isEmpty()) it.pendingApprovals else it.pendingApprovals.filterNot { a -> a.requestId == resolvedId },
                        pendingUserInputs = if (resolvedId.isEmpty()) it.pendingUserInputs else it.pendingUserInputs.filterNot { q -> q.requestId == resolvedId },
                    )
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
        val scoped = runtime.resolveScopedThreadId(threadId)
        val request = threadFlows[scoped.compositeId]?.value?.openQuestions()?.firstOrNull { it.requestId == requestId && !it.isItemOnly }
            ?: return CoreActionResult.Rejected("This question is no longer open.", reason = REQUEST_NOT_FOUND_REASON)
        return resolveThreadRequest(threadId, LiveRequestWire.answer(scoped.threadId, requestId, request.answeredWith(answers)))
    }

    suspend fun dismissUserInput(threadId: String, requestId: String): CoreActionResult =
        resolveThreadRequest(threadId, LiveRequestWire.dismiss(runtime.resolveScopedThreadId(threadId).threadId, requestId))

    suspend fun createThread(title: String?, botId: String?): Pair<CoreActionResult, String?> {
        val params = JSONObject().apply {
            put("kind", if (!botId.isNullOrBlank()) "bot" else "user")
            if (!title.isNullOrBlank()) put("title", title.trim())
            if (!botId.isNullOrBlank()) put("botId", botId)
        }
        return when (val res = runtime.performCanonicalRpc(null, LiveGoatCoreClient.METHOD_START_THREAD, params, UUID.randomUUID().toString())) {
            is CoreValueResult.Failure -> CoreActionResult.Unavailable(res.message) to null
            is CoreValueResult.Success -> {
                val createdId = runCatching { JSONObject(res.value).optString("threadId", "") }.getOrDefault("")
                val scopedId = createdId.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.format(runtime.activeEnvironmentId, it) }
                CoreActionResult.Accepted to scopedId
            }
        }
    }

    suspend fun toggleThreadPin(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val pinned = workspaceFlow.value.threads.firstOrNull { it.id == scoped.compositeId }?.isPinned == true
        val method = if (pinned) LiveGoatCoreClient.METHOD_UNPIN_THREAD else LiveGoatCoreClient.METHOD_PIN_THREAD
        return rpcToAction(scoped.environmentId.ifBlank { null }, method, JSONObject().put("threadId", scoped.threadId))
    }

    suspend fun setThreadArchived(threadId: String, archived: Boolean): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return rpcToAction(
            scoped.environmentId.ifBlank { null },
            LiveGoatCoreClient.METHOD_ARCHIVE_THREAD,
            JSONObject().put("threadId", scoped.threadId).put("archived", archived),
        )
    }

    suspend fun loadMoreThreads(): CoreActionResult {
        val attached = runtime.resolveAttachedSocket(null)
            ?: return CoreActionResult.Unavailable("No paired host is connected.")
        if (!runtime.loadNextCardPage(environmentId = null, projectKey = null)) runtime.paintHotShellFromCache()
        return if (attached.socketId.isNotBlank()) CoreActionResult.Accepted else CoreActionResult.Unavailable("Host is not connected.")
    }

    suspend fun snoozeInboxItem(itemId: String, durationLabel: String): CoreActionResult {
        val scoped = workspaceFlow.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        val rawThreadId = scoped?.threadId?.takeIf { it.isNotEmpty() } ?: itemId
        val snoozedUntil = LiveGoatCoreClientProjections.parseRfc3339Ms(durationLabel)?.let {
            LiveGoatCoreClientProjections.formatRfc3339Utc(it)
        } ?: LiveGoatCoreClientProjections.formatRfc3339Utc(
            clockMs() + LiveGoatCoreClientProjections.parseSnoozeDurationMs(durationLabel),
        )
        return rpcToAction(
            scoped?.environmentId?.ifBlank { null },
            LiveGoatCoreClient.METHOD_SNOOZE_THREAD,
            JSONObject().put("threadId", rawThreadId).put("snoozedUntil", snoozedUntil),
        )
    }

    suspend fun unsnoozeInboxItem(itemId: String): CoreActionResult {
        val scoped = workspaceFlow.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        return rpcToAction(
            scoped?.environmentId?.ifBlank { null },
            LiveGoatCoreClient.METHOD_UNSNOOZE_THREAD,
            JSONObject().put("threadId", scoped?.threadId?.takeIf { it.isNotEmpty() } ?: itemId),
        )
    }

    suspend fun markInboxItemRead(itemId: String): CoreActionResult {
        val scoped = workspaceFlow.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        val rawThreadId = scoped?.threadId?.takeIf { it.isNotEmpty() } ?: itemId
        val seqKey = scoped?.compositeId ?: HostScopedThreadId.format(runtime.activeEnvironmentId, rawThreadId)
        return rpcToAction(
            scoped?.environmentId?.ifBlank { null },
            LiveGoatCoreClient.METHOD_MARK_READ,
            JSONObject().put("threadId", rawThreadId).put("seq", runtime.latestSeqForThread(seqKey)),
        )
    }

    suspend fun markAllInboxRead(): CoreActionResult {
        workspaceFlow.value.inboxItems.filter { !it.isRead }.forEach { markInboxItemRead(it.id) }
        return CoreActionResult.Accepted
    }

    suspend fun stopThreadRun(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return rpcToAction(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_STOP_THREAD, JSONObject().put("threadId", scoped.threadId))
    }

    /**
     * Dispatches `orchestration_change` `{ op: "force_stop", input: ThreadForceStopInput }`
     * (`crates/goat2-contracts/src/thread_group.rs:355-395`) to hard-stop a stuck run.
     */
    suspend fun forceStopThreadRun(
        threadId: String,
        runId: String? = null,
        reason: String? = null,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        val route = runtime.resolveRouteTarget(envId.ifBlank { null })
        val transportEnv = route?.transportEnvironmentId ?: envId.ifBlank { null }
        val clientRequestId = "crq-${UUID.randomUUID()}"
        val params = buildForceStopOrchestrationParams(
            scoped.threadId, runId, reason, route?.remoteMachine?.first, clientRequestId,
        )
        return when (val res = runtime.performCanonicalRpc(transportEnv, METHOD_ORCHESTRATION_CHANGE, params, clientRequestId)) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message, reason = res.errorCode)
        }
    }

    companion object {
        const val METHOD_ORCHESTRATION_CHANGE: String = "orchestration_change"

        /** Builds the canonical `orchestration_change` `force_stop` wire params. */
        fun buildForceStopOrchestrationParams(
            rawThreadId: String,
            runId: String? = null,
            reason: String? = null,
            remoteHostNodeId: String? = null,
            clientRequestId: String? = null,
        ): JSONObject {
            val input = JSONObject().put("threadId", rawThreadId)
            remoteHostNodeId?.trim()?.takeIf { it.isNotEmpty() }?.let { input.put("host", it) }
            runId?.trim()?.takeIf { it.isNotEmpty() }?.let { input.put("runId", it) }
            reason?.trim()?.takeIf { it.isNotEmpty() }?.let { input.put("reason", it.take(500)) }
            clientRequestId?.trim()?.takeIf { it.isNotEmpty() }?.let { input.put("clientRequestId", it) }
            return JSONObject().put("request", JSONObject().put("op", "force_stop").put("input", input))
        }
    }

    suspend fun retryOutboxItem(threadId: String, outboxId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        bridge.retryOutboxEntry(outboxId, clockMs())
        runtime.refreshOutboxSnapshots()
        val carrier = bridge.listOutboxEntries(null).firstOrNull { it.entryId == outboxId }?.environmentId // Only this computer can send it.
            ?: runtime.resolveRouteTarget(scoped.environmentId.ifBlank { null })?.transportEnvironmentId ?: scoped.environmentId.ifBlank { null }
        return runtime.deliverSavedMessage(carrier, clientRequestId = null, outboxId, scoped.compositeId)
    }

    suspend fun cancelOutboxItem(threadId: String, outboxId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        if (si.goat.mobile.features.threads.detail.ThreadControlCoordinator.isServerQueuedInputId(outboxId)) {
            if (envId.isEmpty() || !runtime.isConnected(envId)) {
                return CoreActionResult.Unavailable("Connect this computer before cancelling a queued message.")
            }
            val params = JSONObject().put("threadId", scoped.threadId).put("inputId", outboxId)
            val result = rpcToAction(envId, LiveGoatCoreClient.METHOD_CANCEL_QUEUED, params)
            val gone = result == CoreActionResult.Accepted || (result is CoreActionResult.Rejected &&
                (result.reason.equals("not_found", ignoreCase = true) || result.message.contains("not_found", ignoreCase = true)))
            if (gone) {
                si.goat.mobile.features.threads.ServerQueueAndHoldStore.removeServerQueuedInput(scoped.compositeId, outboxId)
                runtime.refreshOutboxSnapshots()
                return CoreActionResult.Accepted
            }
            return result
        }
        return runtime.cancelSavedMessage(outboxId)
    }

    private fun updateThreadItems(scopedCompositeId: String, transform: (ThreadFeedItem) -> ThreadFeedItem) {
        threadFlows[scopedCompositeId]?.update { current -> current?.copy(items = current.items.map(transform)) }
    }
}
