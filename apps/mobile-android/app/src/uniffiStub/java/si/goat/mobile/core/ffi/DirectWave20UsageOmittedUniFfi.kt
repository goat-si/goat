package si.goat.mobile.core.ffi

/**
 * Compile-time stub seam used only when the generated UniFFI bindings are absent (headless CI).
 * Release builds compile `src/uniffiDirect/java` instead.
 */
internal object DirectWave20UsageOmittedUniFfi : Wave20UsageOmittedFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    override fun usageCollapseLimitPeers(
        peers: List<RustUsagePeerLimitCard>,
        scope: RustUsagePeerCollapseScope,
        localeTag: String?,
    ): RustUsagePeerCollapseResult? = null

    override fun usageParseOmittedMachinesJson(scopeJson: String): RustFfiOutcome<Long, RustUsageOmittedError> = RustFfiOutcome.Unavailable
    override fun usageFormatOmittedMachinesNotice(count: Long, localeTag: String?): String? = null
    override fun usageParseScopedFleetPayload(
        hubEnvironmentId: String,
        hubLabel: String,
        rawJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
    ): RustFfiOutcome<RustScopedFleetUsageParseResult, RustUsageOmittedError> = RustFfiOutcome.Unavailable

    override fun usageParsePeerScopedPayload(
        peerNodeId: String,
        peerName: String,
        rawJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
    ): RustFfiOutcome<RustPeerScopedUsageResult, RustUsageOmittedError> = RustFfiOutcome.Unavailable

    override fun usageParseDirectMachinePayload(
        nodeId: String,
        machineName: String,
        rawJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
    ): RustFfiOutcome<RustPeerScopedUsageResult, RustUsageOmittedError> = RustFfiOutcome.Unavailable

    override fun usageAggregateFleetWithCollapse(
        input: RustFleetUsageCollapseInput,
    ): RustFfiOutcome<RustFleetUsageCollapseResult, RustUsageOmittedError> = RustFfiOutcome.Unavailable

    override fun deferredParseFoldedTurnRangesJson(
        pageJson: String,
    ): RustFfiOutcome<List<RustDeferredTurnRange>, RustUsageOmittedError> = RustFfiOutcome.Unavailable

    override fun deferredResolveTurnRange(
        foldedRanges: List<RustDeferredTurnRange>,
        existingItemsChronological: List<RustTurnSeqAnchor>,
        runId: String,
    ): RustFfiOutcome<RustDeferredTurnRange?, Nothing> = RustFfiOutcome.Unavailable

    override fun deferredPlanReadPage(
        input: RustDeferredWorkReadPagePlanInput,
    ): RustFfiOutcome<RustDeferredWorkReadPagePlan, RustUsageOmittedError> = RustFfiOutcome.Unavailable

    override fun deferredPlanNextReadPage(
        range: RustDeferredTurnRange,
        previousBefore: Long,
        pageOldestSeq: Long?,
        pageHasMore: Boolean,
        pagesFetched: Int,
        maxPages: Int?,
        maxLimit: Int?,
    ): RustFfiOutcome<RustDeferredWorkNextPageCursor?, Nothing> = RustFfiOutcome.Unavailable

    override fun deferredMergePaginatedTurnLinesJson(
        pagesJson: List<String>,
        maxLines: Int?,
        filterRunId: String?,
        minSeq: Long?,
        maxSeq: Long?,
    ): RustFfiOutcome<RustMergedTurnLinesResult, RustUsageOmittedError> = RustFfiOutcome.Unavailable

    override fun omittedIsSummarizedInputJson(rawJson: String): Boolean? = null
    override fun omittedParseTurnItemSummaryJson(
        itemJson: String,
    ): RustFfiOutcome<RustParsedTurnItemSummary, RustUsageOmittedError> = RustFfiOutcome.Unavailable

    override fun omittedParseGetTurnItemResponseJson(
        rawJson: String,
        expectedItemType: String?,
    ): RustFfiOutcome<RustHydratedTurnItemDetail, RustUsageOmittedError> = RustFfiOutcome.Unavailable

    override fun turnDiffParseStatJson(
        checkpointItemJson: String,
        runIdOverride: String?,
    ): RustFfiOutcome<RustTurnDiffStat?, RustUsageOmittedError> = RustFfiOutcome.Unavailable

    override fun turnDiffCollectStatsFromPageJson(
        pageJson: String,
    ): RustFfiOutcome<List<RustTurnDiffStat>, RustUsageOmittedError> = RustFfiOutcome.Unavailable

    override fun fileChangeInlineDiffLineCount(patch: String): Int? = null
    override fun fileChangeExtractFilePatch(
        patch: String,
        targetPaths: List<String>,
        workspaceRoot: String?,
    ): RustFilePatchExtraction? = null
    override fun fileChangeParseInlineDiffJson(
        rawJson: String,
        targetPaths: List<String>,
        fallbackDisplayPath: String?,
        workspaceRoot: String?,
        maxLines: Int?,
        isFetchedTurnItem: Boolean,
    ): RustFfiOutcome<RustFileChangeInlineDiffResult, RustUsageOmittedError> = RustFfiOutcome.Unavailable
}
