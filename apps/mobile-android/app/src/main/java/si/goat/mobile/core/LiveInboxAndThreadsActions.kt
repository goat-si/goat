package si.goat.mobile.core

import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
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

    override val inboxQueue: StateFlow<InboxQueueSnapshot> = runtime.workspaceFlow.map { snap ->
        val hostsById = snap.hosts.associateBy { it.id }
        val items = snap.inboxItems.map { item ->
            val meta = runtime.inboxResolutionMeta(item.id)
            val parsed = HostScopedThreadId.parse(item.threadId, meta?.environmentId.orEmpty())
            val envId = meta?.environmentId?.ifBlank { null } ?: parsed.environmentId.ifBlank { null }
            val kind = when (item.kind) {
                InboxItemKind.APPROVAL -> InboxQueueKind.APPROVAL
                InboxItemKind.QUESTION -> when (meta?.source?.lowercase()) {
                    "decision" -> InboxQueueKind.DECISION
                    "handoff" -> InboxQueueKind.HANDOFF
                    "secret" -> InboxQueueKind.SECRET
                    else -> InboxQueueKind.QUESTION
                }
                InboxItemKind.DECISION, InboxItemKind.FAILURE, InboxItemKind.MENTION, InboxItemKind.RUN_ACTIVE, InboxItemKind.RUN_DONE -> InboxQueueKind.DECISION
            }
            InboxQueueItem(
                id = item.id,
                kind = kind,
                machineId = envId.orEmpty(),
                machineLabel = envId?.let { hostsById[it]?.name } ?: snap.activeEnvironmentName.orEmpty(),
                threadTitle = item.title,
                title = item.title,
                environmentId = envId,
                requestId = meta?.requestId ?: item.id,
                threadId = parsed.threadId.ifBlank { item.threadId },
                detail = item.summary,
                canOperate = true,
                decisionOptions = meta?.options.orEmpty().map { (id, label) -> InboxDecisionOption(id, label) },
                handoffActions = if (kind == InboxQueueKind.HANDOFF) InboxHandoffAction.entries.toSet() else emptySet(),
                secretCanAnswer = kind == InboxQueueKind.SECRET,
            )
        }
        InboxQueueSnapshot(items = items, isLoading = snap.isLoading)
    }.stateIn(runtime.scope, SharingStarted.Eagerly, InboxQueueSnapshot())

    override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult {
        val normalized = when (decision.trim()) {
            "accept", "acceptForSession", "acceptAlways", "decline", "cancel" -> decision.trim()
            "accept_for_session" -> "acceptForSession"
            "accept_always" -> "acceptAlways"
            "approve", "allow" -> "accept"
            "deny", "reject" -> "decline"
            else -> "decline"
        }
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("outcome", normalized)
        return actions.resolveRequestOrQueue(ref.environmentId, ref.threadId, params)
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
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("outcome", "answered")
            .put("text", flatText)
            .put("answers", answersObj)
        return actions.resolveRequestOrQueue(ref.environmentId, ref.threadId, params)
    }

    override suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String): CoreActionResult {
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("outcome", "decided")
            .put("optionId", optionId)
        return actions.resolveRequestOrQueue(ref.environmentId, ref.threadId, params)
    }

    override suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction): CoreActionResult {
        if (action == InboxHandoffAction.OPENED) {
            val params = JSONObject().put("threadId", ref.threadId).put("requestId", ref.requestId)
            return actions.rpcToAction(ref.environmentId, "handoff_take_over", params)
        }
        val outcome = when (action) {
            InboxHandoffAction.COMPLETED -> "accept"
            InboxHandoffAction.ALLOW_SESSION -> "acceptForSession"
            InboxHandoffAction.ALLOW_ALWAYS -> "acceptAlways"
            InboxHandoffAction.DECLINED -> "decline"
            InboxHandoffAction.CANCELLED -> "cancel"
            InboxHandoffAction.OPENED -> "accept"
        }
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("outcome", outcome)
        return actions.resolveRequestOrQueue(ref.environmentId, ref.threadId, params)
    }

    override suspend fun openInboxSecret(ref: InboxRequestRef): CoreActionResult {
        val params = JSONObject().put("threadId", ref.threadId).put("requestId", ref.requestId)
        return actions.rpcToAction(ref.environmentId, "handoff_take_over", params)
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
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("answer", answerJson)
        return actions.rpcToAction(ref.environmentId, "answer_secret_request", params)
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
        val orderKey = if (direction == ThreadMoveDirection.UP) "0" else "z"
        val params = JSONObject().put("threadId", scoped.threadId).put("orderKey", orderKey)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "reorder_pinned_thread", params)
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
        val res = runtime.performCanonicalRpc(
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
        val res = runtime.performCanonicalRpc(environmentId, "list_delete_receipts", JSONObject(), "crq-${UUID.randomUUID()}")
        return when (res) {
            is CoreValueResult.Failure -> null
            is CoreValueResult.Success -> true
        }
    }
}
