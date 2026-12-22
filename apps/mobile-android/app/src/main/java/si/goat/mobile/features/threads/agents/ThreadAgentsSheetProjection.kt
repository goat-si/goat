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
import si.goat.mobile.features.threads.resolveThreadChildKind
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
    val subagents = entries.filter {
        it.childKind != ThreadChildKind.SUBTHREAD && it.childKind != ThreadChildKind.SIDE_CHAT
    }
    return ThreadAgentsSheetSections(subagents = subagents, subthreads = emptyList())
}

/**
 * Whether [ThreadAgentsSheet] can actually stop [entry] via `stopThreadRun` on its child thread
 * (RN `resolveSubagentStopTarget`, `threadAgentsPresentation.ts:212-259`).
 * Provider-native subagents and unresolved remote children are never shown a dead Stop button.
 */
fun canStopAgentSheetEntry(entry: SubagentEntry): Boolean =
    entry.status.isActive &&
        !entry.isProviderNative &&
        !entry.childThreadId.isNullOrBlank() &&
        (entry.remoteHost == null || !entry.childEnvironmentId.isNullOrBlank())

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
 *    so latest status wins while retaining earliest `startedAtMs`).
 * 2. Matching workspace `SUBAGENT` cards (`task.create` / `delegate_task` / `parent.threadId` /
 *    `lineageRelationship == "subagent"` / `kind == "subagent"`) enrich turn entries or join when
 *    referenced by a turn `task.create` card target or still active (`status.isActive`).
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
    val taskTargetRunByChildKey = HashMap<String, String?>()

    // 1. Turn `subagent` items + `task.create` subagent targets (`snapshot.items` is newest-first;
    //    iterate chronological oldest-first so newer updates win while retaining earliest `startedAtMs`).
    val chronologicalItems = snapshot?.items.orEmpty().asReversed()
    for (item in chronologicalItems) {
        for (target in item.threadCardTargets) {
            if (target.childKind != ThreadChildKind.SUBAGENT) continue
            val parsedTarget = HostScopedThreadId.parse(target.threadId, "")
            val rawTargetId = parsedTarget.threadId.takeIf { it.isNotEmpty() } ?: continue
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
        val previous = subagentsByKey[dedupeKey]
        val startedAtMs = listOfNotNull(previous?.startedAtMs, sub.startedAtEpochMs ?: item.createdAtEpochMs)
            .filter { it > 0L }
            .minOrNull()
        subagentsByKey[dedupeKey] = SubagentEntry(
            id = sub.subagentId,
            label = sub.title.ifBlank { previous?.label.orEmpty() },
            runId = item.runId ?: previous?.runId,
            status = status,
            startedAtMs = startedAtMs,
            updatedAtMs = maxOf(previous?.updatedAtMs ?: 0L, ts),
            workflow = sub.workflow ?: previous?.workflow,
            childThreadId = rawChildId ?: previous?.childThreadId,
            completedAtMs = sub.completedAtEpochMs ?: previous?.completedAtMs,
            providerName = sub.providerId ?: previous?.providerName,
            modelLabel = sub.modelLabel ?: previous?.modelLabel,
            detail = sub.detail ?: previous?.detail,
            remoteHost = sub.remoteHost ?: previous?.remoteHost,
            childKind = ThreadChildKind.SUBAGENT,
            isProviderNative = sub.isProviderNative && rawChildId == null,
            childEnvironmentId = resolvedEnvId ?: previous?.childEnvironmentId,
        )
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
        val hasTurnTaskTarget = dedupeKey in taskTargetRunByChildKey
        if (existing == null && !status.isActive && !hasTurnTaskTarget) continue

        val isRemote = childEnvId.isNotBlank() && parentEnv.isNotBlank() && childEnvId != parentEnv
        val remoteHostName = if (isRemote) {
            meta?.remoteMachineName?.takeIf { it.isNotBlank() }
                ?: summary.environmentName.takeIf { it.isNotBlank() }
                ?: hostNamesById[childEnvId]?.takeIf { it.isNotBlank() }
                ?: childEnvId
        } else {
            null
        }
        val detail = summary.lastMessagePreview.takeIf { it.isNotBlank() } ?: meta?.lastError
        val workspaceBranch = !meta?.branchName.isNullOrBlank()
        val workspaceLabel = meta?.branchName?.takeIf { it.isNotBlank() }
            ?: summary.projectName.takeIf { it.isNotBlank() }

        val cardEntry = SubagentEntry(
            id = "thread:$childEnvId:$rawChildId",
            label = summary.title.ifBlank { "Subagent" },
            runId = taskTargetRunByChildKey[dedupeKey],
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
                label = cardEntry.label.ifBlank { existing.label },
                status = mergedStatus,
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

    val runs = buildTurnRunsFromSnapshot(snapshot, chronologicalItems)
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

private fun buildTurnRunsFromSnapshot(
    snapshot: ThreadDetailSnapshot?,
    chronologicalItems: List<ThreadFeedItem>,
): List<TurnRun> {
    if (snapshot == null) return emptyList()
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
    val runs = ArrayList<TurnRun>(maxOf(snapshot.runBoundaries.size, orderedItemRunIds.size))
    val seenRunIds = HashSet<String>()
    snapshot.runBoundaries.forEachIndexed { idx, boundary ->
        val rid = boundary.runId.trim().takeIf { it.isNotEmpty() } ?: return@forEachIndexed
        if (!seenRunIds.add(rid)) return@forEachIndexed
        val isOpen = boundary.finishedAtEpochMs == null && (snapshot.isStreaming || rid in streamingByRunId)
        runs.add(
            TurnRun(
                id = rid,
                ordinal = idx,
                startedAtMs = boundary.startedAtEpochMs ?: firstItemTsByRunId[rid] ?: (idx + 1).toLong(),
                active = isOpen,
            ),
        )
    }
    val itemOnlyRuns = orderedItemRunIds.filter { it !in seenRunIds }
    itemOnlyRuns.forEachIndexed { offset, rid ->
        val ordinal = runs.size
        val isLastItemRun = offset == itemOnlyRuns.lastIndex && snapshot.runBoundaries.isEmpty()
        runs.add(
            TurnRun(
                id = rid,
                ordinal = ordinal,
                startedAtMs = firstItemTsByRunId[rid] ?: (ordinal + 1).toLong(),
                active = rid in streamingByRunId || (isLastItemRun && snapshot.isStreaming),
            ),
        )
    }
    return runs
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
