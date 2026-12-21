package si.goat.mobile.features.threads.agents

import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.resolveThreadChildKind
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Grouped sections rendered by [ThreadAgentsSheetContent] so users can immediately scan
 * **Subagents** (`서브에이전트`) separately from **Launched Subthreads** (`하위 스레드`).
 *
 * Faithful port of:
 * - Desktop `apps/web/src/agents/project.ts:11-190` (app-owned local + remote `delegate_task` + provider-native)
 * - RN `apps/mobile/src/features/threads/ThreadAgentsSheet.tsx` & `threadAgentsPresentation.ts:104-121`
 */
data class ThreadAgentsSheetSections(
    val subagents: List<SubagentEntry>,
    val subthreads: List<SubagentEntry>,
) {
    val allEntries: List<SubagentEntry> get() = subagents + subthreads
    val totalCount: Int get() = subagents.size + subthreads.size
    val isEmpty: Boolean get() = subagents.isEmpty() && subthreads.isEmpty()
    val hasBothKinds: Boolean get() = subagents.isNotEmpty() && subthreads.isNotEmpty()
}

/** Partitions an arbitrary list of [SubagentEntry] rows into grouped subagent vs subthread sections. */
fun groupThreadAgentsEntries(entries: List<SubagentEntry>): ThreadAgentsSheetSections {
    val subagents = ArrayList<SubagentEntry>(entries.size)
    val subthreads = ArrayList<SubagentEntry>()
    for (entry in entries) {
        if (entry.childKind == ThreadChildKind.SUBTHREAD) {
            subthreads.add(entry)
        } else {
            subagents.add(entry)
        }
    }
    return ThreadAgentsSheetSections(subagents = subagents, subthreads = subthreads)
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
 * Derives the floating capsule [SubagentPillSegment] aligned 1:1 with [ThreadAgentsSheetSections]
 * so threads with launched subthreads OR remote/local subagents can always open [ThreadAgentsSheet]
 * with matching counts.
 */
fun deriveAgentsCapsulePill(
    sections: ThreadAgentsSheetSections,
    fallbackPill: SubagentPillSegment? = null,
): SubagentPillSegment? {
    if (sections.isEmpty) return fallbackPill
    val total = sections.totalCount
    val liveCount = sections.allEntries.count { it.status.isActive }
    val settledCount = sections.allEntries.count { it.status.isTerminal }
    val noun = when {
        sections.hasBothKinds -> if (total == 1) "item" else "items"
        sections.subthreads.isNotEmpty() -> if (total == 1) "subthread" else "subthreads"
        else -> if (total == 1) "agent" else "agents"
    }
    return when {
        liveCount > 0 -> SubagentPillSegment(
            label = "$liveCount/$total",
            accessibilityLabel = "$liveCount of $total $noun working",
        )
        settledCount > 0 -> SubagentPillSegment(
            label = "$settledCount done",
            accessibilityLabel = "$settledCount $noun done",
        )
        else -> SubagentPillSegment(
            label = "$total",
            accessibilityLabel = "$total $noun",
        )
    }
}

/**
 * Projects all children of [parentRef] into grouped [ThreadAgentsSheetSections]:
 * 1. Turn `subagent` items (provider-native read-only + app-owned subagents, processed oldest->newest
 *    so latest status wins while preserving earliest `startedAtMs`, Desktop `agents/project.ts:137-146`)
 * 2. App-owned child subagents from [workspace] + [metadata] (`parent.threadId` / `lineageRelationship == "subagent"` / remote `delegate_task`)
 * 3. Launched child subthreads from [workspace] + [metadata] (`launchedBy.kind == "launch" && via != "delegate_task"`)
 *
 * Side chats (`sideChatOf != null`) are excluded so they are never misclassified as subagents.
 * Entries sharing `(environmentId, childThreadId)` are deduplicated, enriching turn entries with live card status.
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
    val subagentChildKeys = HashSet<String>()

    // 1. Turn subagent items (`snapshot.items` is newest-first -> iterate chronological oldest-first so
    //    newer updates win while retaining the earliest `startedAtMs`).
    for (item in snapshot?.items.orEmpty().asReversed()) {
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
        val entry = SubagentEntry(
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
        subagentsByKey[dedupeKey] = entry
        if (rawChildId != null) subagentChildKeys.add(dedupeKey)
    }

    // 2. App-owned subagent children + remote task.create + launched subthreads from workspace cards.
    val subthreadsByKey = LinkedHashMap<String, SubagentEntry>()
    for (summary in workspace?.threads.orEmpty()) {
        if (summary.isArchived) continue
        val meta = metadata[summary.id]
        val childKind = resolveThreadChildKind(summary, meta, depth = 0) ?: continue
        if (childKind == ThreadChildKind.SIDE_CHAT) continue
        if (!matchesParentThread(summary, meta, parentRawId, parentEnv)) continue

        val parsedChild = HostScopedThreadId.parse(summary.id, summary.environmentId)
        val rawChildId = parsedChild.threadId
        val childEnvId = parsedChild.environmentId.ifBlank { summary.environmentId }.trim()
        val isRemote = childEnvId.isNotBlank() && parentEnv.isNotBlank() && childEnvId != parentEnv
        val remoteHostName = if (isRemote) {
            meta?.remoteMachineName?.takeIf { it.isNotBlank() }
                ?: summary.environmentName.takeIf { it.isNotBlank() }
                ?: hostNamesById[childEnvId]?.takeIf { it.isNotBlank() }
                ?: childEnvId
        } else {
            null
        }
        val status = mapListStatusToSubagentStatus(summary, meta)
        val detail = summary.lastMessagePreview.takeIf { it.isNotBlank() } ?: meta?.lastError
        val workspaceBranch = !meta?.branchName.isNullOrBlank()
        val workspaceLabel = meta?.branchName?.takeIf { it.isNotBlank() }
            ?: summary.projectName.takeIf { it.isNotBlank() }

        val cardEntry = SubagentEntry(
            id = "thread:$childEnvId:$rawChildId",
            label = summary.title.ifBlank {
                if (childKind == ThreadChildKind.SUBAGENT) "Subagent" else "Subthread"
            },
            runId = null,
            status = status,
            startedAtMs = summary.activeRunStartedAtMs ?: meta?.createdAtEpochMs,
            updatedAtMs = summary.updatedEpochMs,
            childThreadId = rawChildId,
            providerName = meta?.providerId ?: summary.providerId,
            detail = detail,
            workspaceLabel = workspaceLabel,
            workspaceBranch = workspaceBranch,
            remoteHost = remoteHostName,
            childKind = childKind,
            isProviderNative = false,
            childEnvironmentId = childEnvId.ifBlank { null },
        )

        val dedupeKey = childKey(childEnvId.ifBlank { parentEnv }, rawChildId)
        if (childKind == ThreadChildKind.SUBAGENT) {
            val existing = subagentsByKey[dedupeKey]
            subagentsByKey[dedupeKey] = if (existing != null) {
                existing.copy(
                    label = cardEntry.label.ifBlank { existing.label },
                    status = cardEntry.status,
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
            subagentChildKeys.add(dedupeKey)
        } else if (childKind == ThreadChildKind.SUBTHREAD && dedupeKey !in subagentChildKeys) {
            subthreadsByKey.putIfAbsent(dedupeKey, cardEntry)
        }
    }

    val comparator = compareByDescending<SubagentEntry> { it.status.isActive }
        .thenByDescending { it.updatedAtMs }
        .thenBy { it.id }

    return ThreadAgentsSheetSections(
        subagents = subagentsByKey.values.sortedWith(comparator),
        subthreads = subthreadsByKey.values.sortedWith(comparator),
    )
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
    // Respect canonical lineage/launch parent first; never attribute an explicitly detached thread
    // via a stale sidebar display parent.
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
