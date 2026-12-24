package si.goat.mobile.features.threads.agents

import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.resolveThreadChildKind
import si.goat.mobile.features.threads.list.childThreadPreview
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Projected subagent roster for [ThreadAgentsSheetContent] and the Thread Detail floating capsule,
 * matching RN `packages/client-runtime/src/state/threadSubagents.ts` (`deriveThreadTurnSubagents`
 * + `resolveSubagentPillSegment`) and `apps/mobile/src/features/threads/ThreadAgentsSheet.tsx`.
 *
 * Strictly includes ONLY subagents (turn `subagent` items, workflow agents, and active/turn-scoped
 * `task.create`/`delegate_task` subagents) — NEVER launched subthreads (`thread.launch`).
 */
data class ThreadAgentsSheetSections(
    val subagents: List<SubagentEntry>,
    val subthreads: List<SubagentEntry> = emptyList(),
    val turn: ThreadTurnSubagents? = null,
    val turnEvaluated: Boolean = false,
) {
    val allEntries: List<SubagentEntry> get() = subagents
    val totalCount: Int get() = subagents.size
    val isEmpty: Boolean get() = subagents.isEmpty()
    val hasBothKinds: Boolean get() = false
}

/** Filters an arbitrary list of [SubagentEntry] rows to subagents only (never launched subthreads). */
fun groupThreadAgentsEntries(entries: List<SubagentEntry>): ThreadAgentsSheetSections {
    val seenIds = HashSet<String>(entries.size)
    val subagents = entries.filter { entry ->
        entry.childKind != ThreadChildKind.SUBTHREAD &&
            entry.childKind != ThreadChildKind.SIDE_CHAT &&
            seenIds.add(entry.id)
    }
    return ThreadAgentsSheetSections(subagents = subagents, subthreads = emptyList())
}

/**
 * Whether [ThreadAgentsSheet] can actually stop [entry] via `stopThreadRun` on its child thread
 * (RN `resolveSubagentStopTarget`, `threadAgentsPresentation.ts:212-259`).
 * An agent the provider runs itself is stopped through its parent (`stop_agents`), and only when the host can name its run.
 * Unresolved remote children are never shown a dead Stop button.
 */
fun canStopAgentSheetEntry(entry: SubagentEntry): Boolean =
    nativeStopTarget(entry) != null || (
        entry.status.isActive &&
            !entry.isProviderNative &&
            !entry.childThreadId.isNullOrBlank() &&
            (entry.remoteHost == null || !entry.childEnvironmentId.isNullOrBlank())
        )

/**
 * Derives the floating capsule [SubagentPillSegment] strictly matching RN
 * `resolveSubagentPillSegment` (`packages/client-runtime/src/state/threadSubagents.ts:95-117`).
 */
fun deriveAgentsCapsulePill(
    sections: ThreadAgentsSheetSections,
    fallbackPill: SubagentPillSegment? = null,
): SubagentPillSegment? {
    if (sections.turnEvaluated) {
        return SubagentRoster.pillSegment(sections.turn)
    }
    if (sections.subagents.isEmpty()) return fallbackPill
    return SubagentRoster.pillSegment(SubagentRoster.derive(emptyList(), sections.subagents))
}

/**
 * Projects turn-scoped subagents of [parentRef] following RN `deriveThreadTurnSubagents`:
 * 1. Turn `subagent` items (provider-native + app-owned + workflow agents, processed oldest->newest
 *    so latest status wins while retaining earliest `startedAtMs`, coalescing across `childThreadId`
 *    arrival so no `subagentId` duplicates).
 * 2. Matching workspace `SUBAGENT` cards (`task.create` / `delegate_task` / `parent.threadId` /
 *    `lineageRelationship == "subagent"` / `kind == "subagent"`) enrich turn entries or join when
 *    referenced by a turn `task.create` card target (placed or unplaced) or still active (`status.isActive`).
 * 3. Launched subthreads (`ThreadChildKind.SUBTHREAD`), side chats (`ThreadChildKind.SIDE_CHAT`),
 *    and historical finished subagents from prior turns are strictly excluded.
 */
