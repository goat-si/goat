package si.goat.mobile.core.transport

import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.RustGroupPageFilter
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.launched.LaunchedGroupPage
import si.goat.mobile.features.threads.launched.LaunchedGroupSource
import si.goat.mobile.features.threads.launched.LaunchedThread
import si.goat.mobile.features.threads.launched.LaunchedThreadsClient
import si.goat.mobile.features.threads.launched.ThreadReadPlan
import si.goat.mobile.features.threads.launched.ThreadReadRequest

/** [LaunchedThreadsClient] over the live connections. */
internal class LiveLaunchedThreads(
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
) : LaunchedThreadsClient {
    private val held get() = runtime.frames.groupsAndJobs
    override val groupCounts get() = held.groupCounts
    override val externalJobs get() = held.jobs
    override val changedJobs get() = held.changedJobs

    override fun groupSources(coordinatorId: String): List<LaunchedGroupSource> {
        val owner = runtime.resolveScopedThreadId(coordinatorId)
        val counted = held.groupsOf(owner.compositeId).filter { runtime.firstCards.sendsOnlyActive(it.environmentId) }
        if (counted.isNotEmpty()) return counted.map {
            LaunchedGroupSource(it.environmentId, it.group.nodeId, it.group.groupKey, it.group.ownerThreadId, it.group.counts.total.toInt())
        }
        // An older host says with its first answer how many finished threads of a coordinator it holds back.
        val nodes = runtime.frames.localNodeIdToEnvironmentIdSnapshot()
        return runtime.frames.cardPagesFor(null, null).mapNotNull { page ->
            val parent = page.parentThreadId?.trim()?.ifEmpty { null } ?: return@mapNotNull null
            val node = page.nodeId?.trim()?.ifEmpty { null }
            val machine = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(node, nodes) ?: page.environmentId
            val rawParent = HostScopedThreadId.parse(parent, machine).threadId
            if (page.remaining <= 0 || rawParent != owner.threadId || machine != owner.environmentId) return@mapNotNull null
            LaunchedGroupSource(
                page.environmentId, node?.takeUnless { runtime.frames.isLocalEnvironmentNode(page.environmentId, it) }, null, rawParent, page.remaining,
            )
        }
    }

    override suspend fun loadGroupPage(source: LaunchedGroupSource, before: String?): CoreValueResult<LaunchedGroupPage> {
        val page = if (source.groupKey != null) {
            JSONObject(DirectThreadGroupsUniFfi.groupPageJson(source.groupKey, source.nodeId, RustGroupPageFilter.ALL, before))
        } else {
            JSONObject().put("kind", "children").put("parentThreadId", source.parentThreadId).put("before", before ?: JSONObject.NULL)
                .apply { source.nodeId?.let { put("nodeId", it) } }
        }
        val answer = withTimeoutOrNull(PAGE_TIMEOUT_MS) {
            held.ask(source.environmentId, page) { subId ->
                runtime.sendFireAndForgetFrame(source.environmentId, JSONObject().put("type", "unsubscribe").put("subId", subId))
            }
        }
        return when (answer) {
            null -> CoreValueResult.Failure("The computer did not answer in time.", isUnavailable = true)
            is CoreValueResult.Failure -> answer
            is CoreValueResult.Success -> CoreValueResult.Success(
                LaunchedGroupPage(
                    answer.value.cards.mapNotNull { read(source.environmentId, it) },
                    answer.value.page?.let { if (it.isNull("before")) null else it.optString("before").ifBlank { null } },
                    answer.value.page?.optInt("remaining", 0)?.coerceAtLeast(0) ?: 0,
                ),
            )
        }
    }

    override suspend fun loadExternalJob(environmentId: String, paramsJson: String): CoreValueResult<String> =
        when (val answer = runtime.performCanonicalRpc(environmentId, "external_job_detail", JSONObject(paramsJson), null)) {
            is CoreValueResult.Failure -> answer
            is CoreValueResult.Success -> CoreValueResult.Success(
                runCatching { JSONObject(answer.value) }.getOrNull()?.let { (it.optJSONObject("externalJobDetail") ?: it).toString() }.orEmpty(),
            )
        }

    override fun launchedThreads(environmentId: String, cards: List<String>): List<LaunchedThread> =
        cards.mapNotNull { card -> runCatching { JSONObject(card) }.getOrNull()?.let { read(environmentId, it) } }

    private fun read(environmentId: String, card: JSONObject): LaunchedThread? {
        val projects = runtime.frames.projectsForEnvironment(environmentId)
        val names = projects.associate { it.id to it.title }
        val nodes = runtime.frames.localNodeIdToEnvironmentIdSnapshot()
        val hostName = runtime.workspaceFlow.value.hosts.firstOrNull { it.id == environmentId }?.name ?: environmentId
        val now = runtime.clockMs()
        val thread = LiveThreadCardParser.parseThreadCard(environmentId, hostName, names, card, now, nodes)?.first ?: return null
        val metadata = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            environmentId, thread.id, thread.environmentId, names, projects.associate { it.id to it.workspaceRoot }, card, now, nodes,
        )
        val sequence = card.optLong("appliedSeq", 0L)
        if (sequence > 0L) runtime.latestSeqByThread.merge(thread.id, sequence, ::maxOf)
        return LaunchedThread(thread, metadata, sequence)
    }

    override fun sequenceOf(threadId: String): Long? =
        runtime.latestSeqByThread[runtime.resolveScopedThreadId(threadId).compositeId]?.takeIf { it > 0L }

    override fun noteReads(plan: ThreadReadPlan): List<ThreadReadRequest> {
        val requests = ArrayList<ThreadReadRequest>()
        val covered = HashSet<String>()
        for ((ownerId, known) in plan.groups) {
            for (group in held.groupsOf(runtime.resolveScopedThreadId(ownerId).compositeId)) {
                if (group.group.counts.unread <= 0L || !runtime.firstCards.sendsOnlyActive(group.environmentId)) continue
                val name = runtime.workspaceFlow.value.hosts.firstOrNull { it.id == group.machineId }?.name
                val params = held.markReadParams(group, name) ?: continue
                val threads = known.filter { runtime.resolveScopedThreadId(it).environmentId == group.machineId }
                covered += threads
                requests += request(threads, ownerId, group.environmentId, METHOD_MARK_GROUP_READ, params)
            }
        }
        return requests + plan.threadIds.filter { it !in covered }.map(::noteOne)
    }

    private fun noteOne(threadId: String): ThreadReadRequest {
        val scoped = runtime.resolveScopedThreadId(threadId)
        // A guess would hide news that nobody saw, or do nothing.
        val sequence = sequenceOf(threadId) ?: return ThreadReadRequest(listOf(threadId)) { CoreActionResult.Unavailable(NOT_LOADED) }
        val (transport, machine) = runtime.resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
        val params = JSONObject().put("threadId", scoped.threadId).put("seq", sequence).apply { machine?.let { put("machine", it) } }
        return request(listOf(threadId), null, transport, LiveGoatCoreClient.METHOD_MARK_READ, params)
    }

    private fun request(threadIds: List<String>, ownerId: String?, environmentId: String?, method: String, params: JSONObject): ThreadReadRequest {
        val noted = threadIds.associate { runtime.resolveScopedThreadId(it).compositeId to sequenceOf(it) }
        return ThreadReadRequest(threadIds, ownerId) { visitedAt ->
            actions.rpcToAction(environmentId, method, params).also { result ->
                if (result == CoreActionResult.Accepted) for ((id, sequence) in noted) {
                    if (sequenceOf(id) == sequence) runtime.frames.markThreadVisitedLocally(id, visitedAt)
                }
            }
        }
    }

    companion object {
        const val METHOD_MARK_GROUP_READ = "mark_group_read"
        const val NOT_LOADED = "This thread is still loading. Try again in a moment."
        private const val PAGE_TIMEOUT_MS = 20_000L
    }
}
