package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.stateInWhileSubscribedOnDemand
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.inbox.InboxApprovalRequestKind
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ProviderApprovalOption
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.wireName
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.features.threads.resolveLiveThreadRuntime

/** One request a worker of the open thread waits on. [approval] is null when it can only be answered in the worker. */
/** Canonical English of this file; the cards show them in the phone's language. */
internal const val CHILD_RESPONSE_NOT_SENT = "Could not send the response."
internal const val CHILD_WORKER_FALLBACK = "Subagent"

internal data class ChildThreadRequest(
    val ref: InboxRequestRef,
    val threadKey: String,
    val workerTitle: String,
    val summary: String,
    val approval: PendingApproval?,
    val canOperate: Boolean,
    val responding: Boolean = false,
    val closed: Boolean = false,
    val error: String? = null,
)

private data class ChildResponseState(
    val responding: Set<InboxRequestRef> = emptySet(),
    val closed: Set<InboxRequestRef> = emptySet(),
    val errors: Map<InboxRequestRef, String> = emptyMap(),
)

/**
 * Approvals and questions of the open thread's subagents, at any depth (RN `ChildThreadApprovals.tsx` over
 * `childThreadInputsAtom`, `client-runtime/src/state/threadShell.ts:355-390`).
 *
 * Requests come from the inbox queue. `observeThread` on a worker would also claim the active surface and presence
 * for it (`LiveGoatCoreClient.observeThread`), taking both away from the thread the person is reading.
 */
internal class ThreadChildApprovalsController(
    private val threadId: String,
    coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
) {
    private val inbox = coreClient as? InboxQueueClient
    private val local = MutableStateFlow(ChildResponseState())
    private val metadata: StateFlow<Map<String, ThreadListItemMetadata>> =
        (coreClient as? ThreadsListClient)?.threadsListMetadata ?: MutableStateFlow(emptyMap())

    private val queue: StateFlow<InboxQueueSnapshot> = inbox?.inboxQueue ?: MutableStateFlow(InboxQueueSnapshot())
    private val workspace = coreClient.workspace
    private val liveRuntime = { resolveLiveThreadRuntime(coreClient) }

    /** Built only while a screen shows it. */
    val requests: StateFlow<List<ChildThreadRequest>> = combine(
        queue,
        workspace.map { it.threads }.distinctUntilChanged(),
        metadata,
        local,
    ) { _, _, _, _ -> current() }.stateInWhileSubscribedOnDemand(scope, emptyList(), computeOnDemand = ::current)

    // The metadata flow stays silent when the workspace changes with it, so every part is read as it is now.
    private fun current(): List<ChildThreadRequest> {
        val state = local.value
        return collectChildThreadRequests(threadId, queue.value.items, workspace.value.threads, metadata.value).map { request ->
            request.copy(
                responding = request.ref in state.responding,
                closed = request.ref in state.closed,
                error = state.errors[request.ref],
            )
        }
    }

    /** First tap wins; after the host accepts, the card stays busy until the queue drops the request, as in RN. */
    fun respond(ref: InboxRequestRef, decision: ProviderApprovalDecision) {
        val client = inbox ?: return
        val request = requests.value.firstOrNull { it.ref == ref } ?: return
        val approval = request.approval ?: return
        if (!canRespondToApproval(approval, request.canOperate, ref in local.value.responding, ref in local.value.closed, setOf(approval.requestId))) return
        local.update { it.copy(responding = it.responding + ref, errors = it.errors - ref) }
        scope.launch {
            val result = try {
                client.respondInboxApproval(ref, decision.wireName)
            } catch (cancelled: CancellationException) {
                local.update { it.copy(responding = it.responding - ref) }
                throw cancelled
            } catch (_: Throwable) {
                CoreActionResult.Rejected(CHILD_RESPONSE_NOT_SENT)
            }
            if (result == CoreActionResult.Accepted) return@launch
            val closed = result is CoreActionResult.Rejected && result.reason == REQUEST_NOT_FOUND_REASON
            val message = when (result) {
                is CoreActionResult.Rejected -> result.message
                is CoreActionResult.Unavailable -> result.reason
                is CoreActionResult.QueuedOffline -> result.message
                CoreActionResult.Accepted -> null
            }
            local.update {
                it.copy(
                    // A queued answer is sent on reconnect, so a second one could contradict it.
                    responding = if (result is CoreActionResult.QueuedOffline) it.responding else it.responding - ref,
                    closed = if (closed) it.closed + ref else it.closed,
                    errors = if (closed || message == null) it.errors - ref else it.errors + (ref to message),
                )
            }
            if (result is CoreActionResult.QueuedOffline) {
                // The card is answerable again when the computer refuses the saved answer.
                val refusals = liveRuntime()?.outboxSync?.notices?.refused ?: return@launch
                val refusal = refusals.first { all -> all.any { it.entryId == result.outboxId } }.first { it.entryId == result.outboxId }
                local.update { it.copy(responding = it.responding - ref, errors = it.errors + (ref to refusal.message)) }
            }
        }
    }
}

