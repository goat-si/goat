package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiUsageOmittedException
import expo.modules.goatpenrs.core.deferredMergePaginatedTurnLinesJson as nativeDeferredMergePaginatedTurnLinesJson
import expo.modules.goatpenrs.core.deferredParseFoldedTurnRangesJson as nativeDeferredParseFoldedTurnRangesJson
import expo.modules.goatpenrs.core.deferredPlanNextReadPage as nativeDeferredPlanNextReadPage
import expo.modules.goatpenrs.core.deferredPlanReadPage as nativeDeferredPlanReadPage
import expo.modules.goatpenrs.core.deferredResolveTurnRange as nativeDeferredResolveTurnRange
import expo.modules.goatpenrs.core.fileChangeExtractFilePatch as nativeFileChangeExtractFilePatch
import expo.modules.goatpenrs.core.fileChangeInlineDiffLineCount as nativeFileChangeInlineDiffLineCount
import expo.modules.goatpenrs.core.fileChangeParseInlineDiffJson as nativeFileChangeParseInlineDiffJson
import expo.modules.goatpenrs.core.omittedIsSummarizedInputJson as nativeOmittedIsSummarizedInputJson
import expo.modules.goatpenrs.core.omittedParseGetTurnItemResponseJson as nativeOmittedParseGetTurnItemResponseJson
import expo.modules.goatpenrs.core.omittedParseTurnItemSummaryJson as nativeOmittedParseTurnItemSummaryJson
import expo.modules.goatpenrs.core.turnDiffCollectStatsFromPageJson as nativeTurnDiffCollectStatsFromPageJson
import expo.modules.goatpenrs.core.turnDiffParseStatJson as nativeTurnDiffParseStatJson
import expo.modules.goatpenrs.core.usageAggregateFleetWithCollapse as nativeUsageAggregateFleetWithCollapse
import expo.modules.goatpenrs.core.usageCollapseLimitPeers as nativeUsageCollapseLimitPeers
import expo.modules.goatpenrs.core.usageFormatOmittedMachinesNotice as nativeUsageFormatOmittedMachinesNotice
import expo.modules.goatpenrs.core.usageParseDirectMachinePayload as nativeUsageParseDirectMachinePayload
import expo.modules.goatpenrs.core.usageParseOmittedMachinesJson as nativeUsageParseOmittedMachinesJson
import expo.modules.goatpenrs.core.usageParsePeerScopedPayload as nativeUsageParsePeerScopedPayload
import expo.modules.goatpenrs.core.usageParseScopedFleetPayload as nativeUsageParseScopedFleetPayload

/**
 * Direct UniFFI adapter (no reflection) for `usage_omitted_ffi`: R-20E usage collapse and R-20F omitted output.
 * A missing native library surfaces as null or [RustFfiOutcome.Unavailable]; typed Rust errors as [RustFfiOutcome.Rejected].
 */
