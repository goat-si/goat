package si.goat.mobile.features.threads.agents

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
 * Projects all children of [parentRef] into grouped [ThreadAgentsSheetSections]:
 * 1. Turn `subagent` items (provider-native read-only + app-owned subagents)
 * 2. App-owned child subagents from [workspace] + [metadata] (`parent.threadId` / `lineageRelationship == "subagent"` / remote `delegate_task`)
 * 3. Launched child subthreads from [workspace] + [metadata] (`launchedBy.kind == "launch" && via != "delegate_task"`)
 *
 * Side chats (`sideChatOf != null`) are excluded so they are never misclassified as subagents.
 * Entries sharing a `childThreadId` are deduplicated, enriching turn entries with live card status and remote host.
 */
fun projectThreadAgentsSheetSections(
    parentRef: GoatThreadRef,
    snapshot: ThreadDetailSnapshot?,
    workspace: WorkspaceSnapshot?,
    metadata: Map<String, ThreadListItemMetadata>,
): ThreadAgentsSheetSections {
    val parentEnv = parentRef.environmentId.trim()
    val parentRawId = HostScopedThreadId.parse(parentRef.threadId, parentEnv).threadId
    val hostNamesById = workspace?.hosts.orEmpty().associate { it.id to it.name }

    val subagentsByKey = LinkedHashMap<String, SubagentEntry>()
    val subagentChildThreadIds = HashSet<String>()

    // 1. Turn subagent items from the active thread transcript.
    for (item in snapshot?.items.orEmpty()) {
        val sub = item.subagent ?: continue
        val rawChildId = sub.childThreadId?.trim()?.takeIf { it.isNotEmpty() }
            ?.let { HostScopedThreadId.parse(it, parentEnv).threadId }
        val status = mapSubagentRunStatus(sub.status)
        val ts = sub.startedAtEpochMs ?: item.createdAtEpochMs ?: 0L
        val resolvedEnvId = if (rawChildId != null && sub.remoteHost == null) parentEnv.ifBlank { null } else null
        val entry = SubagentEntry(
            id = sub.subagentId,
            label = sub.title,
            runId = item.runId,
            status = status,
            startedAtMs = sub.startedAtEpochMs ?: item.createdAtEpochMs,
            updatedAtMs = ts,
            workflow = sub.workflow,
            childThreadId = rawChildId,
            completedAtMs = sub.completedAtEpochMs,
            providerName = sub.providerId,
            modelLabel = sub.modelLabel,
            detail = sub.detail,
            remoteHost = sub.remoteHost,
            childKind = ThreadChildKind.SUBAGENT,
            isProviderNative = sub.isProviderNative,
            childEnvironmentId = resolvedEnvId,
        )
        val dedupeKey = rawChildId?.let { "child:$it" } ?: "item:${sub.subagentId}"
        subagentsByKey[dedupeKey] = entry
        if (rawChildId != null) subagentChildThreadIds.add(rawChildId)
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

        val dedupeKey = "child:$rawChildId"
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
            subagentChildThreadIds.add(rawChildId)
        } else if (childKind == ThreadChildKind.SUBTHREAD && rawChildId !in subagentChildThreadIds) {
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

private fun matchesParentThread(
    summary: ThreadSummary,
    meta: ThreadListItemMetadata?,
    parentRawId: String,
    parentEnv: String,
): Boolean {
    val rawCandidate = meta?.directParentThreadId?.trim()?.takeIf { it.isNotEmpty() }
        ?: meta?.launchedByThreadId?.trim()?.takeIf { it.isNotEmpty() }
        ?: meta?.rawLaunchedByThreadId?.trim()?.takeIf { it.isNotEmpty() }
        ?: summary.parentThreadId?.trim()?.takeIf { it.isNotEmpty() }
        ?: return false
    val candidateEnvHint = meta?.launchedByEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
        ?: meta?.rawLaunchedByEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
        ?: summary.parentEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
        ?: summary.environmentId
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
