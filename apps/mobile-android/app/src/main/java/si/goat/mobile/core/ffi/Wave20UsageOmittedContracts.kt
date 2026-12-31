package si.goat.mobile.core.ffi

/** Kotlin side of usage_omitted_ffi: usage of several computers, deferred work pages, omitted output and inline diffs. */

sealed interface RustUsageOmittedError {
    data class PayloadTooLarge(val maxBytes: Long) : RustUsageOmittedError
    data class InvalidJson(val reason: String) : RustUsageOmittedError
    data class InvalidInput(val field: String, val reason: String) : RustUsageOmittedError
    data object InternalError : RustUsageOmittedError
}

// ---- R-20E: usage peer collapse & omitted machines ----

sealed interface RustUsagePeerCollapseScope {
    data object AllEnvironments : RustUsagePeerCollapseScope
    data object SelectedEnvironments : RustUsagePeerCollapseScope
    data class SinglePeer(val nodeId: String) : RustUsagePeerCollapseScope
}

data class RustUsagePeerLimitCard(
    val nodeId: String,
    val name: String,
    val viaEnvironmentId: String,
    val online: Boolean,
    val stale: Boolean,
    val hasLimitReadings: Boolean,
)

data class RustUsagePeerCollapseResult(
    val visiblePeers: List<RustUsagePeerLimitCard>,
    val collapsedEmptyPeers: List<RustUsagePeerLimitCard>,
    val collapsedCount: Int,
    val collapsedOnlineCount: Int,
    val collapsedOfflineCount: Int,
    val summaryEn: String,
    val summaryKo: String,
    val summaryLocalized: String,
    val detailEn: String,
    val detailKo: String,
    val detailLocalized: String,
    val singlePeerEmptyLabel: String?,
)

data class RustUsageFleetTotals(
    val totalTokens: Long,
    val costUsd: Double,
    val sessions: Int,
    val cachedInputTokens: Long,
    val uncachedInputTokens: Long,
    val cacheCreationTokens: Long,
    val outputTokens: Long,
    val reasoningTokens: Long,
    val cacheSavingsUsd: Double,
    val unpricedShare: Double,
    val records: Int,
)

enum class RustMachineLedgerStatus { REPORTING, UNSUPPORTED, UNREACHABLE }

data class RustMachineLedgerRow(
    val id: String,
    val name: String,
    val status: RustMachineLedgerStatus,
    val totals: RustUsageFleetTotals?,
    val generatedAt: String?,
    val detail: String?,
)

enum class RustFleetLedgerStatus { READY, UNSUPPORTED, FAILED }

data class RustScopedFleetUsageParseResult(
    val status: RustFleetLedgerStatus,
    val hubEnvironmentId: String,
    val hubLabel: String,
    val summaryJson: String?,
    val machines: List<RustMachineLedgerRow>,
    val omittedMachines: Long,
)

enum class RustPeerScopedUsageStatus { READY, UNSUPPORTED, UNREACHABLE, FAILED }

data class RustPeerScopedUsageResult(
    val status: RustPeerScopedUsageStatus,
    val peerNodeId: String,
    val peerName: String,
    val summaryJson: String?,
    val omittedMachines: Long,
)

data class RustFleetHubUsageInput(
    val hubEnvironmentId: String,
    val hubLabel: String,
    val rawJson: String,
)

data class RustPairedNodeMapping(
    val nodeId: String,
    val environmentId: String,
)

data class RustFleetUsageCollapseInput(
    val hubPayloads: List<RustFleetHubUsageInput> = emptyList(),
    val pairedNodeMappings: List<RustPairedNodeMapping> = emptyList(),
    val peers: List<RustUsagePeerLimitCard> = emptyList(),
    val collapseScope: RustUsagePeerCollapseScope,
    val sinceDay: String,
    val untilDay: String,
    val nowEpochMs: Long,
    val localeTag: String? = null,
)

data class RustFleetUsageCollapseResult(
    val fleetLedgerStatus: RustFleetLedgerStatus,
    val fleetLedgerHost: String?,
    val machines: List<RustMachineLedgerRow>,
    val reportingMachineCount: Int,
    val unsupportedMachineCount: Int,
    val unreachableMachineCount: Int,
    val omittedMachines: Long,
    val omittedNoticeEn: String?,
    val omittedNoticeKo: String?,
    val omittedNoticeLocalized: String?,
    val totals: RustUsageFleetTotals?,
    val providersJson: String,
    val modelsJson: String,
    val dailyJson: String,
    val hourlyJson: String,
    val peerCollapse: RustUsagePeerCollapseResult,
)

// ---- R-20F: deferred work, omitted output, turn diff stats & inline diffs ----

