package si.goat.mobile.features.threads.list

import si.goat.mobile.core.ffi.RustMainGroupKind
import si.goat.mobile.core.rpc.ThreadItemIds
import si.goat.mobile.features.threads.launched.GroupRead
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadProjectLabel
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary

/** Whether the title, project or machine of [thread] has [needle], which is in lower case (RN threadSearch.ts:258-279). */
internal fun matchesNameOrPlace(thread: ThreadSummary, needle: String): Boolean =
    listOf(thread.title, thread.projectName, thread.environmentName).any { needle in it.lowercase() }

/**
 * The matches by the id their thread has in the list. A host names the thread by its own id, while a listed one also
 * carries its machine.
 */
internal fun messageMatchesByListedId(
    matches: Collection<ThreadMessageSearchMatch>,
    listedIds: Set<String>,
): Map<String, ThreadMessageSearchMatch> = buildMap {
    for (match in matches) {
        val named = HostScopedThreadId.parse(match.threadId, match.environmentId)
        val id = listOf(match.threadId, HostScopedThreadId.format(named.environmentId, named.threadId)).firstOrNull { it in listedIds }
        if (id != null) putIfAbsent(id, match)
    }
}

/** The message to open the thread at, or null when the host named none: its reader then fills in "hit-" and a number. */
internal fun matchedMessageId(match: ThreadMessageSearchMatch): String? =
    match.messageId.takeUnless { it.isBlank() || it.startsWith("hit-") || match.source == "title" }?.let { ThreadItemIds.wanted(it, match.runId) }

internal fun resolveRawStatus(thread: ThreadSummary, meta: ThreadListItemMetadata?): ThreadListStatus =
    ThreadsLiveStatusReconciler.resolveLiveRawStatus(thread, meta)

internal fun isThreadSnoozed(thread: ThreadSummary, meta: ThreadListItemMetadata?, nowEpochMs: Long): Boolean {
    val until = meta?.snoozedUntilEpochMs ?: thread.snoozedUntilEpochMs
    return until != null && until > nowEpochMs
}

internal fun isThreadSnoozed(meta: ThreadListItemMetadata?, nowEpochMs: Long): Boolean =
    meta?.snoozedUntilEpochMs != null && meta.snoozedUntilEpochMs > nowEpochMs

internal fun isThreadSettled(thread: ThreadSummary, meta: ThreadListItemMetadata?): Boolean =
    if (meta != null) meta.isSettled && !meta.hasQueuedMessages else thread.isSettled

internal fun isThreadSettled(meta: ThreadListItemMetadata?): Boolean =
    meta?.isSettled == true && !meta.hasQueuedMessages

internal fun isThreadUnread(thread: ThreadSummary, meta: ThreadListItemMetadata?): Boolean =
    meta?.hasUnseenCompletion ?: (thread.unreadCount > 0)

internal fun isThreadWoke(meta: ThreadListItemMetadata?): Boolean {
    val woke = meta?.wokeAtEpochMs ?: return false
    if (meta.isSettled) return false
    val visited = meta.lastVisitedAtEpochMs
    return visited == null || visited < woke
}

/**
 * RN `threadLastPromptAt` (`packages/goat2-client/src/shared/threadSort.ts:34-43`):
 * For wire-parsed cards (`hasParsedPromptTimestamp == true`), strictly returns `lastPromptEpochMs ?: 0L`
 * and NEVER falls back to `lastActivityAt` / `updatedAt`. Synthetic test fixtures without wire metadata
 * fall back to `createdAtEpochMs ?: updatedEpochMs`.
 */
internal fun resolvePromptTimestampMs(thread: ThreadSummary, meta: ThreadListItemMetadata?): Long = when {
    meta?.hasParsedPromptTimestamp == true -> meta.lastPromptEpochMs ?: 0L
    meta?.lastPromptEpochMs != null -> meta.lastPromptEpochMs
    else -> meta?.createdAtEpochMs ?: thread.updatedEpochMs
}

/** RN `sortPinnedThreadsByOrderKey` (`threadSort.ts:382-388`): keyless pinned rows sort by `createdAt` desc. */
internal fun resolvePinnedCreatedTimestampMs(thread: ThreadSummary, meta: ThreadListItemMetadata?): Long = when {
    meta?.hasParsedPromptTimestamp == true -> meta.createdAtEpochMs ?: 0L
    meta?.createdAtEpochMs != null -> meta.createdAtEpochMs
    else -> thread.updatedEpochMs
}