internal object DirectWave20UsageOmittedUniFfi : Wave20UsageOmittedFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    override fun usageCollapseLimitPeers(
        peers: List<RustUsagePeerLimitCard>,
        scope: RustUsagePeerCollapseScope,
        localeTag: String?,
    ): RustUsagePeerCollapseResult? = orNull {
        m.mapUsagePeerCollapseResult(nativeUsageCollapseLimitPeers(
            peers.map(m::toFfiUsagePeerLimitCard),
            m.toFfiUsagePeerCollapseScope(scope),
            localeTag,
        ))
    }

    override fun usageParseOmittedMachinesJson(scopeJson: String): RustFfiOutcome<Long, RustUsageOmittedError> =
        outcome { nativeUsageParseOmittedMachinesJson(scopeJson).toWave20Long() }

    override fun usageFormatOmittedMachinesNotice(count: Long, localeTag: String?): String? =
        orNull { nativeUsageFormatOmittedMachinesNotice(count.toWave20ULong(), localeTag) }

    override fun usageParseScopedFleetPayload(
        hubEnvironmentId: String,
        hubLabel: String,
        rawJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
    ): RustFfiOutcome<RustScopedFleetUsageParseResult, RustUsageOmittedError> = outcome {
        m.mapScopedFleetUsageParseResult(nativeUsageParseScopedFleetPayload(
            hubEnvironmentId,
            hubLabel,
            rawJson,
            sinceDay,
            untilDay,
            nowEpochMs,
        ))
    }

    override fun usageParsePeerScopedPayload(
        peerNodeId: String,
        peerName: String,
        rawJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
    ): RustFfiOutcome<RustPeerScopedUsageResult, RustUsageOmittedError> = outcome {
        m.mapPeerScopedUsageResult(nativeUsageParsePeerScopedPayload(
            peerNodeId,
            peerName,
            rawJson,
            sinceDay,
            untilDay,
            nowEpochMs,
        ))
    }

    override fun usageParseDirectMachinePayload(
        nodeId: String,
        machineName: String,
        rawJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
    ): RustFfiOutcome<RustPeerScopedUsageResult, RustUsageOmittedError> = outcome {
        m.mapPeerScopedUsageResult(nativeUsageParseDirectMachinePayload(nodeId, machineName, rawJson, sinceDay, untilDay, nowEpochMs))
    }

    override fun usageAggregateFleetWithCollapse(
        input: RustFleetUsageCollapseInput,
    ): RustFfiOutcome<RustFleetUsageCollapseResult, RustUsageOmittedError> = outcome {
        m.mapFleetUsageCollapseResult(nativeUsageAggregateFleetWithCollapse(m.toFfiFleetUsageCollapseInput(input)))
    }

    override fun deferredParseFoldedTurnRangesJson(
        pageJson: String,
    ): RustFfiOutcome<List<RustDeferredTurnRange>, RustUsageOmittedError> =
        outcome { nativeDeferredParseFoldedTurnRangesJson(pageJson).map(m::mapDeferredTurnRange) }

    override fun deferredResolveTurnRange(
        foldedRanges: List<RustDeferredTurnRange>,
        existingItemsChronological: List<RustTurnSeqAnchor>,
        runId: String,
    ): RustFfiOutcome<RustDeferredTurnRange?, Nothing> = optional {
        nativeDeferredResolveTurnRange(
            foldedRanges.map(m::toFfiDeferredTurnRange),
            existingItemsChronological.map(m::toFfiTurnSeqAnchor),
            runId,
        )?.let(m::mapDeferredTurnRange)
    }

    override fun deferredPlanReadPage(
        input: RustDeferredWorkReadPagePlanInput,
    ): RustFfiOutcome<RustDeferredWorkReadPagePlan, RustUsageOmittedError> = outcome {
        m.mapDeferredWorkReadPagePlan(nativeDeferredPlanReadPage(m.toFfiDeferredWorkReadPagePlanInput(input)))
    }

    override fun deferredPlanNextReadPage(
        range: RustDeferredTurnRange,
        previousBefore: Long,
        pageOldestSeq: Long?,
        pageHasMore: Boolean,
        pagesFetched: Int,
        maxPages: Int?,
        maxLimit: Int?,
    ): RustFfiOutcome<RustDeferredWorkNextPageCursor?, Nothing> = optional {
        nativeDeferredPlanNextReadPage(
            m.toFfiDeferredTurnRange(range),
            previousBefore.toWave20ULong(),
            pageOldestSeq?.toWave20ULong(),
            pageHasMore,
            pagesFetched.toWave20UInt(),
            maxPages?.toWave20UInt(),
            maxLimit?.toWave20UInt(),
        )?.let(m::mapDeferredWorkNextPageCursor)
    }

    override fun deferredMergePaginatedTurnLinesJson(
        pagesJson: List<String>,
        maxLines: Int?,
        filterRunId: String?,
        minSeq: Long?,
        maxSeq: Long?,
    ): RustFfiOutcome<RustMergedTurnLinesResult, RustUsageOmittedError> = outcome {
        m.mapMergedTurnLinesResult(nativeDeferredMergePaginatedTurnLinesJson(
            pagesJson,
            maxLines?.toWave20UInt(),
            filterRunId,
            minSeq?.toWave20ULong(),
            maxSeq?.toWave20ULong(),
        ))
    }

    override fun omittedIsSummarizedInputJson(rawJson: String): Boolean? =
        orNull { nativeOmittedIsSummarizedInputJson(rawJson) }

    override fun omittedParseTurnItemSummaryJson(
        itemJson: String,
    ): RustFfiOutcome<RustParsedTurnItemSummary, RustUsageOmittedError> =
        outcome { m.mapParsedTurnItemSummary(nativeOmittedParseTurnItemSummaryJson(itemJson)) }

    override fun omittedParseGetTurnItemResponseJson(
        rawJson: String,
        expectedItemType: String?,
    ): RustFfiOutcome<RustHydratedTurnItemDetail, RustUsageOmittedError> =
        outcome { m.mapHydratedTurnItemDetail(nativeOmittedParseGetTurnItemResponseJson(rawJson, expectedItemType)) }

    override fun turnDiffParseStatJson(
        checkpointItemJson: String,
        runIdOverride: String?,
    ): RustFfiOutcome<RustTurnDiffStat?, RustUsageOmittedError> =
        outcome { nativeTurnDiffParseStatJson(checkpointItemJson, runIdOverride)?.let(m::mapTurnDiffStat) }

    override fun turnDiffCollectStatsFromPageJson(
        pageJson: String,
    ): RustFfiOutcome<List<RustTurnDiffStat>, RustUsageOmittedError> =
        outcome { nativeTurnDiffCollectStatsFromPageJson(pageJson).map(m::mapTurnDiffStat) }

    override fun fileChangeInlineDiffLineCount(patch: String): Int? =
        orNull { nativeFileChangeInlineDiffLineCount(patch).toWave20Int() }

    override fun fileChangeExtractFilePatch(
        patch: String,
        targetPaths: List<String>,
        workspaceRoot: String?,
    ): RustFilePatchExtraction? = orNull {
        nativeFileChangeExtractFilePatch(patch, targetPaths, workspaceRoot).let { RustFilePatchExtraction(it.matched, it.patch) }
    }

    override fun fileChangeParseInlineDiffJson(
        rawJson: String,
        targetPaths: List<String>,
        fallbackDisplayPath: String?,
        workspaceRoot: String?,
        maxLines: Int?,
        isFetchedTurnItem: Boolean,
    ): RustFfiOutcome<RustFileChangeInlineDiffResult, RustUsageOmittedError> = outcome {
        m.mapFileChangeInlineDiffResult(nativeFileChangeParseInlineDiffJson(
            rawJson,
            targetPaths,
            fallbackDisplayPath,
            workspaceRoot,
            maxLines?.toWave20UInt(),
            isFetchedTurnItem,
        ))
    }
}

private val m = DirectWave20UsageOmittedMappers

private inline fun <T> outcome(block: () -> T): RustFfiOutcome<T, RustUsageOmittedError> =
    try {
        RustFfiOutcome.Ok(block())
    } catch (_: LinkageError) {
        RustFfiOutcome.Unavailable
    } catch (e: FfiUsageOmittedException) {
        RustFfiOutcome.Rejected(m.mapError(e))
    }

private inline fun <T> optional(block: () -> T): RustFfiOutcome<T?, Nothing> =
    try { RustFfiOutcome.Ok(block()) } catch (_: LinkageError) { RustFfiOutcome.Unavailable }

private inline fun <T : Any> orNull(block: () -> T): T? =
    try { block() } catch (_: LinkageError) { null }
