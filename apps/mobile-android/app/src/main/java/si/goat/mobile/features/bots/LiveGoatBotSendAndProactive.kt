package si.goat.mobile.features.bots

import si.goat.mobile.features.threads.asRequest
import si.goat.mobile.features.threads.InlineAskPayload
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.LiveGoatBotFullSupport.withRoute
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotFollowUpBridge
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotProactiveDraftChallenge
import si.goat.mobile.features.bots.chat.GoatBotProactiveState
import si.goat.mobile.features.bots.chat.GoatBotSendContext
import si.goat.mobile.features.bots.chat.GoatBotUserAttachment
import si.goat.mobile.features.bots.chat.sha256HexUtf8
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.rpc.OutboxAttachmentUploadHelper

/**
 * Attachment upload, message dispatch, and proactive RPC helpers extracted from
 * [LiveGoatBotFullService] to keep every production Kotlin file strictly under 800 lines.
 */
internal object LiveGoatBotSendAndProactive {

    private fun CoreValueResult.Failure.toM4c(): M4CResult.Failure =
        M4CResult.Failure(if (isUnavailable) M4CServiceError.Offline(message) else M4CServiceError.ValidationFailed(message))

    const val CHAT_CHANGED = "The chat changed before this message was sent. Check it and send it again."

    /** The computer binds a file to the thread that takes the message, so one for another bot goes up without a thread. */
    private fun uploadThread(rawTid: String?, context: GoatBotSendContext?): String? = if (context?.isRouted == true) "" else rawTid

    /** A file that went up for one thread is no use to a message for another. */
    private fun uploadKey(draftId: String, uploadTid: String?): String = draftId + "@" + uploadTid.orEmpty()

    private fun chatMoved(rawTid: String?, context: GoatBotSendContext?): M4CResult.Failure? {
        val written = context?.threadId?.takeIf { it.isNotBlank() }?.let(LiveGoatBotFullSupport::stripRawThreadId) ?: return null
        return if (written == rawTid) null else M4CResult.Failure(M4CServiceError.ValidationFailed(CHAT_CHANGED))
    }

    suspend fun uploadAttachments(
        attachments: List<GoatBotDraftAttachment>,
        route: BotTargetRoute,
        rawTid: String?,
        runtime: LiveGoatCoreClientRuntime,
        uploader: ((String) -> LiveAttachmentUpload)?,
        uploadedAttachments: ConcurrentHashMap<String, JSONObject>,
        context: GoatBotSendContext? = null,
    ): M4CResult<List<GoatBotDraftAttachment>> {
        if (attachments.isEmpty()) return M4CResult.Success(emptyList())
        chatMoved(rawTid, context)?.let { return it }
        // The outbox uploads them when the computer is back.
        if (rawTid != null && uploader != null && !route.isRemoteHub && route.transportEnvId?.let { runtime.resolveAttachedSocket(it) == null } == true) {
            return M4CResult.Success(attachments)
        }
        val targetEnv = LiveGoatBotRouting.resolveDirectHubEnvironmentId(route, runtime)
            ?: return if (route.isRemoteHub) {
                val hubName = LiveGoatBotRouting.hubDisplayName(route, runtime)
                M4CResult.Failure(M4CServiceError.ValidationFailed("Uploading attachments requires connecting directly to $hubName."))
            } else {
                M4CResult.Failure(M4CServiceError.Offline("No host connected."))
            }
        val tid = uploadThread(rawTid, context) ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Bot session thread is not ready yet."))
        val socket = runtime.resolveAttachedSocket(targetEnv)
            ?: return M4CResult.Failure(M4CServiceError.Offline("Connect this computer before uploading attachments."))
        for (draft in attachments) {
            val composerAtt = draft.toComposerAttachment()
            val wire = if (!draft.uriString.isNullOrBlank()) {
                val factory = uploader
                    ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment upload is unavailable on this host."))
                try {
                    factory(socket.socketId).upload(targetEnv, tid, composerAtt)
                } catch (c: CancellationException) {
                    throw c
                } catch (_: Exception) {
                    return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment upload failed. Try again."))
                }
            } else {
                LiveGoatCoreClientUsageAndCatalog.encodeAttachmentWire(composerAtt)
                    ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment '${draft.name}' is missing required metadata."))
            }
            uploadedAttachments[uploadKey(draft.id, tid)] = wire
        }
        return M4CResult.Success(attachments)
    }