fun projectThreadAgentsSheetSections(
    parentRef: GoatThreadRef,
    snapshot: ThreadDetailSnapshot?,
    workspace: WorkspaceSnapshot?,
    metadata: Map<String, ThreadListItemMetadata>,
): ThreadAgentsSheetSections {
    val parentEnv = parentRef.environmentId.trim()
    val parentRawId = HostScopedThreadId.parse(parentRef.threadId, parentEnv).threadId
    val hosts = workspace?.hosts.orEmpty()
    val hostNamesById = hosts.associate { it.id to it.name }

    val subagentsByKey = LinkedHashMap<String, SubagentEntry>()
    val subagentKeyById = HashMap<String, String>()
    val taskTargetRunByChildKey = HashMap<String, String?>()
    val unplacedTaskTargetRunByRawId = HashMap<String, String?>()

    // 1. Turn `subagent` items + `task.create` subagent targets (`snapshot.items` is newest-first;
    //    iterate chronological oldest-first so newer updates win while retaining earliest `startedAtMs`).
    val chronologicalItems = snapshot?.items.orEmpty().asReversed()
    for (item in chronologicalItems) {
        for (target in item.crossThreadCall?.targets.orEmpty()) {
            if (target.childKind != ThreadChildKind.SUBAGENT) continue
            val parsedTarget = HostScopedThreadId.parse(target.threadId, "")
            val rawTargetId = parsedTarget.threadId.takeIf { it.isNotEmpty() } ?: continue
            val isUnplaced = target.nodeId.isNullOrBlank() &&
                target.host.isNullOrBlank() &&
                parsedTarget.environmentId.isBlank()
            if (isUnplaced) {
                unplacedTaskTargetRunByRawId[rawTargetId] = item.runId
            }
            val targetEnv = resolveSubagentItemEnvironmentId(
                explicitEnv = target.nodeId?.trim()?.takeIf { it.isNotEmpty() }
                    ?: parsedTarget.environmentId.takeIf { it.isNotBlank() },
                remoteHost = target.host,
                parentEnv = parentEnv,
                hosts = hosts,
            )
            taskTargetRunByChildKey[childKey(targetEnv ?: parentEnv, rawTargetId)] = item.runId
        }
        val sub = item.subagent ?: continue
        val parsedChild = sub.childThreadId?.trim()?.takeIf { it.isNotEmpty() }
            ?.let { HostScopedThreadId.parse(it, "") }
        val rawChildId = parsedChild?.threadId?.takeIf { it.isNotEmpty() }
        val resolvedEnvId = resolveSubagentItemEnvironmentId(
            explicitEnv = parsedChild?.environmentId?.takeIf { it.isNotBlank() },
            remoteHost = sub.remoteHost,
            parentEnv = parentEnv,
            hosts = hosts,
        )
        val status = mapSubagentRunStatus(sub.status)
        val ts = sub.completedAtEpochMs ?: sub.startedAtEpochMs ?: item.createdAtEpochMs ?: 0L
        val dedupeKey = if (rawChildId != null) {
            childKey(resolvedEnvId ?: parentEnv, rawChildId)
        } else {
            "item:${sub.subagentId}"
        }
        val priorKeyForId = subagentKeyById[sub.subagentId]
        val relocatedPrevious = if (priorKeyForId != null && priorKeyForId != dedupeKey) {
            subagentsByKey.remove(priorKeyForId)
        } else {
            null
        }
        val previous = subagentsByKey[dedupeKey] ?: relocatedPrevious
        val startedAtMs = listOfNotNull(
            relocatedPrevious?.startedAtMs,
            previous?.startedAtMs,
            sub.startedAtEpochMs ?: item.createdAtEpochMs,
        ).filter { it > 0L }.minOrNull()
        val maxUpdatedAtMs = maxOf(relocatedPrevious?.updatedAtMs ?: 0L, previous?.updatedAtMs ?: 0L, ts)
        val mergedChildId = rawChildId ?: previous?.childThreadId ?: relocatedPrevious?.childThreadId
        subagentsByKey[dedupeKey] = SubagentEntry(
            id = sub.subagentId,
            label = sub.title.trim().ifEmpty { previous?.label ?: relocatedPrevious?.label.orEmpty() },
            runId = item.runId ?: previous?.runId ?: relocatedPrevious?.runId,
            status = status,
            startedAtMs = startedAtMs,
            updatedAtMs = maxUpdatedAtMs,
            workflow = sub.workflow ?: previous?.workflow ?: relocatedPrevious?.workflow,
            childThreadId = mergedChildId,
            completedAtMs = sub.completedAtEpochMs ?: previous?.completedAtMs ?: relocatedPrevious?.completedAtMs,
            providerName = sub.providerId ?: previous?.providerName ?: relocatedPrevious?.providerName,
            modelLabel = sub.modelLabel ?: previous?.modelLabel ?: relocatedPrevious?.modelLabel,
            detail = sub.detail ?: previous?.detail ?: relocatedPrevious?.detail,
            remoteHost = sub.remoteHost ?: previous?.remoteHost ?: relocatedPrevious?.remoteHost,
            childKind = ThreadChildKind.SUBAGENT,
            isProviderNative = sub.isProviderNative && mergedChildId == null,
            childEnvironmentId = resolvedEnvId ?: previous?.childEnvironmentId ?: relocatedPrevious?.childEnvironmentId,
        )
        subagentKeyById[sub.subagentId] = dedupeKey
    }

    // 2. Workspace `SUBAGENT` cards: enrich existing turn subagents, include turn `task.create`
    //    subagents with their turn `runId`, and include active background/remote subagents.
    //    NEVER include launched subthreads (`ThreadChildKind.SUBTHREAD`) or historical finished cards.
    for (summary in workspace?.threads.orEmpty()) {
        if (summary.isArchived) continue
        val meta = metadata[summary.id]
        val childKind = resolveThreadChildKind(summary, meta, depth = 0)
        if (childKind != ThreadChildKind.SUBAGENT) continue
        if (!matchesParentThread(summary, meta, parentRawId, parentEnv)) continue

        val parsedChild = HostScopedThreadId.parse(summary.id, summary.environmentId)
        val rawChildId = parsedChild.threadId
        val childEnvId = parsedChild.environmentId.ifBlank { summary.environmentId }.trim()
        val dedupeKey = childKey(childEnvId.ifBlank { parentEnv }, rawChildId)
        val existing = subagentsByKey[dedupeKey]
        val status = mapListStatusToSubagentStatus(summary, meta)
        val hasPlacedTarget = dedupeKey in taskTargetRunByChildKey
        val hasUnplacedTarget = rawChildId in unplacedTaskTargetRunByRawId
        val hasTurnTaskTarget = hasPlacedTarget || hasUnplacedTarget
        if (existing == null && !status.isActive && !hasTurnTaskTarget) continue

        val matchedTaskRunId = if (hasPlacedTarget) {
            taskTargetRunByChildKey[dedupeKey]
        } else {
            unplacedTaskTargetRunByRawId[rawChildId]
        }
        val isRemote = childEnvId.isNotBlank() && parentEnv.isNotBlank() && childEnvId != parentEnv
        val remoteHostName = if (isRemote) {
            meta?.remoteMachineName?.takeIf { it.isNotBlank() }
                ?: summary.environmentName.takeIf { it.isNotBlank() }
                ?: hostNamesById[childEnvId]?.takeIf { it.isNotBlank() }
                ?: childEnvId
        } else {
            null
        }
        val detail = childThreadPreview(summary.lastMessagePreview) ?: meta?.lastError
        val workspaceBranch = !meta?.branchName.isNullOrBlank()
        val workspaceLabel = meta?.branchName?.takeIf { it.isNotBlank() }
            ?: summary.projectName.takeIf { it.isNotBlank() }
        val trimmedSummaryTitle = summary.title.trim()

        val cardEntry = SubagentEntry(
            id = "thread:$childEnvId:$rawChildId",
            label = trimmedSummaryTitle.ifEmpty { "Subagent" },
            runId = matchedTaskRunId,
            status = status,
            startedAtMs = summary.activeRunStartedAtMs ?: meta?.createdAtEpochMs,
            updatedAtMs = summary.updatedEpochMs,
            childThreadId = rawChildId,
            providerName = meta?.providerId ?: summary.providerId,
            detail = detail,
            workspaceLabel = workspaceLabel,
            workspaceBranch = workspaceBranch,
            remoteHost = remoteHostName,
            childKind = ThreadChildKind.SUBAGENT,
            isProviderNative = false,
            childEnvironmentId = childEnvId.ifBlank { null },
        )
        subagentsByKey[dedupeKey] = if (existing != null) {
            val mergedStatus = mergeCardStatusWithTurnStatus(existing.status, cardEntry.status)
            existing.copy(
                label = trimmedSummaryTitle.ifEmpty { existing.label },
                runId = existing.runId ?: cardEntry.runId,
                status = mergedStatus,
                updatedAtMs = maxOf(existing.updatedAtMs, cardEntry.updatedAtMs),
                providerName = existing.providerName ?: cardEntry.providerName,
                detail = existing.detail ?: cardEntry.detail,
                workspaceLabel = existing.workspaceLabel ?: cardEntry.workspaceLabel,
                workspaceBranch = existing.workspaceBranch || cardEntry.workspaceBranch,
                remoteHost = existing.remoteHost ?: cardEntry.remoteHost,
                childEnvironmentId = cardEntry.childEnvironmentId ?: existing.childEnvironmentId,
                isProviderNative = false,
            )
        } else {
            cardEntry
        }
    }

    val runs = if (snapshot != null) {
        buildTurnRunsFromChronological(
            runBoundaries = snapshot.runBoundaries,
            chronologicalItems = chronologicalItems,
            isStreaming = snapshot.isStreaming,
        )
    } else {
        emptyList()
    }
    val turn = SubagentRoster.derive(runs, subagentsByKey.values.toList())
    val turnEvaluated = snapshot != null || turn != null
    return ThreadAgentsSheetSections(
        subagents = turn?.subagents.orEmpty(),
        subthreads = emptyList(),
        turn = turn,
        turnEvaluated = turnEvaluated,
    )
}

