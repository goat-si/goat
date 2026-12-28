package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.ExternalJobsHandle
import expo.modules.goatpenrs.core.FfiExternalJob
import expo.modules.goatpenrs.core.FfiGroupCounts
import expo.modules.goatpenrs.core.FfiGroupFilter
import expo.modules.goatpenrs.core.FfiGroupPageFilter
import expo.modules.goatpenrs.core.FfiGroupSummaryPart
import expo.modules.goatpenrs.core.FfiSheetLoad
import expo.modules.goatpenrs.core.FfiSheetThread
import expo.modules.goatpenrs.core.FfiSheetThreadKey
import expo.modules.goatpenrs.core.FfiThreadGroup
import expo.modules.goatpenrs.core.GroupSheetHandle
import expo.modules.goatpenrs.core.JobSheetHandle
import expo.modules.goatpenrs.core.ThreadGroupsHandle
import expo.modules.goatpenrs.core.externalJobDetailParamsJson as nativeJobDetailParamsJson
import expo.modules.goatpenrs.core.groupPageJson as nativeGroupPageJson
import expo.modules.goatpenrs.core.groupSummaryParts as nativeGroupSummaryParts
import expo.modules.goatpenrs.core.initialCardsPageJson as nativeInitialCardsPageJson
import expo.modules.goatpenrs.core.markGroupReadParamsJson as nativeMarkGroupReadParamsJson
import expo.modules.goatpenrs.core.parseJobListJson as nativeParseJobListJson
import expo.modules.goatpenrs.core.pastJobsParamsJson as nativePastJobsParamsJson
import expo.modules.goatpenrs.core.sheetPageSubId as nativeSheetPageSubId

/** thread_groups_ffi.rs and external_jobs_ffi.rs through the generated bindings. */
internal object DirectThreadGroupsUniFfi : ThreadGroupsFfi {
    override fun groupSummary(isJob: Boolean, counts: RustGroupCounts): List<RustGroupSummaryPart> = nativeGroupSummaryParts(
        isJob, counts(counts),
    ).map {
        when (it) {
            is FfiGroupSummaryPart.Threads -> RustGroupSummaryPart.Threads(it.count.toLong())
            is FfiGroupSummaryPart.NeedsYou -> RustGroupSummaryPart.NeedsYou(it.count.toLong())
            is FfiGroupSummaryPart.Running -> RustGroupSummaryPart.Running(it.count.toLong())
            is FfiGroupSummaryPart.Unread -> RustGroupSummaryPart.Unread(it.count.toLong())
            FfiGroupSummaryPart.Job -> RustGroupSummaryPart.Job
        }
    }

    override fun initialCardsPageJson(capabilities: List<String>): String = nativeInitialCardsPageJson(capabilities)

    override fun groupPageJson(groupKey: String, nodeId: String?, filter: RustGroupPageFilter, before: String?): String =
        nativeGroupPageJson(groupKey, nodeId, FfiGroupPageFilter.valueOf(filter.name), before)

    override fun sheetPageSubId(unique: String): String = nativeSheetPageSubId(unique)

    override fun jobDetailParamsJson(jobId: String, completedCursor: String?): String = nativeJobDetailParamsJson(jobId, completedCursor)
    override fun pastJobsParamsJson(cursor: String?): String = nativePastJobsParamsJson(cursor)
    override fun parseJobListJson(listJson: String): RustJobListPage? =
        nativeParseJobListJson(listJson)?.let { RustJobListPage(it.jobs.map(::job), it.total.toLong(), it.nextCursor) }

    override fun markGroupReadParamsJson(shown: RustThreadGroup, machineName: String?): String = nativeMarkGroupReadParamsJson(
        FfiThreadGroup(shown.nodeId, shown.groupKey, shown.ownerThreadId, shown.ownerNodeId, counts(shown.counts), shown.epoch, shown.latestSeq.toULong(), shown.isStale),
        machineName,
    )

    override fun threadGroups(): RustThreadGroups = NativeThreadGroups(ThreadGroupsHandle())
    override fun groupSheet(): RustGroupSheet = NativeGroupSheet(GroupSheetHandle())
    override fun externalJobs(): RustExternalJobs = NativeExternalJobs(ExternalJobsHandle())
    override fun jobSheet(jobId: String): RustJobSheet = NativeJobSheet(JobSheetHandle(jobId))
}

private fun counts(from: RustGroupCounts) = FfiGroupCounts(from.total.toULong(), from.running.toULong(), from.needsYou.toULong(), from.unread.toULong())
private fun counts(from: FfiGroupCounts) = RustGroupCounts(from.total.toLong(), from.running.toLong(), from.needsYou.toLong(), from.unread.toLong())
private fun load(from: FfiSheetLoad?) = from?.let { RustSheetLoad(it.token.toLong(), it.cursor) }

private fun job(from: FfiExternalJob) = RustExternalJob(
    from.jobId, from.title, from.clientLabel, from.clientKind, from.repo, from.branch, from.updatedAt,
    RustJobStatus.valueOf(from.status.name), counts(from.counts), from.failed.toLong(), from.unavailable.toLong(),
)