    private fun GoatBotDraftAttachment.toComposerAttachment() = ComposerAttachment(
        id = id,
        name = name,
        kind = if (isImage) AttachmentKind.IMAGE else AttachmentKind.FILE,
        sizeLabel = sizeLabel,
        mimeType = mimeType,
        sizeBytes = sizeBytes,
        uriString = uriString,
    )

    suspend fun sendMessage(
        text: String,
        attachments: List<GoatBotDraftAttachment>,
        route: BotTargetRoute,
        profile: LiveBotProfile?,
        botKey: String,
        rawTid: String?,
        runtime: LiveGoatCoreClientRuntime,
        uploadedAttachments: ConcurrentHashMap<String, JSONObject>,
        optimisticMessages: MutableList<OptimisticBotMessage>,
        freshCid: () -> String,
        buildResult: () -> GoatBotFullSnapshot,
        context: GoatBotSendContext? = null,
    ): M4CResult<GoatBotFullSnapshot> {
        chatMoved(rawTid, context)?.let { return it }
        val transport = route.transportEnvId
            ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        val mode = GoatBotFollowUpBridge.take(route.effectiveEnvId, rawTid)
        val trimmed = (context?.text ?: text).trim()
        val cid = freshCid()
        fun keyOf(draft: GoatBotDraftAttachment) = uploadKey(draft.id, uploadThread(rawTid, context))
        var pendingFiles: JSONArray? = null
        val encodedAttachments = if (attachments.isNotEmpty()) {
            if (rawTid == null) {
                return M4CResult.Failure(M4CServiceError.ValidationFailed("Bot session thread is not ready for attachments."))
            }
            val waiting = attachments.filter { !uploadedAttachments.containsKey(keyOf(it)) }
            if (waiting.isNotEmpty() && route.isRemoteHub) {
                return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment '${waiting.first().name}' must be uploaded before sending."))
            }
            val offline = when (val kept = OutboxAttachmentUploadHelper.encodeOfflineAttachments(waiting.map { it.toComposerAttachment() })) {
                is CoreValueResult.Failure -> return kept.toM4c()
                is CoreValueResult.Success -> kept.value
            }
            pendingFiles = offline.pendingLocal.takeIf { it.length() > 0 }
            JSONArray().apply {
                attachments.forEach { draft -> uploadedAttachments[keyOf(draft)]?.let(::put) }
                for (i in 0 until offline.uploadedWire.length()) put(offline.uploadedWire.get(i))
            }.takeIf { it.length() > 0 }
        } else {
            null
        }
        val ctxRecords = context?.contextRecords?.takeIf { it.length() > 0 }
        val isRouted = context?.isRouted == true
        if (rawTid == null && isRouted) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Cannot address another bot before this bot session is ready."))
        }
        val method = if (rawTid != null) LiveGoatCoreClient.METHOD_SEND_INPUT else LiveGoatCoreClient.METHOD_START_THREAD
        val params = if (rawTid != null) {
            JSONObject().put("threadId", rawTid).put("text", trimmed).put("mode", mode.wireInputMode)
                .apply {
                    if (encodedAttachments != null) put("attachments", encodedAttachments)
                    if (ctxRecords != null) put("contextRecords", ctxRecords)
                }
                .withRoute(route, runtime, includeExpectedPoolOwner = true)
        } else {
            JSONObject().put("kind", "bot").put("botId", botKey).put("text", trimmed)
                .apply {
                    if (encodedAttachments != null) put("attachments", encodedAttachments)
                    if (ctxRecords != null) put("contextRecords", ctxRecords)
                }
                .withRoute(route, runtime, includeExpectedPoolOwner = false)
        }
        val outcome = if (rawTid != null) {
            val payload = pendingFiles?.let {
                JSONObject().put("params", params).put(OutboxAttachmentUploadHelper.KEY_PENDING_ATTACHMENTS, it)
            } ?: params
            LiveGoatBotOutbox.send(runtime, transport, rawTid, payload, cid)
        } else {
            when (val res = runtime.performCanonicalRpc(transport, method, params, cid)) {
                is CoreValueResult.Failure -> LiveGoatBotOutbox.Outcome.Refused(res)
                is CoreValueResult.Success -> LiveGoatBotOutbox.Outcome.Delivered(res.value)
            }
        }
        return when (outcome) {
            is LiveGoatBotOutbox.Outcome.Refused -> outcome.failure.toM4c()
            LiveGoatBotOutbox.Outcome.Kept -> {
                attachments.forEach { uploadedAttachments.remove(keyOf(it)) }
                M4CResult.Success(buildResult())
            }
            is LiveGoatBotOutbox.Outcome.Delivered -> {
                // The host keeps the files under the ids it gave them, so the sent row can open them at once.
                val userAttachments = attachments.map {
                    val hostId = uploadedAttachments.remove(keyOf(it))?.string("id") ?: it.id
                    GoatBotUserAttachment(hostId, it.name, it.mimeType, it.sizeLabel, it.isImage, it.sizeBytes)
                }
                val responseObj = runCatching { JSONObject(outcome.answer) }.getOrNull()
                val serverInputId = responseObj?.string("inputId") ?: responseObj?.string("messageId")
                // A message to another bot is logged in that bot's chat, so no row here would ever be confirmed.
                if (!isRouted && (trimmed.isNotEmpty() || userAttachments.isNotEmpty())) {
                    synchronized(optimisticMessages) {
                        optimisticMessages.add(OptimisticBotMessage(cid, serverInputId, trimmed, runtime.clockMs(), userAttachments))
                    }
                }
                M4CResult.Success(buildResult())
            }
        }
    }

    suspend fun prepareProactiveDraftSend(
        draftId: String,
        route: BotTargetRoute,
        runtime: LiveGoatCoreClientRuntime,
        freshCid: () -> String,
    ): M4CResult<GoatBotProactiveDraftChallenge> {
        val directEnv = LiveGoatBotRouting.resolveDirectHubEnvironmentId(route, runtime)
            ?: return if (route.isRemoteHub) {
                M4CResult.Failure(M4CServiceError.ValidationFailed("Proactive actions require connecting directly to the bot's computer."))
            } else {
                M4CResult.Failure(M4CServiceError.Offline("No host connected."))
            }
        val params = JSONObject().put("action", JSONObject().put("action", "prepare_draft_send").put("draftId", draftId))
        return when (val res = runtime.performCanonicalRpc(directEnv, "proactive_action", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> LiveGoatBotFullSupport.parseProactiveDraftChallenge(res.value)
                ?.let { M4CResult.Success(it) }
                ?: M4CResult.Failure(M4CServiceError.ValidationFailed("Host did not return a draft approval challenge."))
        }
    }

    suspend fun performProactiveAction(
        actionObj: JSONObject,
        route: BotTargetRoute,
        runtime: LiveGoatCoreClientRuntime,
        current: GoatBotProactiveState,
        freshCid: () -> String,
        onUpdate: (GoatBotProactiveState) -> Unit,
    ): M4CResult<GoatBotProactiveState> {
        val directEnv = LiveGoatBotRouting.resolveDirectHubEnvironmentId(route, runtime)
            ?: return if (route.isRemoteHub) {
                M4CResult.Failure(M4CServiceError.ValidationFailed("Proactive actions require connecting directly to the bot's computer."))
            } else {
                M4CResult.Failure(M4CServiceError.Offline("No host connected."))
            }
        return when (val res = runtime.performCanonicalRpc(directEnv, "proactive_action", JSONObject().put("action", actionObj), freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val updated = LiveGoatBotFullSupport.parseProactiveResult(res.value, current)
                onUpdate(updated)
                M4CResult.Success(updated)
            }
        }
    }

    fun buildConfirmDraftAction(
        draftId: String,
        approvalNonce: String,
        expectedChannelId: String,
        expectedThreadTs: String?,
        text: String,
    ): JSONObject = JSONObject()
        .put("action", "send_draft")
        .put("draftId", draftId)
        .put("approvalNonce", approvalNonce)
        .put("expectedChannelId", expectedChannelId)
        .put("text", text)
        .put("approvedTextSha256", sha256HexUtf8(text))
        .apply { if (!expectedThreadTs.isNullOrBlank()) put("expectedThreadTs", expectedThreadTs) }

    /** Sends nothing when the question or the option is not there: only what the person chose or wrote is an answer. Null when it was sent. */
    suspend fun sendAnswer(
        route: BotTargetRoute, rawTid: String, messageId: String, isOwnWords: Boolean, runtime: LiveGoatCoreClientRuntime, cid: String,
        answersTo: (InlineAskPayload) -> Map<String, List<String>>?,
    ): M4CResult.Failure? {
        val flow = runtime.threadFlows[HostScopedThreadId.format(route.effectiveEnvId, rawTid)]
        val ask = flow?.value?.items?.firstOrNull { it.id == messageId || it.ask?.askId == messageId }?.ask
        val answers = ask?.let(answersTo) ?: return M4CResult.Failure(M4CServiceError.NotFound("Question"))
        val params = buildQuestionAnswerParams(route, rawTid, ask, answers, isOwnWords, runtime)
        val sent = runtime.performCanonicalRpc(route.transportEnvId, LiveGoatCoreClient.METHOD_RESOLVE_REQUEST, params, cid)
        if (sent is CoreValueResult.Failure) return sent.toM4c()
        // The card stays closed until the log brings the answer. A fresh load replaces this row with what the log has.
        val answer = answers.values.flatten().joinToString(", ")
        flow.update { shown ->
            shown?.copy(items = shown.items.map { if (it.ask?.askId == ask.askId && it.ask.selectedAnswer == null) it.copy(ask = it.ask.copy(selectedAnswer = answer)) else it })
        }
        return null
    }

    /**
     * [answers] by question. One answer is a text and several choices of one question are a list, as the Inbox sends them.
     * A decision goes with the id of its option, or as words when [isOwnWords].
     */
    fun buildQuestionAnswerParams(
        route: BotTargetRoute, rawTid: String, ask: InlineAskPayload, answers: Map<String, List<String>>, isOwnWords: Boolean, runtime: LiveGoatCoreClientRuntime,
    ): JSONObject {
        val params = JSONObject().put("threadId", rawTid).put("requestId", ask.askId)
        val text = answers.values.joinToString("\n") { it.joinToString(", ") }
        if (ask.isDecision) {
            if (isOwnWords) params.put("outcome", "answered").put("text", text) else params.put("outcome", "decided").put("optionId", text)
        } else {
            val choosesMany = ask.asRequest().questions.filter { it.multiSelect }.mapTo(HashSet()) { it.id }
            val byQuestion = JSONObject()
            answers.forEach { (id, values) -> byQuestion.put(id, if (id in choosesMany) JSONArray(values) else values.joinToString(", ")) }
            params.put("outcome", "answered").put("text", text).put("answers", byQuestion)
        }
        return params.withRoute(route, runtime, includeExpectedPoolOwner = false)
    }
}
