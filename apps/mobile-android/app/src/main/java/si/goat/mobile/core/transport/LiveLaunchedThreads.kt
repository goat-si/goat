package si.goat.mobile.core.transport

import java.util.UUID
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.RustGroupPageFilter
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveGroupsAndJobs
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.launched.ExternalJobItem
import si.goat.mobile.features.threads.launched.ExternalJobRef
import si.goat.mobile.features.threads.launched.LaunchedGroupPage
import si.goat.mobile.features.threads.launched.LaunchedGroupSource
import si.goat.mobile.features.threads.launched.LaunchedThread
import si.goat.mobile.features.threads.launched.LaunchedThreadsClient
import si.goat.mobile.features.threads.launched.PastJobsPage
import si.goat.mobile.features.threads.launched.ThreadReadPlan
import si.goat.mobile.features.threads.launched.ThreadReadRequest

/** [LaunchedThreadsClient] over the live connections. */
internal class LiveLaunchedThreads(
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
) : LaunchedThreadsClient {
    private val held get() = runtime.frames.groupsAndJobs
    override val groupCounts get() = held.groupCounts
    override val unreadProjects get() = held.unreadProjects
    override val externalJobs get() = held.jobs
    override val changedJobs get() = held.changedJobs
    override val threadsOnScreen get() = runtime.threadScreens.ids

    override fun groupSources(coordinatorId: String): List<LaunchedGroupSource> {
        val owner = runtime.resolveScopedThreadId(coordinatorId)
        // While a computer is away its list stays: asking for it fails, which the sheet shows, and nothing looks complete.
        val counted = held.groupsOf(owner.compositeId).filter { runtime.firstCards.mayCountGroups(it.environmentId) }
        if (counted.isNotEmpty()) return counted.map {
            LaunchedGroupSource(it.environmentId, it.group.nodeId, it.group.groupKey, it.group.ownerThreadId, it.group.counts.total.toInt())
        }
        // An older host says with its first answer how many finished threads of a coordinator it holds back.
        val nodes = runtime.frames.localNodeIdToEnvironmentIdSnapshot()
        val heldBack = runtime.frames.cardPagesFor(null, null).mapNotNull { page ->
            val parent = page.parentThreadId?.trim()?.ifEmpty { null } ?: return@mapNotNull null
            val node = page.nodeId?.trim()?.ifEmpty { null }
            val machine = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(node, nodes) ?: page.environmentId
            val rawParent = HostScopedThreadId.parse(parent, machine).threadId
            if (page.remaining <= 0 || rawParent != owner.threadId || machine != owner.environmentId) return@mapNotNull null
            LaunchedGroupSource(
                page.environmentId, node?.takeUnless { runtime.frames.isLocalEnvironmentNode(page.environmentId, it) }, null, rawParent, page.remaining,
            )
        }
        val transport = runtime.resolveTransportAndMachine(owner.environmentId.ifBlank { null }).first
        // While the computer is away it is not known what else there is.
        return if (heldBack.isEmpty() && (transport == null || !runtime.firstCards.hasHello(transport))) listOf(LaunchedGroupSource.unknown(owner.threadId)) else heldBack
    }

    override suspend fun loadGroupPage(source: LaunchedGroupSource, before: String?): CoreValueResult<LaunchedGroupPage> {
        if (source.isUnknown) return CoreValueResult.Failure(NOT_CONNECTED, isUnavailable = true)
        val page = if (source.groupKey != null) {
            if (!runtime.firstCards.sendsOnlyActive(source.environmentId)) return CoreValueResult.Failure(NOT_CONNECTED, isUnavailable = true)
            readJson { DirectThreadGroupsUniFfi.groupPageJson(source.groupKey, source.nodeId, RustGroupPageFilter.ALL, before) }
                ?: return CoreValueResult.Failure(NOT_READABLE)
        } else {
            JSONObject().put("kind", "children").put("parentThreadId", source.parentThreadId).put("before", before ?: JSONObject.NULL)
                .apply { source.nodeId?.let { put("nodeId", it) } }
        }
        return when (val answer = runtime.askForSheetPage(source.environmentId, page)) {
            is CoreValueResult.Failure -> answer
            is CoreValueResult.Success -> CoreValueResult.Success(
                LaunchedGroupPage(
                    answer.value.cards.mapNotNull { runtime.readSheetCard(source.environmentId, it) }, answer.value.before,
                    answer.value.page?.optInt("remaining", 0)?.coerceAtLeast(0) ?: 0,
                ),
            )
        }
    }

    override suspend fun loadExternalJob(environmentId: String, paramsJson: String): CoreValueResult<String> =
        askForJobs(environmentId, "external_job_detail", paramsJson, "externalJobDetail")

    /** The part [key] of the answer. Empty when the answer cannot be read. */
    private suspend fun askForJobs(environmentId: String, method: String, paramsJson: String, key: String): CoreValueResult<String> {
        val params = readJson { paramsJson } ?: return CoreValueResult.Failure(NOT_READABLE)
        return when (val answer = runtime.performCanonicalRpc(environmentId, method, params, null)) {
            is CoreValueResult.Failure -> answer
            is CoreValueResult.Success -> CoreValueResult.Success(
                runCatching { JSONObject(answer.value) }.getOrNull()?.let { (it.optJSONObject(key) ?: it).toString() }.orEmpty(),
            )
        }
    }

    /** Null when the shared core sends something that is no JSON object, or refuses. */
    private inline fun readJson(json: () -> String): JSONObject? = runCatching { JSONObject(json()) }.getOrNull()

    override suspend fun loadPastJobs(environmentId: String, before: String?): CoreValueResult<PastJobsPage> {
        val answer = askForJobs(environmentId, "external_job_list", DirectThreadGroupsUniFfi.pastJobsParamsJson(before), "externalJobList")
        val list = when (answer) {
            is CoreValueResult.Failure -> return answer
            is CoreValueResult.Success -> DirectThreadGroupsUniFfi.parseJobListJson(answer.value)
        } ?: return CoreValueResult.Failure("The computer sent jobs this app cannot read.")
        return CoreValueResult.Success(PastJobsPage(list.jobs.map { ExternalJobItem(environmentId, it) }, list.nextCursor))
    }

    override suspend fun markJobRead(job: ExternalJobRef): CoreActionResult {
        val params = JSONObject().put("jobId", job.jobId)
        return when (val answer = runtime.performCanonicalRpc(job.environmentId, METHOD_MARK_JOB_READ, params, UUID.randomUUID().toString())) {
            is CoreValueResult.Failure ->
                if (answer.isUnavailable) CoreActionResult.Unavailable(answer.message) else CoreActionResult.Rejected(answer.message, reason = answer.errorCode)
            is CoreValueResult.Success -> {
                // Threads on other machines can fail one by one.
                val failed = runCatching { JSONObject(answer.value) }.getOrNull()?.optJSONObject("externalJobAction")?.optJSONArray("failed")?.optJSONObject(0)
                if (failed == null) CoreActionResult.Accepted else CoreActionResult.Rejected(failed.optString("message"))
            }
        }
    }

    override fun launchedThreads(environmentId: String, cards: List<String>): List<LaunchedThread> =
        cards.mapNotNull { card -> runCatching { JSONObject(card) }.getOrNull()?.let { runtime.readSheetCard(environmentId, it) } }

    /** The newest sequence the computer sent. For a thread whose card on screen did not say one. */
    private fun sequenceOf(threadId: String): Long =
        runtime.latestSeqByThread[runtime.resolveScopedThreadId(threadId).compositeId] ?: 0L

    override fun noteReads(plan: ThreadReadPlan): List<ThreadReadRequest> {
        val requests = ArrayList<ThreadReadRequest>()
        val covered = HashSet<String>()
        for ((ownerId, read) in plan.groups) for (shown in read.groups) {
            if (shown.group.counts.unread <= 0L || !runtime.firstCards.mayCountGroups(shown.environmentId)) continue
            val threads = read.threads.filterKeys { runtime.resolveScopedThreadId(it).environmentId == shown.machineId }
            val name = runtime.workspaceFlow.value.hosts.firstOrNull { it.id == shown.machineId }?.name
            val params = readJson { DirectThreadGroupsUniFfi.markGroupReadParamsJson(shown.group, name) }
            // Its counts can not be kept for later, but its threads on this phone can: they are read one by one.
            if (params == null || !runtime.firstCards.sendsOnlyActive(shown.environmentId)) {
                if (shown.group.counts.unread > threads.size) {
                    requests += ThreadReadRequest(emptyList(), ownerId) { CoreActionResult.Unavailable(NOT_CONNECTED) }
                }
                continue
            }
            covered += threads.keys
            requests += request(threads, ownerId, shown.environmentId, METHOD_MARK_GROUP_READ, params)
        }
        return requests + runtime.readMarks.note(plan.threads.filterKeys { it !in covered })
    }

    /** [threads] are what the request covers, each with the sequence it is read up to. */
    private fun request(threads: Map<String, Long>, ownerId: String?, environmentId: String?, method: String, params: JSONObject): ThreadReadRequest {
        val noted = threads.map { (id, shown) -> runtime.resolveScopedThreadId(id).compositeId to if (shown > 0L) shown else sequenceOf(id) }
        return ThreadReadRequest(threads.keys.toList(), ownerId) { visitedAt ->
            actions.rpcToAction(environmentId, method, params).also { result ->
                if (result == CoreActionResult.Accepted) for ((id, sequence) in noted) {
                    if (sequenceOf(id) <= sequence) runtime.frames.markThreadVisitedLocally(id, visitedAt)
                }
            }
        }
    }

    companion object {
        const val METHOD_MARK_GROUP_READ = "mark_group_read"
        const val METHOD_MARK_JOB_READ = "external_job_mark_read"
        const val NOT_LOADED = "This thread is still loading. Try again in a moment."
        const val NOT_READABLE = "This list could not be read."
        const val NOT_CONNECTED = "Host is not connected."
        const val PAGE_TIMEOUT_MS = 20_000L
    }
}

