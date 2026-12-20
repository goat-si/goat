package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

/**
 * Live [InboxQueueClient] and [ThreadsListActionsClient] implementation for [LiveGoatCoreClient],
 * routing Decisions, Handoffs, Secrets, Custom Snooze, Rename, Settle, Pin, Archive, Delete, and
 * Fork mutations over canonical GOAT 2 host RPCs.
 */
internal class LiveInboxAndThreadsActions(
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
) : InboxQueueClient, ThreadsListActionsClient {

    private val openedSecretIds = MutableStateFlow<Set<String>>(emptySet())
    private val openedHandoffIds = MutableStateFlow<Set<String>>(emptySet())

    override val inboxQueue: StateFlow<InboxQueueSnapshot> = combine(
        runtime.workspaceFlow,
        openedSecretIds,
        openedHandoffIds,
    ) { snap, openedSecrets, openedHandoffs ->
        val hostsById = snap.hosts.associateBy { it.id }
        val threadTitlesById = snap.threads.associate { it.id to it.title }
        val items = snap.inboxItems.map { item ->
            val meta = runtime.inboxResolutionMeta(item.id)
            val parsed = HostScopedThreadId.parse(item.threadId, meta?.environmentId.orEmpty())
            val transportEnvId = meta?.environmentId?.ifBlank { null } ?: parsed.environmentId.ifBlank { null }
            val targetEnvId = meta?.remoteMachineNodeId?.ifBlank { null } ?: transportEnvId
            val machineId = targetEnvId.orEmpty()
            val machineLabel = meta?.remoteMachineName?.ifBlank { null }
                ?: targetEnvId?.let { hostsById[it]?.name }
                ?: transportEnvId?.let { hostsById[it]?.name }
                ?: snap.activeEnvironmentName.orEmpty()
            val resolvedThreadTitle = meta?.threadTitle?.takeIf { it.isNotBlank() }
                ?: threadTitlesById[item.threadId]?.takeIf { it.isNotBlank() }
                ?: item.title
            val rawKind = meta?.rawKind?.lowercase().orEmpty()
            val kind = when (rawKind) {
                "approval" -> InboxQueueKind.APPROVAL
                "question" -> InboxQueueKind.QUESTION
                "decision", "resend" -> InboxQueueKind.DECISION
                "handoff", "signin" -> InboxQueueKind.HANDOFF
                "secret" -> InboxQueueKind.SECRET
                else -> when (item.kind) {
                    InboxItemKind.APPROVAL -> InboxQueueKind.APPROVAL
                    InboxItemKind.QUESTION -> InboxQueueKind.QUESTION
                    InboxItemKind.DECISION, InboxItemKind.FAILURE, InboxItemKind.MENTION, InboxItemKind.RUN_ACTIVE, InboxItemKind.RUN_DONE ->
                        InboxQueueKind.DECISION
                }
            }
            val handoffActions = when {
                kind != InboxQueueKind.HANDOFF -> emptySet()
                rawKind == "signin" -> setOf(
                    InboxHandoffAction.OPENED,
                    InboxHandoffAction.COMPLETED,
                    InboxHandoffAction.DECLINED,
                    InboxHandoffAction.CANCELLED,
                )
                else -> setOf(
                    InboxHandoffAction.OPENED,
                    InboxHandoffAction.COMPLETED,
                    InboxHandoffAction.CANCELLED,
                )
            }
            val decisionOptions = meta?.options.orEmpty().map { (id, label) ->
                InboxDecisionOption(id = id, label = label, consequence = meta?.optionConsequences?.get(id))
            }
            val secretProviders = if (kind == InboxQueueKind.SECRET) {
                extractOnePasswordSecretProviders(
                    runtime.frames.hostSettingsFor(targetEnvId.orEmpty())
                        ?: runtime.frames.hostSettingsFor(transportEnvId.orEmpty()),
                )
            } else {
                emptyList()
            }
            val secretPrivacyNote = if (kind == InboxQueueKind.SECRET) {
                val hostLabel = machineLabel.ifBlank { "your computer" }
                "Stored encrypted on $hostLabel. Never sent to the model or logs."
            } else {
                null
            }
            val resolvedRequestId = if (meta != null) {
                meta.requestId.takeIf { it.isNotBlank() }
            } else {
                item.id
            }
            InboxQueueItem(
                id = item.id,
                kind = kind,
                machineId = machineId,
                machineLabel = machineLabel,
                threadTitle = resolvedThreadTitle,
                title = item.title,
                environmentId = targetEnvId,
                requestId = resolvedRequestId,
                threadId = meta?.threadId?.ifBlank { null } ?: parsed.threadId.ifBlank { item.threadId },
                detail = item.summary,
                routing = meta?.routing ?: InboxRouting(),
                approvalOptions = meta?.approvalOptions,
                approvalReason = meta?.approvalReason,
                approvalRequestKind = meta?.approvalRequestKind,
                questions = meta?.questions.orEmpty(),
                routedToAgent = meta?.routedToAgent == true,
                canOperate = true,
                responseCapability = meta?.responseCapability ?: InboxResponseCapability.LIVE,
                decisionOptions = decisionOptions,
                decisionRecommended = meta?.recommended,
                handoffActions = handoffActions,
                handoffOpened = item.id in openedHandoffs,
                handoffLocation = meta?.handoffLocation,
                handoffKind = meta?.handoffKind ?: InboxHandoffKind.STEP,
                handoffCanTarget = true,
                secretKind = meta?.secretKind ?: InboxSecretKind.SECRET,
                secretPendingHandoff = kind == InboxQueueKind.SECRET && meta?.secretPendingHandoff == true && item.id !in openedSecrets,
                secretProviders = secretProviders,
                secretPlaceholder = meta?.secretPlaceholder,
                secretCanAnswer = kind == InboxQueueKind.SECRET,
                secretPrivacyNote = secretPrivacyNote,
            )
        }
        InboxQueueSnapshot(items = items, isLoading = snap.isLoading)
    }.stateIn(runtime.scope, SharingStarted.Eagerly, InboxQueueSnapshot())

    private fun resolveRefTransportAndMachine(ref: InboxRequestRef): Pair<String?, JSONObject?> {
        val meta = runtime.inboxResolutionMeta(ref.itemId) ?: runtime.inboxResolutionMeta(ref.requestId)
        val remoteNode = meta?.remoteMachineNodeId
            ?: ref.machineId.takeIf { it.isNotBlank() && it != ref.environmentId }
        return runtime.resolveTransportAndMachine(
            targetEnvironmentId = meta?.environmentId?.ifBlank { null } ?: ref.environmentId.ifBlank { null },
            remoteMachineNodeId = remoteNode,
            remoteMachineName = meta?.remoteMachineName,
        )
    }

    override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult {
        val normalized = when (decision.trim()) {
            "accept", "acceptForSession", "acceptAlways", "decline", "cancel" -> decision.trim()
            "accept_for_session" -> "acceptForSession"
            "accept_always" -> "acceptAlways"
            "approve", "allow" -> "accept"
            "deny", "reject" -> "decline"
            else -> "decline"
        }
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("outcome", normalized)
            .apply { machineRef?.let { put("machine", it) } }
        return actions.resolveRequestOrQueue(transportEnv, ref.threadId, params)
    }

    override suspend fun answerInboxQuestions(
        ref: InboxRequestRef,
        answers: Map<String, InboxQuestionAnswer>,
    ): CoreActionResult {
        val answersObj = JSONObject()
        val flatText = buildList {
            for ((qid, ans) in answers) {
                when (ans) {
                    is InboxQuestionAnswer.Single -> {
                        answersObj.put(qid, ans.value)
                        add(ans.value)
                    }
                    is InboxQuestionAnswer.Multiple -> {
                        answersObj.put(qid, JSONArray(ans.values))
                        add(ans.values.joinToString(", "))
                    }
                }
            }
        }.joinToString("\n")
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("outcome", "answered")
            .put("text", flatText)
            .put("answers", answersObj)
            .apply { machineRef?.let { put("machine", it) } }
        return actions.resolveRequestOrQueue(transportEnv, ref.threadId, params)
    }

    override suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String): CoreActionResult {
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val meta = runtime.inboxResolutionMeta(ref.itemId) ?: runtime.inboxResolutionMeta(ref.requestId)
        val isResend = meta?.rawKind.equals("resend", ignoreCase = true) || optionId == "resend" || optionId == "dropped"
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .apply {
                if (isResend && (optionId == "resend" || optionId == "dropped")) {
                    put("outcome", optionId)
                } else {
                    put("outcome", "decided")
                    put("optionId", optionId)
                }
                machineRef?.let { put("machine", it) }
            }
        return actions.resolveRequestOrQueue(transportEnv, ref.threadId, params)
    }

    override suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction): CoreActionResult {
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val meta = runtime.inboxResolutionMeta(ref.itemId) ?: runtime.inboxResolutionMeta(ref.requestId)
        val rawKind = meta?.rawKind?.lowercase().orEmpty()
        if (action == InboxHandoffAction.OPENED) {
            // Host `handoff_take_over` strictly validates `RequestKind::Handoff` and refuses
            // `RequestKind::Signin`, so opening a signin card only marks it locally.
            if (rawKind == "signin") {
                openedHandoffIds.update { it + ref.itemId }
                return CoreActionResult.Accepted
            }
            val params = JSONObject()
                .put("threadId", ref.threadId)
                .put("requestId", ref.requestId)
                .apply { machineRef?.let { put("machine", it) } }
            val result = actions.rpcToAction(transportEnv, "handoff_take_over", params)
            if (result == CoreActionResult.Accepted) {
                openedHandoffIds.update { it + ref.itemId }
            }
            return result
        }
        val outcome = when (action) {
            InboxHandoffAction.COMPLETED -> "accept"
            InboxHandoffAction.ALLOW_SESSION -> "acceptForSession"
            InboxHandoffAction.ALLOW_ALWAYS -> "acceptAlways"
            // Host `resolve_request` accepts ONLY Accept|Cancel for RequestKind::Handoff (Decline is rejected),
            // whereas RequestKind::Signin accepts Decline.
            InboxHandoffAction.DECLINED -> if (rawKind == "handoff") "cancel" else "decline"
            InboxHandoffAction.CANCELLED -> "cancel"
            InboxHandoffAction.OPENED -> "accept"
        }
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("outcome", outcome)
            .apply { machineRef?.let { put("machine", it) } }
        return actions.resolveRequestOrQueue(transportEnv, ref.threadId, params)
    }

    override suspend fun openInboxSecret(ref: InboxRequestRef): CoreActionResult {
        // GOAT 2 `handoff_take_over` strictly validates `kind == RequestKind::Handoff` and refuses
        // `kind == RequestKind::Secret`. Secret requests are answered directly via
        // `answer_secret_request`, so opening the secret form marks it locally without sending a
        // bogus `handoff_take_over` RPC.
        if (ref.requestId.isBlank() || ref.threadId.isBlank()) {
            return CoreActionResult.Rejected("Secret request context is unavailable.")
        }
        openedSecretIds.update { it + ref.itemId }
        return CoreActionResult.Accepted
    }

    override suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply): CoreActionResult {
        val answerJson = when (answer.kind) {
            "save" -> JSONObject()
                .put("type", "save")
                .put("secret", answer.fields["secret"].orEmpty())
            "save_login" -> JSONObject().apply {
                put("type", "save_login")
                put("username", answer.fields["username"].orEmpty())
                put("password", answer.fields["password"].orEmpty())
                answer.fields["authenticatorSetupKey"]?.takeIf { it.isNotBlank() }?.let {
                    put("authenticatorSetupKey", it)
                }
            }
            "save_card" -> JSONObject()
                .put("type", "save_card")
                .put("number", answer.fields["number"].orEmpty())
                .put("expiryMonth", answer.fields["expiryMonth"].orEmpty())
                .put("expiryYear", answer.fields["expiryYear"].orEmpty())
                .put("cvc", answer.fields["cvc"].orEmpty())
                .put("name", answer.fields["name"].orEmpty())
            "reference" -> JSONObject()
                .put("type", "reference")
                .put(
                    "reference",
                    JSONObject()
                        .put("provider", answer.fields["provider"].orEmpty())
                        .put("reference", answer.fields["reference"].orEmpty()),
                )
            else -> JSONObject().put("type", "decline")
        }
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("answer", answerJson)
            .apply { machineRef?.let { put("machine", it) } }
        return actions.rpcToAction(transportEnv, "answer_secret_request", params)
    }

    // ---- ThreadsListActionsClient ----

    override suspend fun settleThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "settle_thread", JSONObject().put("threadId", scoped.threadId))
    }

    override suspend fun unsettleThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "unsettle_thread", JSONObject().put("threadId", scoped.threadId))
    }

    override suspend fun snoozeThread(
        threadId: String,
        snoozedUntilEpochMs: Long,
        wakeLabel: String?,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("snoozedUntil", LiveGoatCoreClientProjections.formatRfc3339Utc(snoozedUntilEpochMs))
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_SNOOZE_THREAD, params)
    }

    override suspend fun unsnoozeThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(
            scoped.environmentId.ifBlank { null },
            LiveGoatCoreClient.METHOD_UNSNOOZE_THREAD,
            JSONObject().put("threadId", scoped.threadId),
        )
    }

    override suspend fun stopThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(
            scoped.environmentId.ifBlank { null },
            LiveGoatCoreClient.METHOD_STOP_THREAD,
            JSONObject().put("threadId", scoped.threadId),
        )
    }

    override suspend fun markThreadRead(threadId: String, visitedAtEpochMs: Long): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("seq", runtime.latestSeqForThread(scoped.compositeId))
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_MARK_READ, params)
    }

    override suspend fun markThreadUnread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("seq", 0L)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_MARK_READ, params)
    }

    override suspend fun renameThread(threadId: String, title: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).put("title", title.trim())
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "rename_thread", params)
    }

    override suspend fun deleteThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "delete_thread", JSONObject().put("threadId", scoped.threadId))
    }

    override suspend fun archiveThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).put("archived", true)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_ARCHIVE_THREAD, params)
    }

    override suspend fun pinThread(threadId: String, restoreOrderKey: String?): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).apply {
            restoreOrderKey?.let { put("orderKey", it) }
        }
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_PIN_THREAD, params)
    }

    override suspend fun unpinThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(
            scoped.environmentId.ifBlank { null },
            LiveGoatCoreClient.METHOD_UNPIN_THREAD,
            JSONObject().put("threadId", scoped.threadId),
        )
    }

    override suspend fun moveThread(threadId: String, direction: ThreadMoveDirection): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val pinnedSiblings = runtime.workspaceFlow.value.threads
            .filter { it.isPinned && it.environmentId == scoped.environmentId }
            .sortedWith(
                compareBy<ThreadSummary> { runtime.frames.pinOrderKeyFor(it.id) ?: "\uFFFF" }
                    .thenByDescending { it.updatedEpochMs },
            )
        val currentIdx = pinnedSiblings.indexOfFirst { it.id == scoped.compositeId }
        val orderKey = when (direction) {
            ThreadMoveDirection.UP -> when {
                currentIdx > 1 -> FractionalOrderKey.between(
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx - 2].id),
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx - 1].id),
                )
                currentIdx == 1 -> FractionalOrderKey.between(
                    null,
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[0].id),
                )
                else -> FractionalOrderKey.between(
                    null,
                    pinnedSiblings.firstOrNull { it.id != scoped.compositeId }?.let { runtime.frames.pinOrderKeyFor(it.id) },
                )
            }
            ThreadMoveDirection.DOWN -> when {
                currentIdx in 0 until pinnedSiblings.lastIndex - 1 -> FractionalOrderKey.between(
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx + 1].id),
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx + 2].id),
                )
                currentIdx == pinnedSiblings.lastIndex - 1 -> FractionalOrderKey.between(
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[pinnedSiblings.lastIndex].id),
                    null,
                )
                else -> FractionalOrderKey.between(
                    pinnedSiblings.lastOrNull { it.id != scoped.compositeId }?.let { runtime.frames.pinOrderKeyFor(it.id) },
                    null,
                )
            }
        }
        val params = JSONObject().put("threadId", scoped.threadId).put("orderKey", orderKey)
        val result = actions.rpcToAction(scoped.environmentId.ifBlank { null }, "reorder_pinned_thread", params)
        if (result == CoreActionResult.Accepted) {
            runtime.frames.setPinOrderKey(scoped.compositeId, orderKey)
        }
        return result
    }

    override suspend fun setThreadAutoSettle(threadId: String, enabled: Boolean): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).put("enabled", enabled)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "set_auto_settle", params)
    }

    override suspend fun turnThreadIntoProject(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val summary = runtime.workspaceFlow.value.threads.firstOrNull { it.id == scoped.compositeId }
        val params = JSONObject().apply {
            put("title", summary?.title?.takeIf { it.isNotBlank() } ?: scoped.threadId)
            summary?.threadCwd?.takeIf { it.isNotBlank() }?.let { put("workspaceRoot", it) }
        }
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "create_project", params)
    }

    override suspend fun regenerateThreadTitle(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(
            scoped.environmentId.ifBlank { null },
            "regenerate_thread_title",
            JSONObject().put("threadId", scoped.threadId),
        )
    }

    override suspend fun forkThread(threadId: String, newWorktree: Boolean): Pair<CoreActionResult, String?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).apply {
            if (newWorktree) put("worktree", JSONObject().put("includeUncommitted", true))
        }
        val res = runtime.performRoutedRpc(
            scoped.environmentId.ifBlank { null },
            "fork_thread",
            params,
            "crq-${UUID.randomUUID()}",
        )
        return when (res) {
            is CoreValueResult.Failure -> CoreActionResult.Unavailable(res.message) to null
            is CoreValueResult.Success -> {
                val newId = runCatching { JSONObject(res.value).optString("threadId") }.getOrDefault("")
                val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
                val composite = newId.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.format(envId, it) }
                CoreActionResult.Accepted to composite
            }
        }
    }

    override suspend fun discardPendingDraft(draftKey: String): CoreActionResult = CoreActionResult.Accepted

    override suspend fun readSoftDeleteReceipts(environmentId: String): Boolean? {
        val res = runtime.performRoutedRpc(environmentId, "list_delete_receipts", JSONObject(), "crq-${UUID.randomUUID()}")
        return when (res) {
            is CoreValueResult.Failure -> null
            is CoreValueResult.Success -> true
        }
    }

    private fun extractOnePasswordSecretProviders(settings: JSONObject?): List<InboxSecretProvider> {
        val providersObj = settings?.optJSONObject("secretProviders") ?: return emptyList()
        val result = ArrayList<InboxSecretProvider>()
        val keys = providersObj.keys()
        while (keys.hasNext()) {
            val id = keys.next().trim()
            if (id.isEmpty()) continue
            val entry = providersObj.optJSONObject(id) ?: continue
            if (!entry.optString("kind", "").equals("one_password", ignoreCase = true)) continue
            val label = entry.optString("label", "").trim().ifEmpty { id }
            result.add(InboxSecretProvider(id = id, label = label))
        }
        return result
    }
}