private fun mergeCardStatusWithTurnStatus(
    turnStatus: SubagentStatus,
    cardStatus: SubagentStatus,
): SubagentStatus = when {
    cardStatus.isActive || cardStatus == SubagentStatus.FAILED -> cardStatus
    turnStatus.isActive || turnStatus == SubagentStatus.IDLE -> cardStatus
    else -> turnStatus
}

/**
 * Builds chronologically ordered [TurnRun]s matching RN `deriveThreadTurnSubagents`
 * (`packages/client-runtime/src/state/threadSubagents.ts:52-62`):
 * - Queued/unstarted boundaries (`startedAtEpochMs == null` and zero items) keep `startedAtMs = null`
 *   so they never displace the previous turn's agents.
 * - Paginated item-only runs and boundary runs are merged and sorted chronologically by timestamp
 *   before assigning ordinals so older runs never outrank newer turns.
 * - Only explicitly streaming runs, or (when `isStreaming` is true with no streaming item) the
 *   chronologically latest open/unbounded started run, are marked `active`.
 */
internal fun buildTurnRunsFromChronological(
    runBoundaries: List<ThreadRunBoundary>,
    chronologicalItems: List<ThreadFeedItem>,
    isStreaming: Boolean,
): List<TurnRun> {
    data class RunDraft(
        val id: String,
        val startedAtMs: Long?,
        val sortTimestampMs: Long?,
        val discoverySeq: Int,
        val isClosed: Boolean,
        val hasStreamingItem: Boolean,
    )

    val firstItemTsByRunId = HashMap<String, Long>()
    val streamingByRunId = HashSet<String>()
    val orderedItemRunIds = LinkedHashSet<String>()
    for (item in chronologicalItems) {
        val rid = item.runId?.trim()?.takeIf { it.isNotEmpty() } ?: continue
        orderedItemRunIds.add(rid)
        item.createdAtEpochMs?.let { ts ->
            val prev = firstItemTsByRunId[rid]
            if (prev == null || ts < prev) firstItemTsByRunId[rid] = ts
        }
        if (item.isStreaming) streamingByRunId.add(rid)
    }

    val drafts = ArrayList<RunDraft>(maxOf(runBoundaries.size, orderedItemRunIds.size))
    val seenRunIds = HashSet<String>()
    var seq = 0

    // Discover runs from items first (items are chronological oldest -> newest), then any boundary-only runs.
    val boundaryByRunId = LinkedHashMap<String, ThreadRunBoundary>()
    for (boundary in runBoundaries) {
        val rid = boundary.runId.trim().takeIf { it.isNotEmpty() } ?: continue
        boundaryByRunId.putIfAbsent(rid, boundary)
    }
    for (rid in orderedItemRunIds) {
        if (!seenRunIds.add(rid)) continue
        val boundary = boundaryByRunId[rid]
        val ts = boundary?.startedAtEpochMs ?: firstItemTsByRunId[rid]
        drafts.add(
            RunDraft(
                id = rid,
                startedAtMs = ts ?: 0L,
                sortTimestampMs = ts,
                discoverySeq = seq++,
                isClosed = boundary?.finishedAtEpochMs != null,
                hasStreamingItem = rid in streamingByRunId,
            ),
        )
    }
    for ((rid, boundary) in boundaryByRunId) {
        if (!seenRunIds.add(rid)) continue
        val ts = boundary.startedAtEpochMs
        drafts.add(
            RunDraft(
                id = rid,
                startedAtMs = ts,
                sortTimestampMs = ts,
                discoverySeq = seq++,
                isClosed = boundary.finishedAtEpochMs != null,
                hasStreamingItem = rid in streamingByRunId,
            ),
        )
    }
    if (drafts.isEmpty()) return emptyList()

    val sorted = drafts.sortedWith(
        compareBy<RunDraft> { it.startedAtMs == null }
            .thenBy { it.sortTimestampMs ?: Long.MAX_VALUE }
            .thenBy { it.discoverySeq },
    )
    val latestOpenIdx = if (isStreaming && streamingByRunId.isEmpty()) {
        sorted.indexOfLast { it.startedAtMs != null && !it.isClosed }
    } else {
        -1
    }
    return sorted.mapIndexed { ordinal, draft ->
        TurnRun(
            id = draft.id,
            ordinal = ordinal,
            startedAtMs = draft.startedAtMs,
            active = draft.hasStreamingItem || (ordinal == latestOpenIdx),
        )
    }
}

