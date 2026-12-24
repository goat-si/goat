package si.goat.mobile.features.threads.launched

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.RustExternalJob
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.core.ffi.RustJobStatus
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.LaunchedGroup

internal const val HOST = "env_1"

internal fun launchedThread(id: String, unread: Boolean = false, status: ThreadListStatus = ThreadListStatus.READY, sequence: Long = 1L, at: Long = 1_000L) =
    LaunchedThread(
        ThreadSummary(
            "$HOST::$id", id, "goat", "Studio", "1m", unreadCount = if (unread) 1 else 0, isRunning = status == ThreadListStatus.WORKING,
            environmentId = HOST, updatedEpochMs = at, threadStatus = status,
        ),
        ThreadListItemMetadata("$HOST::$id", HOST, status = status, hasUnseenCompletion = unread), sequence,
    )

/** Computers that answer when the test says so. */
internal class FakeComputers(var sources: List<LaunchedGroupSource> = emptyList()) : LaunchedThreadsClient {
    class Asked(val source: LaunchedGroupSource, val before: String?, val answer: CompletableDeferred<CoreValueResult<LaunchedGroupPage>> = CompletableDeferred())
    class AskedJob(val params: JSONObject, val answer: CompletableDeferred<CoreValueResult<String>> = CompletableDeferred())

    val pages = mutableListOf<Asked>()
    val jobs = mutableListOf<AskedJob>()
    val plans = mutableListOf<ThreadReadPlan>()
    val sent = mutableListOf<List<String>>()

    /** What the reads of a plan answer. The first one is the read of the group. */
    var refuseGroup = false
    var refusedThreads = emptySet<String>()

    override val groupCounts = MutableStateFlow(emptyMap<String, RustGroupCounts>())
    override val externalJobs = MutableStateFlow(emptyList<ExternalJobItem>())
    override val changedJobs = MutableSharedFlow<ExternalJobRef>(extraBufferCapacity = 8)
    override fun groupSources(coordinatorId: String) = sources
    override suspend fun loadGroupPage(source: LaunchedGroupSource, before: String?) = Asked(source, before).also { pages += it }.answer.await()
    override suspend fun loadExternalJob(environmentId: String, paramsJson: String) = AskedJob(JSONObject(paramsJson)).also { jobs += it }.answer.await()
    override fun launchedThreads(environmentId: String, cards: List<String>) = cards.map { launchedThread(JSONObject(it).getString("id")) }
    override fun sequenceOf(threadId: String): Long? = 1L

    override fun noteReads(plan: ThreadReadPlan): List<ThreadReadRequest> {
        plans += plan
        val covered = plan.groups.values.flatten().toSet()
        return plan.groups.map { (owner, threads) -> request(threads, owner) { refuseGroup } } +
            plan.threadIds.filter { it !in covered }.map { id -> request(listOf(id), null) { id in refusedThreads } }
    }

    private fun request(threads: List<String>, owner: String?, isRefused: () -> Boolean) = ThreadReadRequest(threads, owner) {
        sent += threads
        if (isRefused()) CoreActionResult.Rejected("The computer said no.") else CoreActionResult.Accepted
    }
}

internal fun FakeComputers.Asked.give(vararg threads: LaunchedThread, next: String? = null, remaining: Int = 0) =
    answer.complete(CoreValueResult.Success(LaunchedGroupPage(threads.toList(), next, remaining)))

internal fun source(count: Int, key: String = "g", node: String? = null) = LaunchedGroupSource(HOST, node, key, "lead", count)

internal fun coordinator(total: Long = 0, running: Long = 0, needsYou: Long = 0, unread: Long = 0, children: List<LaunchedThread> = emptyList()) =
    LaunchedGroup(launchedThread("lead").thread, RustGroupCounts(total, running, needsYou, unread), children.map { it.thread.id })

/** The list as it is with [group] and the threads of it that this phone holds. */
internal fun listOf(group: LaunchedGroup, vararg threads: LaunchedThread) = ListedThreads(
    mapOf(group.coordinator.id to group), threads.associate { it.thread.id to it.thread }, threads.associate { it.thread.id to it.metadata!! }, 1,
)

internal fun externalJob(id: String, status: RustJobStatus = RustJobStatus.RUNNING, updatedAt: String = "2026-12-24T10:00:00Z") = ExternalJobItem(
    HOST,
    RustExternalJob(id, "Job $id", "Client", "other", null, null, updatedAt, status, RustGroupCounts(total = 8, running = 2), failed = 0, unavailable = 0),
)

internal fun jobDetail(
    active: List<String> = emptyList(), asks: List<String> = emptyList(), completed: List<String> = emptyList(), next: String? = null, title: String = "Job a",
    pullRequests: Boolean = false,
): String {
    fun card(id: String) = JSONObject().put("id", id).put("title", id).put("needsYou", if (id in asks) JSONObject().put("kind", "question") else JSONObject.NULL)
    val job = JSONObject().put("jobId", "a").put("title", title).put("originClient", JSONObject().put("label", "Client").put("kind", "other"))
        .put("updatedAt", "2026-12-24T12:00:00Z").put("totalThreads", 8).put("runningThreads", active.size).put("needsYouThreads", asks.size)
        .put("failedThreads", 0).put("unreadThreads", 0)
    val pr = JSONObject().put("number", 12).put("url", "https://example.test/pull/12").put("state", "open").put("title", "Fix").put("isDraft", false)
    return JSONObject().put("job", job).put("activeThreads", JSONArray((asks + active).map(::card))).put("completedThreads", JSONArray(completed.map(::card)))
        .put("completedNextCursor", next ?: JSONObject.NULL)
        .put("pullRequests", JSONArray(if (pullRequests) listOf(JSONObject().put("threadId", "x").put("pullRequest", pr)) else emptyList<Any>()))
        .put("artifacts", JSONArray(if (pullRequests) listOf(JSONObject().put("artifactId", "art").put("title", "Report").put("kind", "html")) else emptyList<Any>()))
        .toString()
}