private fun decisionOf(wire: String): ProviderApprovalDecision? = when (wire.trim()) {
    "accept" -> ProviderApprovalDecision.ACCEPT
    "acceptForSession", "accept_for_session" -> ProviderApprovalDecision.ACCEPT_FOR_SESSION
    "acceptAlways", "accept_always" -> ProviderApprovalDecision.ACCEPT_ALWAYS
    "decline" -> ProviderApprovalDecision.DECLINE
    "cancel" -> ProviderApprovalDecision.CANCEL
    else -> null
}

/** Walks subagent links down from [parentThreadId] and returns what those workers wait on, in queue order. */
internal fun collectChildThreadRequests(
    parentThreadId: String,
    queue: List<InboxQueueItem>,
    threads: List<ThreadSummary>,
    metadata: Map<String, ThreadListItemMetadata>,
): List<ChildThreadRequest> {
    // The coordinator answers a routed question itself (RN threadShell.ts:85-90), and a request with a biometric
    // policy keeps its check in the inbox and the worker.
    val waiting = queue.filter { item ->
        item.kind == InboxQueueKind.APPROVAL || (item.kind == InboxQueueKind.QUESTION && !item.routedToAgent)
    }
    if (waiting.isEmpty()) return emptyList()
    val children = HashMap<Pair<String, String>, MutableList<Pair<Pair<String, String>, ThreadSummary>>>()
    for (thread in threads) {
        val meta = metadata[thread.id]
        val isSubagent = meta == null || meta.isSubagent || meta.lineageRelationship == "subagent"
        val parentId = (meta?.directParentThreadId ?: thread.parentThreadId)?.trim()?.takeIf { it.isNotEmpty() }
        if (!isSubagent || parentId == null) continue
        val key = threadRef(thread.id, thread.environmentId)
        val parent = threadRef(parentId, thread.parentEnvironmentId?.takeIf { it.isNotBlank() } ?: key.first)
        children.getOrPut(parent) { mutableListOf() }.add(key to thread)
    }
    // Preview ids carry no environment, so take it from the thread's own summary.
    val root = threadRef(parentThreadId, threads.firstOrNull { it.id == parentThreadId }?.environmentId.orEmpty())
    val workers = LinkedHashMap<Pair<String, String>, ThreadSummary>()
    val pending = ArrayDeque(listOf(root))
    while (pending.isNotEmpty()) {
        for ((key, thread) in children[pending.removeFirst()].orEmpty()) {
            if (key == root || workers.putIfAbsent(key, thread) != null) continue
            pending.addLast(key)
        }
    }
    if (workers.isEmpty()) return emptyList()
    return waiting.mapNotNull { item ->
        val ref = item.requestRef() ?: return@mapNotNull null
        val key = threadRef(item.threadId, ref.environmentId)
        val worker = workers[key] ?: return@mapNotNull null
        ChildThreadRequest(
            ref = ref,
            threadKey = HostScopedThreadId.format(key.first, key.second),
            workerTitle = worker.title.ifBlank { item.threadTitle }.ifBlank { CHILD_WORKER_FALLBACK },
            summary = item.questions.firstOrNull()?.text ?: item.detail?.takeIf { it.isNotBlank() } ?: item.title,
            approval = if (item.canAnswerHere()) item.toPendingApproval(ref) else null,
            canOperate = item.canOperate && !item.paused && metadata[worker.id]?.canOperate != false,
        )
    }
}

