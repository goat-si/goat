package si.goat.mobile.features.bots

import android.content.res.Resources
import si.goat.mobile.features.threads.answeredWith
import si.goat.mobile.core.rpc.LiveRequestWire
import si.goat.mobile.features.threads.asRequest
import si.goat.mobile.features.threads.InlineAskPayload
import si.goat.mobile.features.threads.isMyAnswerInLog
import kotlin.coroutines.AbstractCoroutineContextElement
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.PoolOwnerRecord
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.core.rpc.currentQuote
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
import si.goat.mobile.features.threads.attach.providerAttachmentLimitError
import si.goat.mobile.features.threads.attach.resolve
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

    /** The route is resolved again between the upload and the send. A draft belongs to the computer that stored it. */
    data class UploadScope(
        val transport: String,
        val thread: String,
        val addressed: Boolean,
        val remoteOwner: PoolOwnerRecord?,
    )

    class UploadedAttachment(val scope: UploadScope, val wire: JSONObject)

    /** The displayed chat can lag behind the refreshed roster until its replacement's page has loaded. */
    class AttachmentDestination(snapshot: GoatBotFullSnapshot?) : AbstractCoroutineContextElement(Key) {
        companion object Key : CoroutineContext.Key<AttachmentDestination>
        private val host = snapshot?.environmentId
        private val thread = snapshot?.activeThreadId

        fun matches(route: BotTargetRoute, rawTid: String?): Boolean =
            !host.isNullOrBlank() && !thread.isNullOrBlank() && host == route.effectiveEnvId && thread == rawTid
    }

    private suspend fun chatMoved(route: BotTargetRoute, rawTid: String?, context: GoatBotSendContext?): M4CResult.Failure? {
        val destination = currentCoroutineContext()[AttachmentDestination]
        val written = context?.threadId?.takeIf { it.isNotBlank() }?.let(LiveGoatBotFullSupport::stripRawThreadId)
        if (destination?.matches(route, rawTid) == false || (written != null && written != rawTid)) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed(CHAT_CHANGED))
        }
        return null
    }

    suspend fun uploadAttachments(
        attachments: List<GoatBotDraftAttachment>,
        route: BotTargetRoute,
        rawTid: String?,
        runtime: LiveGoatCoreClientRuntime,
        uploader: ((String) -> LiveAttachmentUpload)?,
        uploadedAttachments: ConcurrentHashMap<String, UploadedAttachment>,
        resources: Resources?,
        context: GoatBotSendContext? = null,
    ): M4CResult<List<GoatBotDraftAttachment>> {
        if (attachments.isEmpty()) return M4CResult.Success(emptyList())
        chatMoved(route, rawTid, context)?.let { return it }
        val inputs = attachments.map { it.toComposerAttachment() }
        providerAttachmentLimitError(inputs)?.let { limit ->
            val message = resources?.let { limit.resolve(it) } ?: "Attachments exceed the per-message limit."
            return M4CResult.Failure(M4CServiceError.ValidationFailed(message))
        }
        val targetEnv = route.deliveryHost(runtime)
            ?: return M4CResult.Failure(M4CServiceError.Offline(LiveGoatBotHostRefusals.text(LiveGoatBotHostRefusals.Kind.UNREACHABLE)))
        if (rawTid != null && uploader != null && !route.isRemoteHub && !runtime.isDirectlyConnected(targetEnv)) {
            // A fresh offline attempt queues the local file, even if an earlier relay stored a draft.
            for (draft in attachments) if (!draft.uriString.isNullOrBlank()) uploadedAttachments.remove(draft.id)
            return M4CResult.Success(attachments)
        }
        if (rawTid.isNullOrBlank()) return M4CResult.Failure(M4CServiceError.ValidationFailed("Bot session thread is not ready yet."))
        val socket = runtime.resolveAttachedSocket(targetEnv)
            ?: return M4CResult.Failure(M4CServiceError.Offline("Connect this computer before uploading attachments."))
        val owner = route.attachmentOwner
        if (route.isRemoteHub && owner == null) {
            return M4CResult.Failure(M4CServiceError.Offline(LiveGoatBotHostRefusals.text(LiveGoatBotHostRefusals.Kind.BUSY)))
        }
        val scope = UploadScope(targetEnv, rawTid, context?.isRouted == true, owner)
        val remoteMachine = owner?.let { it.nodeId to LiveGoatBotRouting.hubDisplayName(route, runtime) }
        val tid = if (scope.addressed) "" else rawTid
        for (input in inputs) {
            val wire = if (!input.uriString.isNullOrBlank()) {
                val factory = uploader
                    ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment upload is unavailable on this host."))
                try {
                    factory(socket.socketId).upload(targetEnv, tid, input, remoteMachine)
                } catch (c: CancellationException) {
                    throw c
                } catch (_: Exception) {
                    return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment upload failed. Try again."))
                }
            } else {
                if (owner != null) return M4CResult.Failure(M4CServiceError.ValidationFailed("Choose the file again before sending."))
                LiveGoatCoreClientUsageAndCatalog.encodeAttachmentWire(input)
                    ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment '${input.name}' is missing required metadata."))
            }
            uploadedAttachments[input.id] = UploadedAttachment(scope, wire)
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
        botKey: String?,
        rawTid: String?,
        runtime: LiveGoatCoreClientRuntime,
        uploadedAttachments: ConcurrentHashMap<String, UploadedAttachment>,
        optimisticMessages: MutableList<OptimisticBotMessage>,
        freshCid: () -> String,
        buildResult: () -> GoatBotFullSnapshot,
        context: GoatBotSendContext? = null,
    ): M4CResult<GoatBotFullSnapshot> {
        chatMoved(route, rawTid, context)?.let { return it }
        val transport = route.deliveryHost(runtime)
            ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        // A former main keeps its id as a member, so without a name there is nobody to start a chat with.
        if (rawTid == null && botKey == null) return M4CResult.Failure(M4CServiceError.ValidationFailed("Bot session thread is not ready yet."))
        val mode = GoatBotFollowUpBridge.take(route.effectiveEnvId, rawTid)
        val trimmed = (context?.text ?: text).trim()
        val cid = freshCid()
        val uploaded = attachments.mapNotNull { draft -> uploadedAttachments[draft.id]?.let { draft.id to it } }.toMap()
        var pendingFiles: JSONArray? = null
        val encodedAttachments = if (attachments.isNotEmpty()) {
            if (rawTid == null) {
                return M4CResult.Failure(M4CServiceError.ValidationFailed("Bot session thread is not ready for attachments."))
            }
            val scope = UploadScope(transport, rawTid, context?.isRouted == true, route.attachmentOwner)
            if ((route.isRemoteHub && scope.remoteOwner == null) || uploaded.values.any { it.scope != scope }) {
                return M4CResult.Failure(M4CServiceError.ValidationFailed(CHAT_CHANGED))
            }
            val waiting = attachments.filter { it.id !in uploaded }
            if (waiting.isNotEmpty() && route.isRemoteHub) {
                return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment '${waiting.first().name}' must be uploaded before sending."))
            }
            val offline = when (val kept = OutboxAttachmentUploadHelper.encodeOfflineAttachments(waiting.map { it.toComposerAttachment() })) {
                is CoreValueResult.Failure -> return kept.toM4c()
                is CoreValueResult.Success -> kept.value
            }
            pendingFiles = offline.pendingLocal.takeIf { it.length() > 0 }
            JSONArray().apply {
                attachments.forEach { draft -> uploaded[draft.id]?.wire?.let(::put) }
                for (i in 0 until offline.uploadedWire.length()) put(offline.uploadedWire.get(i))
            }.takeIf { it.length() > 0 }
        } else {
            null
        }
        val ctxRecords = context?.contextRecords?.takeIf { it.length() > 0 }
        val quote = currentQuote()
        val isRouted = context?.isRouted == true
        if (rawTid == null && isRouted) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Cannot address another bot before this bot session is ready."))
        }
        val method = if (rawTid != null) LiveGoatCoreClient.METHOD_SEND_INPUT else LiveGoatCoreClient.METHOD_START_THREAD
        val params = if (rawTid != null) {
            JSONObject().put("threadId", rawTid).put("text", trimmed).put("mode", mode.wireInputMode)
                .apply {
                    QuotedReplies.outgoing(quote, trimmed)?.let { put(QuotedReplies.FIELD, it) }
                    if (encodedAttachments != null) put("attachments", encodedAttachments)
                    if (ctxRecords != null) put("contextRecords", ctxRecords)
                }
                .withRoute(route, runtime, includeExpectedPoolOwner = true)
        } else {
            // A new thread has no field for a quote.
            JSONObject().put("kind", "bot").put("botId", botKey).put("text", QuotedReplies.written(quote, trimmed))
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
        if (outcome !is LiveGoatBotOutbox.Outcome.Refused) uploaded.forEach { (id, file) -> uploadedAttachments.remove(id, file) }
        return when (outcome) {
            is LiveGoatBotOutbox.Outcome.Refused -> LiveGoatBotHostRefusals.failure(outcome.failure)
            LiveGoatBotOutbox.Outcome.Kept -> M4CResult.Success(buildResult())
            is LiveGoatBotOutbox.Outcome.Delivered -> {
                // A relay's draft id is replaced by the owner. Show the picked file until the owner's row arrives.
                val userAttachments = attachments.map {
                    val hostId = uploaded[it.id]?.wire?.string("id") ?: it.id
                    GoatBotUserAttachment(hostId, it.name, it.mimeType, it.sizeLabel, it.isImage, it.sizeBytes, localUri = it.uriString.takeIf { route.isRemoteHub })
                }
                val responseObj = runCatching { JSONObject(outcome.answer) }.getOrNull()
                val serverInputId = responseObj?.string("inputId") ?: responseObj?.string("messageId")
                // A message to another bot is logged in that bot's chat, so no row here would ever be confirmed.
                if (!isRouted && (trimmed.isNotEmpty() || userAttachments.isNotEmpty())) {
                    synchronized(optimisticMessages) {
                        optimisticMessages.add(OptimisticBotMessage(cid, serverInputId, trimmed, runtime.clockMs(), userAttachments, quote.takeUnless { QuotedReplies.isCommand(trimmed) }))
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
        val answers = ask?.takeUnless { it.isItemOnly }?.let(answersTo) ?: return M4CResult.Failure(M4CServiceError.NotFound("Question"))
        val answer = ask.asRequest().answeredWith(answers, isOwnWords)
        val params = LiveRequestWire.answer(rawTid, ask.askId, answer).withRoute(route, runtime, includeExpectedPoolOwner = false)
        val sent = runtime.performCanonicalRpc(route.transportEnvId, LiveGoatCoreClient.METHOD_RESOLVE_REQUEST, params, cid)
        if (sent is CoreValueResult.Failure) return when (flow.value.isMyAnswerInLog(ask.askId, params)) {
            true -> null
            false -> M4CResult.Failure(M4CServiceError.ValidationFailed(runtime.alreadyAnsweredError()))
            null -> LiveGoatBotHostRefusals.failure(sent)
        }
        // The card stays closed until the log brings the answer. A fresh load replaces this row with what the log has.
        val shownAnswer = answers.values.flatten().joinToString(", ")
        flow.update { shown ->
            shown?.copy(items = shown.items.map { if (it.ask?.askId == ask.askId && it.ask.selectedAnswer == null) it.copy(ask = it.ask.copy(selectedAnswer = shownAnswer)) else it })
        }
        return null
    }
}
