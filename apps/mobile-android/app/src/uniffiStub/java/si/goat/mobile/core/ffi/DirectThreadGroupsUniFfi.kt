package si.goat.mobile.core.ffi

import org.json.JSONObject

/**
 * Stands in for thread_groups_ffi.rs and external_jobs_ffi.rs on a JVM without the Rust library. An app never contains it.
 * ThreadGroupsAndJobsVectorsTest holds it to the vectors of the Rust crate.
 */
internal object DirectThreadGroupsUniFfi : ThreadGroupsFfi {
    private const val PAGE_SIZE = 25
    private const val INITIAL_CARD_BUDGET = 35

    override fun groupSummary(isJob: Boolean, counts: RustGroupCounts): List<RustGroupSummaryPart> = buildList {
        if (!isJob && counts.total == 0L) return@buildList
        add(RustGroupSummaryPart.Threads(counts.total))
        if (counts.needsYou > 0L) add(RustGroupSummaryPart.NeedsYou(counts.needsYou))
        if (counts.running > 0L) add(RustGroupSummaryPart.Running(counts.running))
        if (counts.unread > 0L) add(RustGroupSummaryPart.Unread(counts.unread))
        if (isJob) add(RustGroupSummaryPart.Job)
    }

    override fun initialCardsPageJson(capabilities: List<String>): String {
        val has = capabilities.mapTo(HashSet()) { it.trim() }
        val page = JSONObject().put("kind", "initial")
        if ("zero_idle_bootstrap/1" in has) return page.put("zeroIdleChildren", true).put("initialBudget", INITIAL_CARD_BUDGET).toString()
        page.put("sort", "settled")
        if ("launch_pages/1" in has) {
            page.put("launchChildren", true)
            if ("launch_pages/2" in has) page.put("crossMachineLaunchChildren", true)
        }
        return page.toString()
    }

    override fun groupPageJson(groupKey: String, nodeId: String?, filter: RustGroupPageFilter, before: String?): String = JSONObject()
        .put("kind", "group").put("groupKey", groupKey).put("filter", filter.name.lowercase()).put("limit", PAGE_SIZE)
        .put("before", before ?: JSONObject.NULL).apply { nodeId?.let { put("nodeId", it) } }.toString()

    override fun sheetPageSubId(unique: String): String = "sheet:$unique"
    override fun markGroupReadParamsJson(shown: RustThreadGroup, machineName: String?): String =
        JSONObject().put("groupKey", shown.groupKey).put("untilSeq", shown.latestSeq).put("epoch", shown.epoch)
            .apply { shown.nodeId?.let { put("machine", JSONObject().put("nodeId", it).put("name", machineName ?: it)) } }.toString()

    override fun jobDetailParamsJson(jobId: String, completedCursor: String?): String =
        JSONObject().put("jobId", jobId).apply { completedCursor?.let { put("completedCursor", it) } }.toString()

    override fun pastJobsParamsJson(cursor: String?): String =
        JSONObject().put("state", "past").put("limit", PAGE_SIZE).apply { cursor?.let { put("cursor", it) } }.toString()

    override fun parseJobListJson(listJson: String): RustJobListPage? = readJobList(listJson)

    override fun threadGroups(): RustThreadGroups = ThreadGroupsStandIn()
    override fun groupSheet(): RustGroupSheet = GroupSheetStandIn()
    override fun externalJobs(): RustExternalJobs = ExternalJobsStandIn()
    override fun jobSheet(jobId: String): RustJobSheet = JobSheetStandIn()
}