/** Asks a computer for one page that does not enter the thread list. */
internal suspend fun LiveGoatCoreClientRuntime.askForSheetPage(environmentId: String, page: JSONObject): CoreValueResult<LiveGroupsAndJobs.SheetAnswer> =
    withTimeoutOrNull(LiveLaunchedThreads.PAGE_TIMEOUT_MS) {
        frames.groupsAndJobs.ask(environmentId, page) { subId ->
            sendFireAndForgetFrame(environmentId, JSONObject().put("type", "unsubscribe").put("subId", subId))
        }
    } ?: CoreValueResult.Failure("The computer did not answer in time.", isUnavailable = true)

/** The cursor of the next page. */
internal val LiveGroupsAndJobs.SheetAnswer.before: String? get() = page?.let { if (it.isNull("before")) null else it.optString("before").ifBlank { null } }

/** Reads a card of such a page with the parser of the thread list. */
internal fun LiveGoatCoreClientRuntime.readSheetCard(environmentId: String, card: JSONObject): LaunchedThread? {
    val projects = frames.projectsForEnvironment(environmentId)
    val names = projects.associate { it.id to it.title }
    val nodes = frames.localNodeIdToEnvironmentIdSnapshot()
    val hostName = workspaceFlow.value.hosts.firstOrNull { it.id == environmentId }?.name ?: environmentId
    val now = clockMs()
    val thread = LiveThreadCardParser.parseThreadCard(environmentId, hostName, names, card, now, nodes)?.first ?: return null
    val metadata = LiveGoatCoreClientCardMetadata.parseCardMetadata(
        environmentId, thread.id, thread.environmentId, names, projects.associate { it.id to it.workspaceRoot }, card, now, nodes,
    )
    val sequence = card.optLong("appliedSeq", 0L)
    if (sequence > 0L) latestSeqByThread.merge(thread.id, sequence, ::maxOf)
    return LaunchedThread(thread, metadata, sequence)
}