data class RustDeferredTurnRange(
    val runId: String,
    val fromSeq: Long,
    val toSeq: Long,
    val omittedItems: Int,
    val durationMs: Long?,
    val turnIndex: Int?,
)

data class RustTurnSeqAnchor(
    val runId: String? = null,
    val seq: Long? = null,
)

data class RustDeferredWorkReadPagePlanInput(
    val threadId: String,
    val machineId: String? = null,
    val runId: String,
    val fromSeq: Long,
    val toSeq: Long,
    val transportEnvironmentId: String? = null,
    val remoteMachineNodeId: String? = null,
    val remoteMachineName: String? = null,
    val maxLimit: Int? = null,
)

data class RustDeferredWorkReadPagePlan(
    val method: String,
    val transportEnvironmentId: String?,
    val wireThreadId: String,
    val runId: String,
    val before: Long,
    val limit: Int,
    val fromSeq: Long,
    val toSeq: Long,
    val remoteMachineNodeId: String?,
    val remoteMachineName: String?,
    val hasMorePagesPossible: Boolean,
    val paramsJson: String,
)

data class RustDeferredWorkNextPageCursor(
    val before: Long,
    val limit: Int,
    val nextPageIndex: Int,
)

data class RustMergedTurnLinesResult(
    val mergedLinesJson: String,
    val lineCount: Int,
    val oldestSeq: Long?,
    val newestSeq: Long?,
    val hasAnyLines: Boolean,
)

enum class RustParsedTurnItemKind {
    COMMAND_EXECUTION,
    DYNAMIC_TOOL,
    WEB_SEARCH,
    FILE_SEARCH,
    FILE_CHANGE,
    CHECKPOINT,
    SCREEN_CELL,
    UNKNOWN,
}

enum class RustSearchResultKind { WEB, FILE }

data class RustSearchResultEntry(
    val kind: RustSearchResultKind,
    val title: String?,
    val url: String?,
    val snippet: String?,
    val fileName: String?,
    val line: Int?,
    val column: Int?,
    val preview: String?,
)

data class RustToolOutputLink(
    val uri: String,
    val name: String,
)

/** Where the bytes of a work item's image come from. */
enum class RustToolOutputImageSource { ATTACHMENT, INLINE_BASE64, VIEWED_FILE }

/** Whether an image can be asked for now, or its tool or the item's output has to finish first. */
enum class RustToolOutputImageState { LOADABLE, PENDING_TOOL, PENDING_FETCH }

data class RustToolOutputImage(
    val index: Int,
    val attachmentId: String?,
    val mimeType: String,
    val base64Data: String?,
    val source: RustToolOutputImageSource = if (attachmentId != null) RustToolOutputImageSource.ATTACHMENT else RustToolOutputImageSource.INLINE_BASE64,
    val state: RustToolOutputImageState = RustToolOutputImageState.LOADABLE,
    /** Set for [RustToolOutputImageSource.VIEWED_FILE]: the file on the computer that the agent looked at. */
    val viewedImagePath: String? = null,
)

data class RustParsedTurnItemSummary(
    val kind: RustParsedTurnItemKind,
    val itemId: String?,
    val toolName: String?,
    val callText: String?,
    val outputText: String?,
    val exitCode: Int?,
    val indicatesFailure: Boolean,
    val outputOmitted: Boolean,
    val inputSummarized: Boolean,
    val needsLazyFetch: Boolean,
    val canExpand: Boolean,
    val searchQuery: String?,
    val searchGlob: String?,
    val searchTarget: String?,
    val searchResults: List<RustSearchResultEntry>,
    val outputLinks: List<RustToolOutputLink>,
    val outputImages: List<RustToolOutputImage>,
)

enum class RustHydratedTurnItemStatus { LOADED, EMPTY }

data class RustHydratedTurnItemDetail(
    val status: RustHydratedTurnItemStatus,
    val itemType: String?,
    val callText: String?,
    val outputText: String?,
    val exitCode: Int?,
    val outputStillOmitted: Boolean,
    val emptyNote: String?,
    val links: List<RustToolOutputLink>,
    val images: List<RustToolOutputImage>,
)

data class RustTurnDiffStat(
    val runId: String?,
    val fileCount: Int,
    val additions: Int,
    val deletions: Int,
    val turnCount: Int?,
    val filesLabel: String,
    val compactLabel: String,
    val fullLabel: String,
    val accessibilityLabel: String,
)

enum class RustFileChangeInlineDiffStatus { LOADED, OMITTED_NEEDS_FETCH, FAILED, EMPTY }

data class RustFileChangeInlineDiffResult(
    val status: RustFileChangeInlineDiffStatus,
    val displayPath: String,
    val changedPaths: List<String>,
    val patch: String?,
    val renderedLines: List<String>,
    val totalLines: Int,
    val hunkLineCount: Int,
    val truncated: Boolean,
    val exceedsInlineLimit: Boolean,
    val patchOmitted: Boolean,
    val additions: Int?,
    val deletions: Int?,
    val failureDetail: String?,
    val emptyNote: String?,
)

