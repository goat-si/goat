package si.goat.mobile.core.ffi

import org.json.JSONArray
import org.json.JSONObject

/** domains/external_jobs/wire.rs. A field the contract requires throws when it is missing, as it fails there. */
private fun readJob(job: JSONObject): RustExternalJob {
    val client = job.getJSONObject("originClient")
    val counts = RustGroupCounts(job.getLong("totalThreads"), job.getLong("runningThreads"), job.getLong("needsYouThreads"), job.getLong("unreadThreads"))
    val failed = job.getLong("failedThreads")
    val status = when {
        counts.needsYou > 0L -> RustJobStatus.NEEDS_YOU
        counts.running > 0L -> RustJobStatus.RUNNING
        failed > 0L -> RustJobStatus.FAILED
        else -> RustJobStatus.DONE
    }
    return RustExternalJob(
        job.getString("jobId"), job.getString("title"), client.getString("label"), client.getString("kind"), job.standInText("repo"),
        job.standInText("branch"), job.getString("updatedAt"), status, counts, failed, job.optLong("unavailableThreads"),
    )
}

internal fun readJobList(listJson: String): RustJobListPage? = runCatching {
    val page = JSONObject(listJson)
    RustJobListPage(page.getJSONArray("jobs").standInObjects().map(::readJob), page.getLong("total"), page.standInText("nextCursor"))
}.getOrNull()

/** domains/external_jobs/jobs.rs. */
internal class ExternalJobsStandIn : RustExternalJobs {
    private var supported = false
    private var current = false
    private var active = emptyList<RustExternalJob>()
    private var activeTotal = 0L
    private var pastTotal = 0L

    @Synchronized
    override fun setSupported(supported: Boolean) {
        this.supported = supported
        if (supported) return
        current = false
        active = emptyList()
        activeTotal = 0L
        pastTotal = 0L
    }

    @Synchronized override fun isSupported() = supported

    @Synchronized
    override fun applyFrameJson(frameJson: String): List<String>? = runCatching {
        val frame = JSONObject(frameJson)
        val jobs = frame.getJSONArray("active").standInObjects().map(::readJob)
        val total = frame.getLong("activeTotal")
        val past = frame.getLong("pastTotal")
        val changed = frame.getJSONArray("changedJobIds").let { ids -> List(ids.length(), ids::getString) }
        if (!supported) return null
        current = true
        active = jobs.sortedWith(compareBy<RustExternalJob> { it.counts.needsYou == 0L }.thenByDescending { it.updatedAt })
        activeTotal = total
        pastTotal = past
        changed
    }.getOrNull()

    @Synchronized override fun disconnected() { current = false }
    @Synchronized override fun active() = active
    @Synchronized override fun pastTotal() = pastTotal

    @Synchronized
    override fun place(jobId: String?, quiet: Boolean, pinned: Boolean): RustJobThreadPlace = when {
        jobId == null || pinned -> RustJobThreadPlace.OWN_ROW
        active.any { it.jobId == jobId } -> RustJobThreadPlace.ACTIVE_JOB
        quiet && current && activeTotal == active.size.toLong() -> RustJobThreadPlace.ENDED_JOB
        else -> RustJobThreadPlace.OWN_ROW
    }
}

/** domains/external_jobs/sheet.rs. */
internal class JobSheetStandIn : RustJobSheet {
    private class Thread(val card: JSONObject) {
        val key = card.optString("id") to card.optJSONObject("machine")?.standInText("nodeId")
        val needsYou = !card.isNull("needsYou") || card.optLong("openAsks") > 0L
        val text: String get() = card.toString()
    }

    private class Detail(json: JSONObject) {
        val job = readJob(json.getJSONObject("job"))
        val active = threads(json.getJSONArray("activeThreads"))
        val activeTruncated = json.optBoolean("activeTruncated")
        val completed = threads(json.getJSONArray("completedThreads"))
        val cursor = json.standInText("completedNextCursor")
        val pullRequests = json.getJSONArray("pullRequests").standInObjects().map { entry ->
            val pr = entry.getJSONObject("pullRequest")
            RustJobPullRequest(pr.getInt("number"), pr.getString("url"), pr.getString("state"), pr.getString("title"), pr.optBoolean("isDraft"))
        }
        val artifacts = json.getJSONArray("artifacts").standInObjects()
            .map { RustJobArtifact(it.getString("artifactId"), it.getString("title"), it.getString("kind")) }

        private fun threads(array: JSONArray) = array.standInObjects().map(::Thread)
    }

    private var job: RustExternalJob? = null
    private var active = emptyList<Thread>()
    private var activeTruncated = false
    private var completed = emptyList<Thread>()
    private var cursor: String? = null
    private var pullRequests = emptyList<RustJobPullRequest>()
    private var artifacts = emptyList<RustJobArtifact>()
    private var nextToken = 0L
    private var inFlight: RustSheetLoad? = null
    private var wantsRefresh = false
    private var failed = false
    private var closed = false

    @Synchronized
    override fun view() = RustJobSheetView(
        job, active.filter { it.needsYou }.map { it.text }, active.filterNot { it.needsYou }.map { it.text }, activeTruncated,
        completed.map { it.text }, pullRequests, artifacts, cursor != null, inFlight != null, failed, wantsRefresh,
    )

    @Synchronized
    override fun beginRefresh(): RustSheetLoad? {
        if (closed) return null
        wantsRefresh = inFlight != null
        return if (wantsRefresh) null else begin(null)
    }

    @Synchronized
    override fun beginMore(): RustSheetLoad? = if (inFlight != null) null else cursor?.let(::begin)

    private fun begin(from: String?): RustSheetLoad {
        failed = false
        return RustSheetLoad(++nextToken, from).also { inFlight = it }
    }

    @Synchronized
    override fun finishLoadJson(token: Long, detailJson: String): Boolean {
        val detail = runCatching { Detail(JSONObject(detailJson)) }.getOrNull()
        if (detail == null) {
            failLoad(token)
            return false
        }
        val load = inFlight?.takeIf { it.token == token } ?: return false
        inFlight = null
        job = detail.job
        if (load.cursor == null) {
            active = detail.active
            activeTruncated = detail.activeTruncated
            pullRequests = detail.pullRequests
            artifacts = detail.artifacts
            joinFirstPage(detail)
        } else {
            completed = (completed + detail.completed).distinctBy { it.key }
            cursor = detail.cursor
        }
        val busy = active.mapTo(HashSet()) { it.key }
        completed = completed.filter { it.key !in busy }
        return true
    }

    /** A new first page goes above the loaded pages when the two meet. Otherwise the list starts over. */
    private fun joinFirstPage(detail: Detail) {
        val page = detail.completed.mapTo(HashSet()) { it.key }
        val meetsAt = detail.completed.asReversed().firstNotNullOfOrNull { thread -> completed.indexOfFirst { it.key == thread.key }.takeIf { it >= 0 } }
        val older = if (meetsAt == null) emptyList() else completed.drop(meetsAt + 1).filter { it.key !in page }
        if (older.isEmpty()) cursor = detail.cursor
        completed = detail.completed + older
    }

    @Synchronized
    override fun failLoad(token: Long): Boolean {
        if (inFlight?.token != token) return false
        inFlight = null
        failed = true
        return true
    }

    @Synchronized
    override fun close() {
        job = null
        active = emptyList()
        activeTruncated = false
        completed = emptyList()
        cursor = null
        pullRequests = emptyList()
        artifacts = emptyList()
        inFlight = null
        wantsRefresh = false
        failed = false
        closed = true
    }
}
