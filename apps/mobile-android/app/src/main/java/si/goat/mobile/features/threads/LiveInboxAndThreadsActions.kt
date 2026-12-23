package si.goat.mobile.features.threads

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.stateInWhileSubscribedOnDemand
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxDecisionOption
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxHandoffHuman
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxRequestState
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxRouting
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretProvider
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.inbox.parseHandoffHumanFromJson
import si.goat.mobile.features.threads.list.ThreadHostAccessSnapshot
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/**
 * Live [InboxQueueClient], [ThreadsListActionsClient], and [ThreadControlOperationsClient]
 * implementation for [LiveGoatCoreClient], routing Decisions, Handoffs, Secrets, Custom Snooze,
 * Rename, Settle, Pin, Archive, Delete, Fork, and PAR-07 thread control mutations over canonical
 * GOAT 2 host RPCs.
 */
internal class LiveInboxAndThreadsActions(
    internal val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
) : ThreadControlOperationsBase(), InboxQueueClient, ThreadsListActionsClient {

    init {
        runtime.frames.threadFrames.live.onGap = { environmentId, subId, itemId ->
            ThreadControlWireCodec.resyncItemFrame(subId, itemId)?.let { runtime.sendFireAndForgetFrame(environmentId, it) }
        }
    }

    private val openedSecretIds = MutableStateFlow<Set<String>>(emptySet())
    /** By item id. The next request of the same thread and kind can come under the same item id, so each names its request. */
    private val openedHandoffsById = MutableStateFlow<Map<String, OpenedHandoff>>(emptyMap())

    private class OpenedHandoff(val requestId: String, val human: InboxHandoffHuman)
    private val handoffOpenGenById = ConcurrentHashMap<String, Long>()
    private val requestLoader = LiveInboxRequestLoader(runtime)

    private fun buildInboxQueueSnapshot(
        snap: si.goat.mobile.core.models.WorkspaceSnapshot,
        openedSecrets: Set<String>,
        openedHandoffs: Map<String, OpenedHandoff>,
        loads: Map<String, InboxRequestLoad>,
        access: ThreadHostAccessSnapshot,
    ): InboxQueueSnapshot {
        if (snap.inboxItems.isEmpty()) return InboxQueueSnapshot(items = emptyList(), isLoading = snap.isLoading)
        val hostsById = snap.hosts.associateBy { it.id }
        val neededThreadIds = HashSet<String>(snap.inboxItems.size * 2)
        for (item in snap.inboxItems) {
            if (runtime.inboxResolutionMeta(item.id)?.threadTitle.isNullOrBlank()) {
                neededThreadIds.add(item.threadId)
            }
        }
        val threadTitlesById = if (neededThreadIds.isEmpty()) {
            emptyMap()
        } else {
            HashMap<String, String>(neededThreadIds.size * 2).apply {
                for (thread in snap.threads) {
                    if (thread.id in neededThreadIds) put(thread.id, thread.title)
                }
            }
        }
        // A computer the phone is paired with sends the request itself, so what another one says about it is a second card.
        val ownRequests = snap.inboxItems.mapNotNullTo(HashSet()) { item ->
            runtime.inboxResolutionMeta(item.id)?.takeIf { it.remoteMachineNodeId == null }?.let { item.threadId to it.rawKind }
        }
        val items = snap.inboxItems.mapNotNull { item ->
            val meta = runtime.inboxResolutionMeta(item.id)
            if (meta?.remoteMachineNodeId != null && meta.responseCapability == InboxResponseCapability.OTHER && item.threadId to meta.rawKind in ownRequests) {
                return@mapNotNull null
            }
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
            val load = loads[item.id]
            val requestState = when {
                LiveInboxThreadRequests.isOwnerOnly(meta?.requestId) -> InboxRequestState.OWNER_ONLY
                meta?.responseCapability != InboxResponseCapability.OTHER -> InboxRequestState.READY
                else -> load?.state ?: InboxRequestState.NEEDS_LOADING
            }
            val resolvedRequestId = if (meta != null) meta.requestId.takeIf { it.isNotBlank() } else item.id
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
                // The computer that takes the answer decides what this phone may do: the one that asks when it is connected, else the one between.
                canOperate = (targetEnvId?.takeIf(runtime::isDirectlyConnected) ?: transportEnvId)?.let { access.byEnvironment[it] }?.canOperate == true,
                responseCapability = if (requestState == InboxRequestState.READY) meta?.responseCapability ?: InboxResponseCapability.LIVE else InboxResponseCapability.OTHER,
                requestState = requestState,
                decisionOptions = decisionOptions,
                decisionRecommended = meta?.recommended,
                handoffActions = handoffActions,
                handoffLocation = meta?.handoffLocation,
                handoffKind = meta?.handoffKind ?: InboxHandoffKind.STEP,
                handoffCanTarget = true,
                secretKind = meta?.secretKind ?: InboxSecretKind.SECRET,
                secretPendingHandoff = kind == InboxQueueKind.SECRET && meta?.secretPendingHandoff == true && item.id !in openedSecrets,
                secretProviders = secretProviders,
                secretPlaceholder = meta?.secretPlaceholder,
                secretCanAnswer = kind == InboxQueueKind.SECRET,
                secretPrivacyNote = secretPrivacyNote,
            ).let { summary -> load?.request?.takeIf { requestState == InboxRequestState.READY }?.fill(summary) ?: summary }.let { shown ->
                val human = openedHandoffs[item.id]?.takeIf { it.requestId == shown.requestId }?.human
                if (human == null) shown else shown.copy(handoffOpened = true, handoffHuman = human, handoffLocation = human.location)
            }
        }
        return InboxQueueSnapshot(items = items, isLoading = snap.isLoading)
    }

    override val inboxQueue: StateFlow<InboxQueueSnapshot> = combine(
        runtime.workspaceFlow,
        openedSecretIds,
        openedHandoffsById,
        requestLoader.loads,
        ThreadHostAccessStore.snapshot,
    ) { snap, openedSecrets, openedHandoffs, loads, access ->
        val liveIds = snap.inboxItems.mapTo(HashSet(snap.inboxItems.size * 2)) { it.id }
        if (openedHandoffs.keys.any { it !in liveIds }) {
            openedHandoffsById.update { it.filterKeys { id -> id in liveIds } }
        }
        buildInboxQueueSnapshot(snap, openedSecrets, openedHandoffs.filterKeys { it in liveIds }, loads, access)
    }.stateInWhileSubscribedOnDemand(runtime.scope, InboxQueueSnapshot()) {
        buildInboxQueueSnapshot(
            runtime.workspaceFlow.value, openedSecretIds.value, openedHandoffsById.value, requestLoader.loads.value, ThreadHostAccessStore.snapshot.value,
        )
    }

    override fun openInboxRequest(itemId: String) = requestLoader.open(itemId)
    override fun closeInboxRequest(itemId: String) = requestLoader.close(itemId)
    override fun retryInboxRequest(itemId: String) = requestLoader.retry(itemId)

    init {
        ThreadControlOperationsRegistry.register(inboxQueue, this)
    }

    private fun resolveRefTransportAndMachine(ref: InboxRequestRef): Pair<String?, JSONObject?> {
        val meta = runtime.inboxResolutionMeta(ref.itemId) ?: runtime.inboxResolutionMeta(ref.requestId)
        val remoteNode = meta?.remoteMachineNodeId
            ?: ref.machineId.takeIf { it.isNotBlank() && it != ref.environmentId }
        return runtime.resolveTransportAndMachine(
            targetEnvironmentId = meta?.environmentId?.ifBlank { null } ?: ref.environmentId.ifBlank { null },
            remoteMachineNodeId = remoteNode,
            remoteMachineName = meta?.remoteMachineName,
            wireRemoteMachineNodeId = meta?.wireRemoteMachineNodeId,
        )
    }

    private fun refParams(ref: InboxRequestRef, machineRef: JSONObject?, block: JSONObject.() -> Unit = {}): JSONObject =
        JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .apply(block)
            .apply { machineRef?.let { put("machine", it) } }

    private suspend inline fun threadActionRpc(
        threadId: String,
        method: String,
        extra: JSONObject.(HostScopedThreadId) -> Unit = {},
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).apply { extra(scoped) }
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, method, params)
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
        return actions.resolveRequestOrQueue(transportEnv, ref.threadId, refParams(ref, machineRef) { put("outcome", normalized) })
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
        val params = refParams(ref, machineRef) {
            put("outcome", "answered")
            put("text", flatText)
            put("answers", answersObj)
        }
        return actions.resolveRequestOrQueue(transportEnv, ref.threadId, params)
    }

    override suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String): CoreActionResult {
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val meta = runtime.inboxResolutionMeta(ref.itemId) ?: runtime.inboxResolutionMeta(ref.requestId)
        val isResend = meta?.rawKind.equals("resend", ignoreCase = true) || optionId == "resend" || optionId == "dropped"
        val params = refParams(ref, machineRef) {
            if (isResend && (optionId == "resend" || optionId == "dropped")) {
                put("outcome", optionId)
            } else {
                put("outcome", "decided")
                put("optionId", optionId)
            }
        }
        return actions.resolveRequestOrQueue(transportEnv, ref.threadId, params)
    }

    override suspend fun openInboxHandoff(ref: InboxRequestRef): CoreValueResult<InboxHandoffHuman> {
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val meta = runtime.inboxResolutionMeta(ref.itemId) ?: runtime.inboxResolutionMeta(ref.requestId)
        val rawKind = meta?.rawKind?.lowercase().orEmpty()
        val location = requestLoader.loads.value[ref.itemId]?.request?.takeIf { it.requestId == ref.requestId }?.handoffLocation ?: meta?.handoffLocation
        val gen = handoffOpenGenById.compute(ref.itemId) { _, prev -> (prev ?: 0L) + 1L } ?: 1L
        // Host `handoff_take_over` strictly validates `RequestKind::Handoff` and refuses
        // `RequestKind::Signin`, so opening a signin card only marks it locally.
        if (rawKind == "signin") {
            val human = InboxHandoffHuman(location = location ?: InboxHandoffHuman.DEFAULT_LOCATION)
            if (handoffOpenGenById[ref.itemId] == gen &&
                runtime.workspaceFlow.value.inboxItems.any { it.id == ref.itemId }
            ) {
                openedHandoffsById.update { it + (ref.itemId to OpenedHandoff(ref.requestId, human)) }
            }
            return CoreValueResult.Success(human)
        }
        return when (
            val res = runtime.performRoutedRpc(
                transportEnv,
                "handoff_take_over",
                refParams(ref, machineRef),
                "crq-${UUID.randomUUID()}",
            )
        ) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val human = parseHandoffHumanFromJson(res.value, location)
                if (handoffOpenGenById[ref.itemId] == gen &&
                    runtime.workspaceFlow.value.inboxItems.any { it.id == ref.itemId }
                ) {
                    openedHandoffsById.update { it + (ref.itemId to OpenedHandoff(ref.requestId, human)) }
                }
                CoreValueResult.Success(human)
            }
        }
    }

    override suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction): CoreActionResult {
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val meta = runtime.inboxResolutionMeta(ref.itemId) ?: runtime.inboxResolutionMeta(ref.requestId)
        val rawKind = meta?.rawKind?.lowercase().orEmpty()
        if (action == InboxHandoffAction.OPENED) {
            return when (val opened = openInboxHandoff(ref)) {
                is CoreValueResult.Success -> CoreActionResult.Accepted
                is CoreValueResult.Failure -> if (opened.isUnavailable) {
                    CoreActionResult.Unavailable(opened.message)
                } else {
                    CoreActionResult.Rejected(opened.message)
                }
            }
        }
        val outcome = when (action) {
            InboxHandoffAction.COMPLETED, InboxHandoffAction.OPENED -> "accept"
            InboxHandoffAction.ALLOW_SESSION -> "acceptForSession"
            InboxHandoffAction.ALLOW_ALWAYS -> "acceptAlways"
            // Host `resolve_request` accepts ONLY Accept|Cancel for RequestKind::Handoff (Decline is rejected),
            // whereas RequestKind::Signin accepts Decline.
            InboxHandoffAction.DECLINED -> if (rawKind == "handoff") "cancel" else "decline"
            InboxHandoffAction.CANCELLED -> "cancel"
        }
        val result = actions.resolveRequestOrQueue(transportEnv, ref.threadId, refParams(ref, machineRef) { put("outcome", outcome) })
        if (result == CoreActionResult.Accepted) {
            handoffOpenGenById.compute(ref.itemId) { _, prev -> (prev ?: 0L) + 1L }
            openedHandoffsById.update { it - ref.itemId }
        }
        return result
    }

    override suspend fun openInboxSecret(ref: InboxRequestRef): CoreActionResult {
        // GOAT 2 `handoff_take_over` strictly validates `kind == RequestKind::Handoff` and refuses
        // `kind == RequestKind::Secret`. Secret requests are answered directly via `answer_secret_request`.
        if (ref.requestId.isBlank() || ref.threadId.isBlank()) {
            return CoreActionResult.Rejected("Secret request context is unavailable.")
        }
        openedSecretIds.update { it + ref.itemId }
        return CoreActionResult.Accepted
    }

    override suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply): CoreActionResult {
        val answerJson = when (answer.kind) {
            "save" -> JSONObject().put("type", "save").put("secret", answer.fields["secret"].orEmpty())
            "save_login" -> JSONObject().apply {
                put("type", "save_login")
                put("username", answer.fields["username"].orEmpty())
                put("password", answer.fields["password"].orEmpty())
                answer.fields["authenticatorSetupKey"]?.takeIf { it.isNotBlank() }?.let { put("authenticatorSetupKey", it) }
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
        return actions.rpcToAction(transportEnv, "answer_secret_request", refParams(ref, machineRef) { put("answer", answerJson) })
    }

    // ---- ThreadsListActionsClient ----

    override suspend fun settleThread(threadId: String): CoreActionResult = threadActionRpc(threadId, "settle_thread")

    override suspend fun unsettleThread(threadId: String): CoreActionResult = threadActionRpc(threadId, "unsettle_thread")

    override suspend fun snoozeThread(threadId: String, snoozedUntilEpochMs: Long, wakeLabel: String?): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_SNOOZE_THREAD) {
            put("snoozedUntil", LiveGoatCoreClientProjections.formatRfc3339Utc(snoozedUntilEpochMs))
        }

    override suspend fun unsnoozeThread(threadId: String): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_UNSNOOZE_THREAD)

    override suspend fun stopThread(threadId: String): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_STOP_THREAD)

    override suspend fun markThreadRead(threadId: String, visitedAtEpochMs: Long): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_MARK_READ) { scoped ->
            put("seq", runtime.latestSeqForThread(scoped.compositeId))
        }

    override suspend fun markThreadUnread(threadId: String): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_MARK_READ) { put("seq", 0L) }

    override suspend fun renameThread(threadId: String, title: String): CoreActionResult =
        threadActionRpc(threadId, "rename_thread") { put("title", title.trim()) }

    override suspend fun deleteThread(threadId: String): CoreActionResult = threadActionRpc(threadId, "delete_thread")

    override suspend fun archiveThread(threadId: String): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_ARCHIVE_THREAD) { put("archived", true) }

    override suspend fun pinThread(threadId: String, restoreOrderKey: String?): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_PIN_THREAD) {
            restoreOrderKey?.let { put("orderKey", it) }
        }

    override suspend fun unpinThread(threadId: String): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_UNPIN_THREAD)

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
                currentIdx == 1 -> FractionalOrderKey.between(null, runtime.frames.pinOrderKeyFor(pinnedSiblings[0].id))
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
        if (result == CoreActionResult.Accepted) runtime.frames.setPinOrderKey(scoped.compositeId, orderKey)
        return result
    }

    override suspend fun setThreadAutoSettle(threadId: String, enabled: Boolean): CoreActionResult =
        threadActionRpc(threadId, "set_auto_settle") { put("enabled", enabled) }

    override suspend fun turnThreadIntoProject(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val summary = runtime.workspaceFlow.value.threads.firstOrNull { it.id == scoped.compositeId }
        val params = JSONObject().apply {
            put("title", summary?.title?.takeIf { it.isNotBlank() } ?: scoped.threadId)
            summary?.threadCwd?.takeIf { it.isNotBlank() }?.let { put("workspaceRoot", it) }
        }
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "create_project", params)
    }

    override suspend fun regenerateThreadTitle(threadId: String): CoreActionResult =
        threadActionRpc(threadId, "regenerate_thread_title")

    override suspend fun forkThread(threadId: String, newWorktree: Boolean): Pair<CoreActionResult, String?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).apply {
            if (newWorktree) put("worktree", JSONObject().put("includeUncommitted", true))
        }
        val res = runtime.performRoutedRpc(scoped.environmentId.ifBlank { null }, "fork_thread", params, "crq-${UUID.randomUUID()}")
        return when (res) {
            is CoreValueResult.Failure -> (
                if (res.isUnavailable) CoreActionResult.Unavailable(res.message)
                else CoreActionResult.Rejected(res.message, reason = res.errorCode)
            ) to null
            is CoreValueResult.Success -> {
                val newId = runCatching { JSONObject(res.value).optString("threadId") }.getOrDefault("")
                val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
                val composite = newId.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.format(envId, it) }
                CoreActionResult.Accepted to composite
            }
        }
    }

    override suspend fun discardPendingDraft(draftKey: String): CoreActionResult = CoreActionResult.Accepted

    override suspend fun readSoftDeleteReceipts(environmentId: String): Boolean? =
        when (runtime.performRoutedRpc(environmentId, "list_delete_receipts", JSONObject(), "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> null
            is CoreValueResult.Success -> true
        }

    // ---- PAR-07 ThreadControlOperationsBase hooks ----

    override fun resolveScoped(threadId: String): HostScopedThreadId = runtime.resolveScopedThreadId(threadId)

    override suspend fun dispatchControlRpc(
        scoped: HostScopedThreadId,
        method: String,
        params: JSONObject,
    ): CoreActionResult = actions.rpcToAction(scoped.environmentId.ifBlank { null }, method, params)

    override suspend fun dispatchTurnItemRpc(
        scoped: HostScopedThreadId,
        params: JSONObject,
    ): CoreValueResult<JSONObject> = when (
        val res = runtime.performRoutedRpc(scoped.environmentId.ifBlank { null }, "get_turn_item", params, "crq-${UUID.randomUUID()}")
    ) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> runCatching { CoreValueResult.Success(JSONObject(res.value)) }
            .getOrElse { CoreValueResult.Failure("Malformed get_turn_item response.") }
    }

    override suspend fun dispatchMachineInterestRpc(
        environmentId: String?,
        machineNodeId: String,
        params: JSONObject,
    ): CoreActionResult {
        val cleanExplicitEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        val transportEnv = runtime.resolveRouteTarget(machineNodeId)?.transportEnvironmentId
            ?: cleanExplicitEnv?.let { runtime.resolveRouteTarget(it)?.transportEnvironmentId ?: it }
            ?: runtime.resolveTransportAndMachine(machineNodeId).first
        return actions.rpcToAction(transportEnv, "set_machine_interest", params)
    }

    override suspend fun resyncItem(environmentId: String?, subId: String, itemId: String): CoreActionResult {
        val frame = ThreadControlWireCodec.resyncItemFrame(subId, itemId)
            ?: return CoreActionResult.Rejected("Invalid resync_item parameters.")
        val targetEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        val transportEnv = runtime.resolveRouteTarget(targetEnv)?.transportEnvironmentId
            ?: runtime.resolveTransportAndMachine(targetEnv).first
            ?: targetEnv
        return if (runtime.sendFireAndForgetFrame(transportEnv, frame)) {
            CoreActionResult.Accepted
        } else {
            CoreActionResult.Unavailable("Host is not connected.")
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
            result.add(InboxSecretProvider(id = id, label = entry.optString("label", "").trim().ifEmpty { id }))
        }
        return result
    }
}