internal fun childState(thread: ThreadSummary, meta: ThreadListItemMetadata?): ThreadListV2LaunchChildState {
    val status = resolveRawStatus(thread, meta)
    return when (status) {
        ThreadListStatus.APPROVAL, ThreadListStatus.INPUT, ThreadListStatus.REQUEST -> ThreadListV2LaunchChildState.ATTENTION
        ThreadListStatus.WORKING, ThreadListStatus.WAITING -> ThreadListV2LaunchChildState.WORKING
        else -> ThreadListV2LaunchChildState.FINISHED
    }
}

/**
 * Adds the projects whose unread threads this phone does not all hold. The computer reads every unread thread of such a project, so one with a
 * loaded unread thread that stays unread, as a pinned one does, is left out.
 */
internal fun PriorityReadPlan.withUnloadedProjects(input: ThreadListV2Input): PriorityReadPlan {
    val counted = input.launched.unreadProjects
    if (!hasReads || counted.isEmpty()) return this
    class Held(val example: ThreadSummary) { var unread = 0L; var isWhole = true }
    val held = HashMap<Pair<String, String>, Held>()
    for (thread in input.threads) {
        val meta = input.metadataByThreadId[thread.id]
        val key = meta?.groupKey.orEmpty()
        if (key.isEmpty() || thread.isArchived) continue
        val group = held.getOrPut(thread.environmentId to key) { Held(thread) }
        if (!isThreadUnread(thread, meta)) continue
        group.unread++
        if (thread.id !in reads.threads) group.isWhole = false
    }
    val wanted = counted.filter { group ->
        val known = held[group.machineId to group.group.groupKey]
        val isInScope = (input.selectedMachineId == null || group.machineId == input.selectedMachineId) && (
            input.selectedProjectKey == null || known != null &&
                threadMatchesProject(known.example, input.selectedProjectKey, input.projectGrouping, input.metadataByThreadId[known.example.id])
            )
        isInScope && known?.isWhole != false && group.group.counts.unread > (known?.unread ?: 0L)
    }
    if (wanted.isEmpty()) return this
    val groups = wanted.groupBy { it.group.groupKey }.mapValues { (_, groups) -> GroupRead(groups) }
    // No row of Priority stands for them, so none comes back when the read fails.
    return copy(reads = reads.copy(groups = reads.groups + groups), rowKeyByThreadId = rowKeyByThreadId + groups.keys.associateWith { "" })
}

internal fun applyTrailingDividers(entries: List<ThreadListV2Entry>): List<ThreadListV2Entry> =
    entries.mapIndexed { index, entry ->
        val next = entries.getOrNull(index + 1)
        val divider = next is ThreadListV2Entry.ThreadRow ||
            (next is ThreadListV2Entry.PendingRow && !next.showPendingDivider)
        when (entry) {
            is ThreadListV2Entry.ThreadRow -> entry.copy(showTrailingDivider = divider)
            is ThreadListV2Entry.PendingRow -> entry.copy(showTrailingDivider = divider)
            else -> entry
        }
    }

internal fun threadScopeKey(thread: ThreadSummary): String = "${thread.environmentId}:${thread.id}"

internal fun extractFolderName(workspaceRoot: String?): String? =
    ThreadProjectLabel.folderLabel(workspaceRoot)

/**
 * How much of what the filters of [input] leave is on this phone. A thread without a project can still belong to one by its folder, so its group
 * counts for every project.
 */
internal fun fillScopeOf(input: ThreadListV2Input): MainListScope {
    if (!input.fill.isActive || input.isDisjointScope) return MainListScope()
    val projectKey = input.selectedProjectKey ?: return input.fill.scope(input.selectedMachineId)
    val keys = MainGroupProjects(input)
    return input.fill.scope(input.selectedMachineId) { group ->
        group.kind == RustMainGroupKind.OTHER || group.kind == RustMainGroupKind.PROJECT && keys.keyOf(group).let { it == null || it == projectKey }
    }
}

/** The project a group of the main list is shown under: by the project's own folder, or else by a thread of it. Null when neither is here. */
internal class MainGroupProjects(private val input: ThreadListV2Input) {
    private val projects = input.projectGrouping.projects.associateBy { it.environmentId to it.id }
    private val byThread: Map<Pair<String, String>, ThreadSummary> by lazy {
        input.threads.associateBy { it.environmentId to input.metadataByThreadId[it.id]?.groupKey.orEmpty() }
    }

    fun keyOf(group: MainGroup): String? = projects[group.machineId to group.projectId]?.let(input.projectGrouping::projectKey)
        ?: byThread[group.machineId to group.id.groupKey]?.let { input.projectGrouping.threadKey(it, input.metadataByThreadId[it.id]) }
}