private fun childKey(envId: String, rawChildId: String): String =
    "child:${envId.trim()}:$rawChildId"

private fun resolveSubagentItemEnvironmentId(
    explicitEnv: String?,
    remoteHost: String?,
    parentEnv: String,
    hosts: List<HostConnectionSummary>,
): String? {
    if (!explicitEnv.isNullOrBlank()) return explicitEnv
    val trimmedRemote = remoteHost?.trim()?.takeIf { it.isNotEmpty() }
    if (trimmedRemote == null) return parentEnv.ifBlank { null }
    hosts.firstOrNull { it.id == trimmedRemote }?.let { return it.id }
    val named = hosts.filter { it.name.equals(trimmedRemote, ignoreCase = true) }
    return named.singleOrNull()?.id
}

private fun matchesParentThread(
    summary: ThreadSummary,
    meta: ThreadListItemMetadata?,
    parentRawId: String,
    parentEnv: String,
): Boolean {
    val rawCandidate = meta?.directParentThreadId?.trim()?.takeIf { it.isNotEmpty() }
        ?: meta?.rawLaunchedByThreadId?.trim()?.takeIf { it.isNotEmpty() }
        ?: meta?.takeIf { !it.launchedByDetached }?.launchedByThreadId?.trim()?.takeIf { it.isNotEmpty() }
        ?: summary.parentThreadId?.trim()?.takeIf { it.isNotEmpty() }
        ?: return false
    val candidateEnvHint = if (!meta?.directParentThreadId.isNullOrBlank()) {
        summary.environmentId
    } else {
        meta?.rawLaunchedByEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: meta?.takeIf { !it.launchedByDetached }?.launchedByEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: summary.parentEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: summary.environmentId
    }
    val parsed = HostScopedThreadId.parse(rawCandidate, candidateEnvHint)
    if (parsed.threadId != parentRawId) return false
    val resolvedParentEnv = parsed.environmentId.ifBlank { candidateEnvHint }.trim()
    return parentEnv.isBlank() || resolvedParentEnv.isBlank() || resolvedParentEnv == parentEnv
}