// ---- Shim contract ----

/** [patch] is the matching sections, or the whole patch when no requested path [matched]. */
data class RustFilePatchExtraction(val matched: Boolean, val patch: String)

/**
 * Implemented by `DirectWave20UsageOmittedUniFfi` in both `uniffiDirect` and `uniffiStub`.
 * A null return means the native library is unavailable. Fallible and optional Rust answers use
 * [RustFfiOutcome].
 */
interface Wave20UsageOmittedFfi {
    fun usageCollapseLimitPeers(
        peers: List<RustUsagePeerLimitCard>,
        scope: RustUsagePeerCollapseScope,
        localeTag: String?,
    ): RustUsagePeerCollapseResult?

    fun usageParseOmittedMachinesJson(scopeJson: String): RustFfiOutcome<Long, RustUsageOmittedError>
    fun usageFormatOmittedMachinesNotice(count: Long, localeTag: String?): String?
    fun usageParseScopedFleetPayload(
        hubEnvironmentId: String,
        hubLabel: String,
        rawJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
    ): RustFfiOutcome<RustScopedFleetUsageParseResult, RustUsageOmittedError>

    fun usageParsePeerScopedPayload(
        peerNodeId: String,
        peerName: String,
        rawJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
    ): RustFfiOutcome<RustPeerScopedUsageResult, RustUsageOmittedError>

    fun usageParseDirectMachinePayload(
        nodeId: String,
        machineName: String,
        rawJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
    ): RustFfiOutcome<RustPeerScopedUsageResult, RustUsageOmittedError>

    fun usageAggregateFleetWithCollapse(
        input: RustFleetUsageCollapseInput,
    ): RustFfiOutcome<RustFleetUsageCollapseResult, RustUsageOmittedError>

    fun deferredParseFoldedTurnRangesJson(
        pageJson: String,
    ): RustFfiOutcome<List<RustDeferredTurnRange>, RustUsageOmittedError>

    fun deferredResolveTurnRange(
        foldedRanges: List<RustDeferredTurnRange>,
        existingItemsChronological: List<RustTurnSeqAnchor>,
        runId: String,
    ): RustFfiOutcome<RustDeferredTurnRange?, Nothing>

    fun deferredPlanReadPage(
        input: RustDeferredWorkReadPagePlanInput,
    ): RustFfiOutcome<RustDeferredWorkReadPagePlan, RustUsageOmittedError>

    fun deferredPlanNextReadPage(
        range: RustDeferredTurnRange,
        previousBefore: Long,
        pageOldestSeq: Long?,
        pageHasMore: Boolean,
        pagesFetched: Int,
        maxPages: Int?,
        maxLimit: Int?,
    ): RustFfiOutcome<RustDeferredWorkNextPageCursor?, Nothing>

    fun deferredMergePaginatedTurnLinesJson(
        pagesJson: List<String>,
        maxLines: Int?,
        filterRunId: String?,
        minSeq: Long?,
        maxSeq: Long?,
    ): RustFfiOutcome<RustMergedTurnLinesResult, RustUsageOmittedError>

    fun omittedIsSummarizedInputJson(rawJson: String): Boolean?
    fun omittedParseTurnItemSummaryJson(
        itemJson: String,
    ): RustFfiOutcome<RustParsedTurnItemSummary, RustUsageOmittedError>

    fun omittedParseGetTurnItemResponseJson(
        rawJson: String,
        expectedItemType: String?,
    ): RustFfiOutcome<RustHydratedTurnItemDetail, RustUsageOmittedError>

    fun turnDiffParseStatJson(
        checkpointItemJson: String,
        runIdOverride: String?,
    ): RustFfiOutcome<RustTurnDiffStat?, RustUsageOmittedError>

    fun turnDiffCollectStatsFromPageJson(
        pageJson: String,
    ): RustFfiOutcome<List<RustTurnDiffStat>, RustUsageOmittedError>

    fun fileChangeInlineDiffLineCount(patch: String): Int?
    fun fileChangeExtractFilePatch(
        patch: String,
        targetPaths: List<String>,
        workspaceRoot: String?,
    ): RustFilePatchExtraction?
    fun fileChangeParseInlineDiffJson(
        rawJson: String,
        targetPaths: List<String>,
        fallbackDisplayPath: String?,
        workspaceRoot: String?,
        maxLines: Int?,
        isFetchedTurnItem: Boolean,
    ): RustFfiOutcome<RustFileChangeInlineDiffResult, RustUsageOmittedError>
}