private class NativeThreadGroups(private val handle: ThreadGroupsHandle) : RustThreadGroups {
    override fun applyFrameJson(frameJson: String) = handle.applyFrameJson(frameJson)
    override fun clearMachine(nodeId: String?) = handle.clearMachine(nodeId)
    override fun clear() = handle.clear()
    override fun isKnown(nodeId: String?) = handle.isKnown(nodeId)
    override fun threadGroups(nodeId: String?) = handle.threadGroups(nodeId)
        .map { RustThreadGroup(it.nodeId, it.groupKey, it.ownerThreadId, it.ownerNodeId, counts(it.counts), it.epoch, it.latestSeq.toLong(), it.isStale) }
    override fun mainGroups() = handle.allMainGroups().map(DirectThreadListUniFfi::mainGroups)
}

private class NativeExternalJobs(private val handle: ExternalJobsHandle) : RustExternalJobs {
    override fun setSupported(supported: Boolean) = handle.setSupported(supported)
    override fun isSupported() = handle.isSupported()
    override fun applyFrameJson(frameJson: String) = handle.applyFrameJson(frameJson)
    override fun disconnected() = handle.disconnected()
    override fun active() = handle.active().map(::job)
    override fun pastTotal() = handle.pastTotal().toLong()
    override fun place(jobId: String?, quiet: Boolean, pinned: Boolean) = RustJobThreadPlace.valueOf(handle.place(jobId, quiet, pinned).name)
}

/**
 * A sheet that frees its Rust object, and all threads in it, when it closes. The bindings throw when a freed object is used, so an
 * answer that arrives later finds [ended] here.
 */
private abstract class ClosingSheet<H : AutoCloseable>(private val handle: H) {
    private var isClosed = false

    @Synchronized
    protected fun <T> ask(ended: T, use: (H) -> T): T = if (isClosed) ended else use(handle)

    @Synchronized
    fun close() {
        if (isClosed) return
        isClosed = true
        handle.close()
    }
}

private class NativeGroupSheet(handle: GroupSheetHandle) : ClosingSheet<GroupSheetHandle>(handle), RustGroupSheet {
    override fun view(filter: RustGroupFilter) = ask(RustGroupSheetView(emptyList(), 0, 0, false, false, false)) { sheet ->
        sheet.view(FfiGroupFilter.valueOf(filter.name)).let { view ->
            RustGroupSheetView(
                view.threads.map { RustSheetThreadKey(it.machineId, it.threadId) }, view.loaded.toInt(), view.remaining.toInt(),
                view.hasMore, view.isLoading, view.loadFailed,
            )
        }
    }
    override fun beginLoad() = ask(null) { load(it.beginLoad()) }
    override fun finishLoad(token: Long, threads: List<RustSheetThread>, nextCursor: String?, remaining: Int) =
        ask(false) { it.finishLoad(token.toULong(), threads.map(::toFfi), nextCursor, remaining.coerceAtLeast(0).toUInt()) }
    override fun failLoad(token: Long) = ask(false) { it.failLoad(token.toULong()) }
    override fun upsert(threads: List<RustSheetThread>) = ask(Unit) { it.upsert(threads.map(::toFfi)) }
    override fun remove(key: RustSheetThreadKey) = ask(Unit) { it.remove(FfiSheetThreadKey(key.machineId, key.threadId)) }

    private fun toFfi(thread: RustSheetThread) = FfiSheetThread(
        thread.machineId, thread.threadId, thread.running, thread.needsYou, thread.unread, thread.archived, thread.updatedAtMs,
        thread.cardSeq.coerceAtLeast(0L).toULong(),
    )
}

private class NativeJobSheet(handle: JobSheetHandle) : ClosingSheet<JobSheetHandle>(handle), RustJobSheet {
    override fun view() = ask(ENDED) { sheet ->
        sheet.view().let { view ->
            RustJobSheetView(
                view.job?.let(::job), view.needsYou, view.running, view.activeTruncated, view.completed,
                view.pullRequests.map { RustJobPullRequest(it.number.toInt(), it.url, it.state, it.title, it.isDraft) },
                view.artifacts.map { RustJobArtifact(it.artifactId, it.title, it.kind) },
                view.hasMore, view.isLoading, view.loadFailed, view.wantsRefresh,
            )
        }
    }
    override fun beginRefresh() = ask(null) { load(it.beginRefresh()) }
    override fun beginMore() = ask(null) { load(it.beginMore()) }
    override fun finishLoadJson(token: Long, detailJson: String) = ask(false) { it.finishLoadJson(token.toULong(), detailJson) }
    override fun failLoad(token: Long) = ask(false) { it.failLoad(token.toULong()) }

    private companion object {
        val ENDED = RustJobSheetView(
            null, emptyList(), emptyList(), false, emptyList(), emptyList(), emptyList(),
            hasMore = false, isLoading = false, loadFailed = false, wantsRefresh = false,
        )
    }
}
