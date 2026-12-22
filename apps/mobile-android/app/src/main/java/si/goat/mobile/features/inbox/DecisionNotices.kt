package si.goat.mobile.features.inbox

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus

/**
 * How long a thread must have waited before its unlisted approval is reported. A thread's card and the inbox arrive
 * separately, so a new approval can be on the card first.
 */
internal const val OLDER_APPROVAL_AGE_MS: Long = 5 * 60_000L

/**
 * Whether the host refused because the request's machine runs an older GOAT 2 (`remote_outdated`).
 *
 * The native client hands over the code and message of a refusal but not its reason (crates/goat2-client-ffi
 * ingest/parser.rs `RawErrorObj`), so the refusal is also known by the start of the host's own sentences, which it does
 * not translate (crates/goat2-host-core/src/mcp/remote_dispatch/ui_control.rs:46-79,140-160).
 */
internal fun isMachineOutdated(reason: String?, message: String): Boolean =
    reason == "remote_outdated" || reason == "failed_precondition" && OUTDATED_SENTENCES.any(message::startsWith)

private val OUTDATED_SENTENCES = listOf("Update GOAT 2 on ", "Update the remote machine to ")

/** Threads a host left out of its inbox because it could not read them (`InboxUnreadable`). [total] can exceed the named ones. */
internal data class InboxUnreadableThreads(val threadIds: List<String>, val total: Int)

internal object InboxUnreadableThreadsStore {
    private val _threads = MutableStateFlow<Map<String, InboxUnreadableThreads>>(emptyMap())
    val threads: StateFlow<Map<String, InboxUnreadableThreads>> = _threads.asStateFlow()

    fun acceptFrame(environmentId: String, frame: JSONObject) {
        // Only a whole list or the last part of a split one says which threads were unreadable.
        if (frame.optJSONObject("part")?.optBoolean("last", false) == false) return
        val unreadable = frame.optJSONObject("unreadable")
        val ids = unreadable?.optJSONArray("threadIds")
            ?.let { rows -> (0 until rows.length()).map(rows::optString).filter { it.isNotBlank() } }.orEmpty()
        val total = maxOf(unreadable?.optInt("total", 0) ?: 0, ids.size)
        _threads.update { if (total == 0) it - environmentId else it + (environmentId to InboxUnreadableThreads(ids, total)) }
    }

    fun clearForTesting() {
        _threads.value = emptyMap()
    }
}

internal data class DecisionThreadRow(val environmentId: String, val threadId: String, val title: String, val machine: String)

/** An answer the host refused for a request that is not the one on screen. */
internal data class DecisionFailedAnswer(val item: InboxQueueItem, val message: String)

/** What the Decisions page says beside its requests (RN DecisionsRouteScreen.tsx:163-201). */
internal data class DecisionNotices(
    val outdated: List<InboxQueueItem> = emptyList(),
    val unreadable: List<DecisionThreadRow> = emptyList(),
    val unreadableMore: Int = 0,
    val failedAnswers: List<DecisionFailedAnswer> = emptyList(),
    val olderApprovals: List<DecisionThreadRow> = emptyList(),
) {
    val hasErrors: Boolean get() = unreadable.isNotEmpty() || unreadableMore > 0
    val isEmpty: Boolean get() = !hasErrors && failedAnswers.isEmpty() && outdated.isEmpty() && olderApprovals.isEmpty()
}

internal fun decisionNotices(
    workspace: WorkspaceSnapshot,
    metadata: Map<String, ThreadListItemMetadata>,
    queue: InboxQueueSnapshot,
    unreadable: Map<String, InboxUnreadableThreads>,
    actions: InboxActionState,
    currentId: String?,
    nowMs: Long,
): DecisionNotices {
    val hosts = workspace.hosts.associateBy { it.id }
    fun reachable(environmentId: String) = hosts[environmentId]?.let(::inboxHostIsOffline) != true
    fun key(environmentId: String, threadId: String) = InboxFleetFanInDedup.canonicalOwnerThreadKey(environmentId, threadId)
    fun row(environmentId: String, threadId: String, thread: ThreadSummary?) = DecisionThreadRow(
        environmentId, threadId, thread?.title?.takeIf { it.isNotBlank() } ?: threadId,
        hosts[environmentId]?.name?.takeIf { it.isNotBlank() } ?: thread?.environmentName.orEmpty(),
    )
    val threads = workspace.threads.associateBy { key(it.environmentId, HostScopedThreadId.parse(it.id).threadId) }

    // Hosts keep their last list here, so one that is no longer paired is left out.
    val unread = unreadable.filterKeys { it in hosts && reachable(it) }
    val unreadRows = unread.flatMap { (environmentId, found) -> found.threadIds.map { row(environmentId, it, threads[key(environmentId, it)]) } }
    val unreadKeys = unreadRows.mapTo(HashSet()) { key(it.environmentId, it.threadId) }

    val items = queue.items + listOfNotNull(queue.checkingItem)
    val listed = items.flatMapTo(HashSet()) { item ->
        val threadId = InboxFleetFanInDedup.rawThreadId(item)
        listOfNotNull(InboxFleetFanInDedup.canonicalOwnerId(item), item.environmentId, item.machineId).map { key(it, threadId) }
    }
    val older = if (queue.isLoading) emptyList() else threads.entries
        .filter { (id, thread) ->
            metadata[thread.id]?.status == ThreadListStatus.APPROVAL && !thread.isArchived && reachable(thread.environmentId) &&
                id !in listed && id !in unreadKeys && thread.updatedEpochMs > 0L && nowMs - thread.updatedEpochMs >= OLDER_APPROVAL_AGE_MS
        }
        .sortedBy { it.value.updatedEpochMs }
        .map { (_, thread) -> row(thread.environmentId, HostScopedThreadId.parse(thread.id).threadId, thread) }

    return DecisionNotices(
        outdated = items.filter { it.id in actions.outdated },
        unreadable = unreadRows,
        unreadableMore = unread.values.sumOf { it.total - it.threadIds.size },
        failedAnswers = items.filter { it.id != currentId && it.id !in actions.outdated }
            .mapNotNull { item -> actions.errors[item.id]?.let { DecisionFailedAnswer(item, it) } },
        olderApprovals = older,
    )
}