private fun mapSubagentRunStatus(status: SubagentRunStatus): SubagentStatus = when (status) {
    SubagentRunStatus.PENDING -> SubagentStatus.PENDING
    SubagentRunStatus.RUNNING -> SubagentStatus.RUNNING
    SubagentRunStatus.WAITING -> SubagentStatus.WAITING
    SubagentRunStatus.IDLE -> SubagentStatus.IDLE
    SubagentRunStatus.COMPLETED -> SubagentStatus.COMPLETED
    SubagentRunStatus.FAILED -> SubagentStatus.FAILED
    SubagentRunStatus.CANCELLED -> SubagentStatus.CANCELLED
    SubagentRunStatus.INTERRUPTED -> SubagentStatus.INTERRUPTED
}

private fun mapListStatusToSubagentStatus(
    summary: ThreadSummary,
    meta: ThreadListItemMetadata?,
): SubagentStatus = when (meta?.status ?: summary.threadStatus) {
    ThreadListStatus.WORKING -> SubagentStatus.RUNNING
    ThreadListStatus.WAITING, ThreadListStatus.APPROVAL, ThreadListStatus.INPUT, ThreadListStatus.REQUEST ->
        SubagentStatus.WAITING
    ThreadListStatus.FAILED, ThreadListStatus.LIMITED -> SubagentStatus.FAILED
    ThreadListStatus.READY -> if (summary.isRunning) SubagentStatus.RUNNING else SubagentStatus.COMPLETED
    null -> when {
        summary.isRunning -> SubagentStatus.RUNNING
        summary.needsAttention -> SubagentStatus.WAITING
        else -> SubagentStatus.COMPLETED
    }
}