private fun threadRef(id: String, environmentId: String): Pair<String, String> {
    val parsed = HostScopedThreadId.parse(id, environmentId)
    return parsed.environmentId to parsed.threadId
}

/** A shortened request (not LIVE in the queue) must be read in full first, so it is answered in the worker. */
private fun InboxQueueItem.canAnswerHere(): Boolean = kind == InboxQueueKind.APPROVAL && !requiresBiometricPolicy() &&
    (responseCapability == null || responseCapability == InboxResponseCapability.LIVE)

/**
 * The host sends an approval's kind and prompt to the inbox, without the choices the engine offered
 * (`crates/goat2-contracts/src/decision.rs:89-97`). "Allow session" is then left out: the engine may have withheld it,
 * and it would allow more than this one request. The worker's own card has every choice.
 */
private fun InboxQueueItem.toPendingApproval(ref: InboxRequestRef): PendingApproval {
    val approval = PendingApproval(
        requestId = ref.requestId,
        kind = when (approvalRequestKind) {
            InboxApprovalRequestKind.COMMAND -> ProviderRequestKind.COMMAND
            InboxApprovalRequestKind.FILE_READ -> ProviderRequestKind.FILE_READ
            InboxApprovalRequestKind.FILE_CHANGE -> ProviderRequestKind.FILE_CHANGE
            InboxApprovalRequestKind.MCP_ELICITATION -> ProviderRequestKind.MCP_ELICITATION
            InboxApprovalRequestKind.PERMISSION, null -> ProviderRequestKind.PERMISSION
        },
        appName = approvalAppName,
        detail = detail,
        reason = approvalReason?.takeIf { it != detail },
        isTextCut = isTextCut,
        codeCell = codeCell,
    )
    val offered = approvalOptions?.mapNotNull { option ->
        decisionOf(option.decision)?.let { ProviderApprovalOption(it, option.label, option.warning) }
    }?.takeIf { it.isNotEmpty() }
    return approval.copy(
        options = offered ?: resolveApprovalPresentation(approval).options
            .filterNot { it.decision == ProviderApprovalDecision.ACCEPT_FOR_SESSION },
    )
}

/** "Approval from <worker>" cards above the composer (RN `ChildThreadApprovals.tsx:44-125`), each with a way into the worker. */
@Composable
internal fun ThreadChildApprovals(
    requests: List<ChildThreadRequest>,
    onRespond: (InboxRequestRef, ProviderApprovalDecision) -> Unit,
    onOpenWorker: ((String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val openWorker = stringResource(R.string.l10n_ca_open_worker)
    val notSent = stringResource(R.string.l10n_ca_send_failed)
    val unnamed = stringResource(R.string.l10n_ca_subagent)
    requests.forEach { request ->
        // Without a key a press held on one card could answer the request that moved into its place.
        key(request.ref) {
            val approval = request.approval
            val worker = if (request.workerTitle == CHILD_WORKER_FALLBACK) unnamed else request.workerTitle
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        stringResource(if (approval != null) R.string.l10n_ca_approval_from else R.string.l10n_ca_waiting_on_you, worker),
                        style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f).semantics { heading() },
                    )
                    if (onOpenWorker != null) GoatPillButton(openWorker, onClick = { onOpenWorker(request.threadKey) })
                }
                if (approval != null) {
                    ThreadPendingApprovalCard(
                        approval = approval,
                        presentation = resolveApprovalPresentation(approval),
                        canOperateThread = request.canOperate,
                        responding = request.responding,
                        closed = request.closed,
                        compact = true,
                        onRespond = { decision -> onRespond(request.ref, decision) },
                    )
                } else {
                    Text(request.summary, style = PendingNoteStyle, color = colors.foregroundMuted, maxLines = 3, overflow = TextOverflow.Ellipsis)
                }
                request.error?.let { error ->
                    Text(if (error == CHILD_RESPONSE_NOT_SENT) notSent else error, style = PendingNoteStyle, color = colors.danger, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                }
            }
        }
    }
}
