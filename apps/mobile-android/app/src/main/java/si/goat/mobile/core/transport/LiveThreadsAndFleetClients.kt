package si.goat.mobile.core.transport

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.auth.LiveCloudAndNewTaskCalls
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.stateInWhileSubscribedOnDemand
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsIndexPageResult
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import si.goat.mobile.features.threads.list.LaunchPageSnapshot
import si.goat.mobile.features.threads.list.LaunchPageSourceSnapshot

/**
 * Live implementation of [ThreadsListClient], [FleetHubClient], and [GoatRemoteMachinesSource]
 * for [LiveGoatCoreClient].
 */
internal class LiveThreadsAndFleetClients(
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
    private val cloudAndNewTask: LiveCloudAndNewTaskCalls,
    private val switchActiveHost: suspend (String) -> CoreActionResult,
    private val loadMoreThreadsAction: suspend () -> CoreActionResult,
) : ThreadsListClient, FleetHubClient, GoatRemoteMachinesSource {

    override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>>
        get() = runtime.frames.threadsListMetadata

    private val _pendingDrafts = MutableStateFlow<List<PendingThreadDraft>>(emptyList())
    override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> = _pendingDrafts

    private fun computeFleetHubId(
        activeEnv: String?,
        ws: si.goat.mobile.core.models.WorkspaceSnapshot,
    ): String? = activeEnv?.takeIf { it.isNotBlank() }
        ?: ws.hosts.firstOrNull { it.isActive }?.id
        ?: ws.hosts.firstOrNull()?.id

    private fun computeRemoteMachines(): Map<String, String> {
        val localIds = runtime.pairedHostIds()
        return buildMap {
            for (peer in runtime.frames.fleetState.allMachines()) {
                if (!peer.isLocalHub && peer.nodeId !in localIds) {
                    put(peer.nodeId, peer.name)
                }
            }
        }
    }

    override val fleetHubId: StateFlow<String?> = combine(
        runtime.activeEnvironmentFlow,
        runtime.workspaceFlow,
    ) { activeEnv, ws ->
        computeFleetHubId(activeEnv, ws)
    }.stateInWhileSubscribedOnDemand(runtime.scope, runtime.activeEnvironmentId) {
        computeFleetHubId(runtime.activeEnvironmentFlow.value, runtime.workspaceFlow.value)
    }

    override val remoteMachines: StateFlow<Map<String, String>> = combine(
        runtime.frames.fleetVersion,
        runtime.workspaceFlow,
    ) { _, _ ->
        computeRemoteMachines()
    }.stateInWhileSubscribedOnDemand(runtime.scope, emptyMap()) {
        computeRemoteMachines()
    }

    override suspend fun setFleetHub(id: String): CoreActionResult {
        val trimmed = id.trim()
        if (trimmed.isEmpty()) return CoreActionResult.Rejected("Host ID is required.")
        return switchActiveHost(trimmed)
    }

    override fun currentLaunchPageSources(): List<LaunchPageSourceSnapshot> {
        val pages = runtime.frames.cardPagesFor(null, null)
            .filter { !it.parentThreadId.isNullOrBlank() && it.remaining > 0 }
        if (pages.isEmpty()) return emptyList()
        val localNodeMap = runtime.frames.localNodeIdToEnvironmentIdSnapshot()
        val grouped = LinkedHashMap<String, MutableList<LaunchPageSnapshot>>()
        for (page in pages) {
            val canonicalNode = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(
                page.nodeId?.trim()?.takeIf { it.isNotEmpty() },
                localNodeMap,
            ) ?: page.nodeId?.trim()?.takeIf { it.isNotEmpty() }
            val effectiveNode = canonicalNode?.takeIf { it != page.environmentId }
            grouped.getOrPut(page.environmentId) { mutableListOf() }.add(
                LaunchPageSnapshot(
                    parentThreadId = page.parentThreadId,
                    remaining = page.remaining,
                    totalCount = page.totalCount,
                    before = page.before,
                    nodeId = effectiveNode,
                ),
            )
        }
        return grouped.entries.map { (envId, launches) ->
            LaunchPageSourceSnapshot(
                environmentId = envId,
                crossMachineLaunchSupported = runtime.frames.hostSupportsCapability(envId, "launch_pages/2"),
                launches = launches,
            )
        }
    }

    override suspend fun loadLaunchChildrenPage(
        parentKey: String,
        limit: Int,
    ): CoreActionResult {
        if (runtime.loadLaunchChildrenPage(parentKey)) {
            return CoreActionResult.Accepted
        }
        return when (
            val fallback = loadThreadsIndexPage(
                ThreadsIndexPageRequest(limit = limit),
            )
        ) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> CoreActionResult.Unavailable(fallback.message)
        }
    }

    override suspend fun loadThreadsIndexPage(
        request: ThreadsIndexPageRequest,
    ): CoreValueResult<ThreadsIndexPageResult> {
        val ws = runtime.workspaceFlow.value
        val metadata = threadsListMetadata.value
        val query = request.searchQuery.trim()
        if (query.isNotEmpty()) {
            val envIds = request.environmentId?.let { listOf(it) }
                ?: ws.hosts.filter { it.isOnline || runtime.isConnected(it.id) }.map { it.id }
            return when (val searchRes = cloudAndNewTask.searchThreadMessages(envIds, query)) {
                is CoreValueResult.Failure -> searchRes
                is CoreValueResult.Success -> {
                    val matchedIds = searchRes.value.mapTo(HashSet()) { it.threadId }
                    val filtered = ws.threads.filter { thread ->
                        val rawId = HostScopedThreadId.parse(thread.id, thread.environmentId).threadId
                        (request.environmentId == null || thread.environmentId == request.environmentId) &&
                            (request.projectKey == null || thread.projectName.equals(request.projectKey, ignoreCase = true)) &&
                            (thread.id in matchedIds || rawId in matchedIds || thread.title.contains(query, ignoreCase = true))
                    }
                    CoreValueResult.Success(
                        ThreadsIndexPageResult(
                            threads = filtered,
                            metadataByThreadId = metadata,
                            hasMore = false,
                            hiddenCount = 0,
                            messageMatches = searchRes.value,
                        ),
                    )
                }
            }
        }

        val matchingPages = runtime.frames.cardPagesFor(
            environmentId = request.environmentId,
            projectKey = request.projectKey,
        )
        val remaining = matchingPages.sumOf { it.remaining }
        val filtered = ws.threads.filter { thread ->
            val meta = metadata[thread.id]
            (request.environmentId == null || thread.environmentId == request.environmentId) &&
                (request.projectKey == null ||
                    thread.projectName.equals(request.projectKey, ignoreCase = true) ||
                    meta?.projectId == request.projectKey) &&
                (request.includeSettled || meta?.isSettled != true)
        }
        if (remaining > 0 && request.limit > filtered.size) {
            runtime.loadNextCardPage(
                environmentId = request.environmentId,
                projectKey = request.projectKey,
            )
        } else if (ws.threadPagination.hasMore && request.limit > filtered.size) {
            loadMoreThreadsAction()
        }

        val updatedWs = runtime.workspaceFlow.value
        val updatedMeta = threadsListMetadata.value
        val updatedRemaining = runtime.frames.cardPagesFor(
            environmentId = request.environmentId,
            projectKey = request.projectKey,
        ).sumOf { it.remaining }
        return CoreValueResult.Success(
            ThreadsIndexPageResult(
                threads = updatedWs.threads.filter { thread ->
                    (request.environmentId == null || thread.environmentId == request.environmentId) &&
                        (request.projectKey == null ||
                            thread.projectName.equals(request.projectKey, ignoreCase = true) ||
                            updatedMeta[thread.id]?.projectId == request.projectKey)
                },
                metadataByThreadId = updatedMeta,
                hasMore = updatedRemaining > 0 || updatedWs.threadPagination.hasMore,
                hiddenCount = updatedRemaining,
            ),
        )
    }

    override suspend fun markThreadsRead(
        threadIds: List<String>,
        visitedAtEpochMs: Long,
    ): CoreActionResult {
        if (threadIds.isEmpty()) return CoreActionResult.Accepted
        var lastFailure: CoreActionResult? = null
        var anyAccepted = false
        for (rawId in threadIds) {
            val scoped = runtime.resolveScopedThreadId(rawId)
            val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(
                targetEnvironmentId = scoped.environmentId.ifBlank { null },
            )
            val params = JSONObject()
                .put("threadId", scoped.threadId)
                .put("seq", runtime.latestSeqForThread(scoped.compositeId))
                .apply { machineRef?.let { put("machine", it) } }
            val res = actions.rpcToAction(transportEnv, LiveGoatCoreClient.METHOD_MARK_READ, params)
            if (res == CoreActionResult.Accepted) {
                anyAccepted = true
                runtime.frames.markThreadVisitedLocally(scoped.compositeId, visitedAtEpochMs)
            } else {
                lastFailure = res
            }
        }
        return if (anyAccepted || lastFailure == null) CoreActionResult.Accepted else lastFailure
    }

    override suspend fun acknowledgeThreadWoke(
        threadId: String,
        visitedAtEpochMs: Long,
    ): CoreActionResult = markThreadsRead(listOf(threadId), visitedAtEpochMs)

    private class MutableMachineSummary {
        var total: Int = 0
        var archived: Int = 0
        var running: Int = 0
        var needsYou: Int = 0
    }

    override suspend fun loadShellSummaryCounts(): CoreValueResult<Map<String, ThreadsShellMachineCounts>> {
        val ws = runtime.workspaceFlow.value
        val meta = threadsListMetadata.value
        val fleetByNode = runtime.frames.fleetState.allMachines().associateBy { it.nodeId }
        val accByMachine = LinkedHashMap<String, MutableMachineSummary>(ws.hosts.size + fleetByNode.size + 4)
        for (host in ws.hosts) accByMachine.getOrPut(host.id) { MutableMachineSummary() }
        for (nodeId in fleetByNode.keys) accByMachine.getOrPut(nodeId) { MutableMachineSummary() }
        // Single O(N) pass over threads instead of O(M * N) nested filtering across 100 machines.
        for (t in ws.threads) {
            val machineId = t.environmentId
            if (machineId.isBlank()) continue
            val acc = accByMachine.getOrPut(machineId) { MutableMachineSummary() }
            acc.total += 1
            if (t.isArchived) {
                acc.archived += 1
            } else {
                val status = meta[t.id]?.status
                if (t.isRunning || status == ThreadListStatus.WORKING || status == ThreadListStatus.WAITING) {
                    acc.running += 1
                }
                if (t.needsAttention || status == ThreadListStatus.APPROVAL ||
                    status == ThreadListStatus.INPUT || status == ThreadListStatus.REQUEST
                ) {
                    acc.needsYou += 1
                }
            }
        }
        val counts = LinkedHashMap<String, ThreadsShellMachineCounts>(accByMachine.size)
        for ((machineId, acc) in accByMachine) {
            val fleet = fleetByNode[machineId]
            counts[machineId] = ThreadsShellMachineCounts(
                machineId = machineId,
                totalCards = acc.total,
                archivedCards = acc.archived,
                runningCards = maxOf(acc.running, fleet?.activeThreadCount ?: 0),
                needsYouCards = maxOf(acc.needsYou, fleet?.attentionCount ?: 0),
            )
        }
        return CoreValueResult.Success(counts)
    }
}
