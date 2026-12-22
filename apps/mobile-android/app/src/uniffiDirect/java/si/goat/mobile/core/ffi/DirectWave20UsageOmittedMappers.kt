package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiDeferredTurnRange
import expo.modules.goatpenrs.core.FfiDeferredWorkNextPageCursor
import expo.modules.goatpenrs.core.FfiDeferredWorkReadPagePlan
import expo.modules.goatpenrs.core.FfiDeferredWorkReadPagePlanInput
import expo.modules.goatpenrs.core.FfiFileChangeInlineDiffResult
import expo.modules.goatpenrs.core.FfiFileChangeInlineDiffStatus
import expo.modules.goatpenrs.core.FfiFleetHubUsageInput
import expo.modules.goatpenrs.core.FfiFleetLedgerStatus
import expo.modules.goatpenrs.core.FfiFleetUsageCollapseInput
import expo.modules.goatpenrs.core.FfiFleetUsageCollapseResult
import expo.modules.goatpenrs.core.FfiHydratedTurnItemDetail
import expo.modules.goatpenrs.core.FfiHydratedTurnItemStatus
import expo.modules.goatpenrs.core.FfiMachineLedgerRow
import expo.modules.goatpenrs.core.FfiMachineLedgerStatus
import expo.modules.goatpenrs.core.FfiMergedTurnLinesResult
import expo.modules.goatpenrs.core.FfiPairedNodeMapping
import expo.modules.goatpenrs.core.FfiParsedTurnItemKind
import expo.modules.goatpenrs.core.FfiParsedTurnItemSummary
import expo.modules.goatpenrs.core.FfiPeerScopedUsageResult
import expo.modules.goatpenrs.core.FfiPeerScopedUsageStatus
import expo.modules.goatpenrs.core.FfiScopedFleetUsageParseResult
import expo.modules.goatpenrs.core.FfiSearchResultEntry
import expo.modules.goatpenrs.core.FfiSearchResultKind
import expo.modules.goatpenrs.core.FfiToolOutputImage
import expo.modules.goatpenrs.core.FfiToolOutputImageSource
import expo.modules.goatpenrs.core.FfiToolOutputImageState
import expo.modules.goatpenrs.core.FfiToolOutputLink
import expo.modules.goatpenrs.core.FfiTurnDiffStat
import expo.modules.goatpenrs.core.FfiTurnSeqAnchor
import expo.modules.goatpenrs.core.FfiUsageFleetTotals
import expo.modules.goatpenrs.core.FfiUsageOmittedException
import expo.modules.goatpenrs.core.FfiUsagePeerCollapseResult
import expo.modules.goatpenrs.core.FfiUsagePeerCollapseScope
import expo.modules.goatpenrs.core.FfiUsagePeerLimitCard

/** UniFFI record/enum mappers for `usage_omitted_ffi` (R-20E, R-20F). */
internal object DirectWave20UsageOmittedMappers {
    fun mapError(v: FfiUsageOmittedException): RustUsageOmittedError = when (v) {
        is FfiUsageOmittedException.PayloadTooLarge -> RustUsageOmittedError.PayloadTooLarge(v.maxBytes.toWave20Long())
        is FfiUsageOmittedException.InvalidJson -> RustUsageOmittedError.InvalidJson(v.reason)
        is FfiUsageOmittedException.InvalidInput -> RustUsageOmittedError.InvalidInput(v.field, v.reason)
        is FfiUsageOmittedException.InternalException -> RustUsageOmittedError.InternalError
    }

    fun toFfiUsagePeerCollapseScope(v: RustUsagePeerCollapseScope): FfiUsagePeerCollapseScope = when (v) {
        RustUsagePeerCollapseScope.AllEnvironments -> FfiUsagePeerCollapseScope.AllEnvironments
        RustUsagePeerCollapseScope.SelectedEnvironments -> FfiUsagePeerCollapseScope.SelectedEnvironments
        is RustUsagePeerCollapseScope.SinglePeer -> FfiUsagePeerCollapseScope.SinglePeer(v.nodeId)
    }

    fun mapUsagePeerLimitCard(v: FfiUsagePeerLimitCard): RustUsagePeerLimitCard = RustUsagePeerLimitCard(
        nodeId = v.nodeId,
        name = v.name,
        viaEnvironmentId = v.viaEnvironmentId,
        online = v.online,
        stale = v.stale,
        hasLimitReadings = v.hasLimitReadings,
    )

    fun toFfiUsagePeerLimitCard(v: RustUsagePeerLimitCard): FfiUsagePeerLimitCard = FfiUsagePeerLimitCard(
        nodeId = v.nodeId,
        name = v.name,
        viaEnvironmentId = v.viaEnvironmentId,
        online = v.online,
        stale = v.stale,
        hasLimitReadings = v.hasLimitReadings,
    )

    fun mapUsagePeerCollapseResult(v: FfiUsagePeerCollapseResult): RustUsagePeerCollapseResult = RustUsagePeerCollapseResult(
        visiblePeers = v.visiblePeers.map(::mapUsagePeerLimitCard),
        collapsedEmptyPeers = v.collapsedEmptyPeers.map(::mapUsagePeerLimitCard),
        collapsedCount = v.collapsedCount.toWave20Int(),
        collapsedOnlineCount = v.collapsedOnlineCount.toWave20Int(),
        collapsedOfflineCount = v.collapsedOfflineCount.toWave20Int(),
        summaryEn = v.summaryEn,
        summaryKo = v.summaryKo,
        summaryLocalized = v.summaryLocalized,
        detailEn = v.detailEn,
        detailKo = v.detailKo,
        detailLocalized = v.detailLocalized,
        singlePeerEmptyLabel = v.singlePeerEmptyLabel,
    )

    fun mapUsageFleetTotals(v: FfiUsageFleetTotals): RustUsageFleetTotals = RustUsageFleetTotals(
        totalTokens = v.totalTokens,
        costUsd = v.costUsd,
        sessions = v.sessions,
        cachedInputTokens = v.cachedInputTokens,
        uncachedInputTokens = v.uncachedInputTokens,
        cacheCreationTokens = v.cacheCreationTokens,
        outputTokens = v.outputTokens,
        reasoningTokens = v.reasoningTokens,
        cacheSavingsUsd = v.cacheSavingsUsd,
        unpricedShare = v.unpricedShare,
        records = v.records,
    )

    fun mapMachineLedgerStatus(v: FfiMachineLedgerStatus): RustMachineLedgerStatus = when (v) {
        FfiMachineLedgerStatus.REPORTING -> RustMachineLedgerStatus.REPORTING
        FfiMachineLedgerStatus.UNSUPPORTED -> RustMachineLedgerStatus.UNSUPPORTED
        FfiMachineLedgerStatus.UNREACHABLE -> RustMachineLedgerStatus.UNREACHABLE
    }

    fun mapMachineLedgerRow(v: FfiMachineLedgerRow): RustMachineLedgerRow = RustMachineLedgerRow(
        id = v.id,
        name = v.name,
        status = mapMachineLedgerStatus(v.status),
        totals = v.totals?.let(::mapUsageFleetTotals),
        generatedAt = v.generatedAt,
        detail = v.detail,
    )

    fun mapFleetLedgerStatus(v: FfiFleetLedgerStatus): RustFleetLedgerStatus = when (v) {
        FfiFleetLedgerStatus.READY -> RustFleetLedgerStatus.READY
        FfiFleetLedgerStatus.UNSUPPORTED -> RustFleetLedgerStatus.UNSUPPORTED
        FfiFleetLedgerStatus.FAILED -> RustFleetLedgerStatus.FAILED
    }

    fun mapScopedFleetUsageParseResult(v: FfiScopedFleetUsageParseResult): RustScopedFleetUsageParseResult = RustScopedFleetUsageParseResult(
        status = mapFleetLedgerStatus(v.status),
        hubEnvironmentId = v.hubEnvironmentId,
        hubLabel = v.hubLabel,
        summaryJson = v.summaryJson,
        machines = v.machines.map(::mapMachineLedgerRow),
        omittedMachines = v.omittedMachines.toWave20Long(),
    )

    fun mapPeerScopedUsageStatus(v: FfiPeerScopedUsageStatus): RustPeerScopedUsageStatus = when (v) {
        FfiPeerScopedUsageStatus.READY -> RustPeerScopedUsageStatus.READY
        FfiPeerScopedUsageStatus.UNSUPPORTED -> RustPeerScopedUsageStatus.UNSUPPORTED
        FfiPeerScopedUsageStatus.UNREACHABLE -> RustPeerScopedUsageStatus.UNREACHABLE
        FfiPeerScopedUsageStatus.FAILED -> RustPeerScopedUsageStatus.FAILED
    }

    fun mapPeerScopedUsageResult(v: FfiPeerScopedUsageResult): RustPeerScopedUsageResult = RustPeerScopedUsageResult(
        status = mapPeerScopedUsageStatus(v.status),
        peerNodeId = v.peerNodeId,
        peerName = v.peerName,
        summaryJson = v.summaryJson,
        omittedMachines = v.omittedMachines.toWave20Long(),
    )

    fun toFfiFleetHubUsageInput(v: RustFleetHubUsageInput): FfiFleetHubUsageInput = FfiFleetHubUsageInput(
        hubEnvironmentId = v.hubEnvironmentId,
        hubLabel = v.hubLabel,
        rawJson = v.rawJson,
    )

    fun toFfiPairedNodeMapping(v: RustPairedNodeMapping): FfiPairedNodeMapping = FfiPairedNodeMapping(
        nodeId = v.nodeId,
        environmentId = v.environmentId,
    )

    fun toFfiFleetUsageCollapseInput(v: RustFleetUsageCollapseInput): FfiFleetUsageCollapseInput = FfiFleetUsageCollapseInput(
        hubPayloads = v.hubPayloads.map(::toFfiFleetHubUsageInput),
        pairedNodeMappings = v.pairedNodeMappings.map(::toFfiPairedNodeMapping),
        peers = v.peers.map(::toFfiUsagePeerLimitCard),
        collapseScope = toFfiUsagePeerCollapseScope(v.collapseScope),
        sinceDay = v.sinceDay,
        untilDay = v.untilDay,
        nowEpochMs = v.nowEpochMs,
        localeTag = v.localeTag,
    )

    fun mapFleetUsageCollapseResult(v: FfiFleetUsageCollapseResult): RustFleetUsageCollapseResult = RustFleetUsageCollapseResult(
        fleetLedgerStatus = mapFleetLedgerStatus(v.fleetLedgerStatus),
        fleetLedgerHost = v.fleetLedgerHost,
        machines = v.machines.map(::mapMachineLedgerRow),
        reportingMachineCount = v.reportingMachineCount.toWave20Int(),
        unsupportedMachineCount = v.unsupportedMachineCount.toWave20Int(),
        unreachableMachineCount = v.unreachableMachineCount.toWave20Int(),
        omittedMachines = v.omittedMachines.toWave20Long(),
        omittedNoticeEn = v.omittedNoticeEn,
        omittedNoticeKo = v.omittedNoticeKo,
        omittedNoticeLocalized = v.omittedNoticeLocalized,
        totals = v.totals?.let(::mapUsageFleetTotals),
        providersJson = v.providersJson,
        modelsJson = v.modelsJson,
        dailyJson = v.dailyJson,
        hourlyJson = v.hourlyJson,
        peerCollapse = mapUsagePeerCollapseResult(v.peerCollapse),
    )

    fun mapDeferredTurnRange(v: FfiDeferredTurnRange): RustDeferredTurnRange = RustDeferredTurnRange(
        runId = v.runId,
        fromSeq = v.fromSeq.toWave20Long(),
        toSeq = v.toSeq.toWave20Long(),
        omittedItems = v.omittedItems.toWave20Int(),
        durationMs = v.durationMs?.toWave20Long(),
        turnIndex = v.turnIndex?.toWave20Int(),
    )

    fun toFfiDeferredTurnRange(v: RustDeferredTurnRange): FfiDeferredTurnRange = FfiDeferredTurnRange(
        runId = v.runId,
        fromSeq = v.fromSeq.toWave20ULong(),
        toSeq = v.toSeq.toWave20ULong(),
        omittedItems = v.omittedItems.toWave20UInt(),
        durationMs = v.durationMs?.toWave20ULong(),
        turnIndex = v.turnIndex?.toWave20UInt(),
    )

    fun toFfiTurnSeqAnchor(v: RustTurnSeqAnchor): FfiTurnSeqAnchor = FfiTurnSeqAnchor(
        runId = v.runId,
        seq = v.seq?.toWave20ULong(),
    )

    fun toFfiDeferredWorkReadPagePlanInput(v: RustDeferredWorkReadPagePlanInput): FfiDeferredWorkReadPagePlanInput = FfiDeferredWorkReadPagePlanInput(
        threadId = v.threadId,
        machineId = v.machineId,
        runId = v.runId,
        fromSeq = v.fromSeq.toWave20ULong(),
        toSeq = v.toSeq.toWave20ULong(),
        transportEnvironmentId = v.transportEnvironmentId,
        remoteMachineNodeId = v.remoteMachineNodeId,
        remoteMachineName = v.remoteMachineName,
        maxLimit = v.maxLimit?.toWave20UInt(),
    )

    fun mapDeferredWorkReadPagePlan(v: FfiDeferredWorkReadPagePlan): RustDeferredWorkReadPagePlan = RustDeferredWorkReadPagePlan(
        method = v.method,
        transportEnvironmentId = v.transportEnvironmentId,
        wireThreadId = v.wireThreadId,
        runId = v.runId,
        before = v.before.toWave20Long(),
        limit = v.limit.toWave20Int(),
        fromSeq = v.fromSeq.toWave20Long(),
        toSeq = v.toSeq.toWave20Long(),
        remoteMachineNodeId = v.remoteMachineNodeId,
        remoteMachineName = v.remoteMachineName,
        hasMorePagesPossible = v.hasMorePagesPossible,
        paramsJson = v.paramsJson,
    )

    fun mapDeferredWorkNextPageCursor(v: FfiDeferredWorkNextPageCursor): RustDeferredWorkNextPageCursor = RustDeferredWorkNextPageCursor(
        before = v.before.toWave20Long(),
        limit = v.limit.toWave20Int(),
        nextPageIndex = v.nextPageIndex.toWave20Int(),
    )

    fun mapMergedTurnLinesResult(v: FfiMergedTurnLinesResult): RustMergedTurnLinesResult = RustMergedTurnLinesResult(
        mergedLinesJson = v.mergedLinesJson,
        lineCount = v.lineCount.toWave20Int(),
        oldestSeq = v.oldestSeq?.toWave20Long(),
        newestSeq = v.newestSeq?.toWave20Long(),
        hasAnyLines = v.hasAnyLines,
    )

    fun mapParsedTurnItemKind(v: FfiParsedTurnItemKind): RustParsedTurnItemKind = when (v) {
        FfiParsedTurnItemKind.COMMAND_EXECUTION -> RustParsedTurnItemKind.COMMAND_EXECUTION
        FfiParsedTurnItemKind.DYNAMIC_TOOL -> RustParsedTurnItemKind.DYNAMIC_TOOL
        FfiParsedTurnItemKind.WEB_SEARCH -> RustParsedTurnItemKind.WEB_SEARCH
        FfiParsedTurnItemKind.FILE_SEARCH -> RustParsedTurnItemKind.FILE_SEARCH
        FfiParsedTurnItemKind.FILE_CHANGE -> RustParsedTurnItemKind.FILE_CHANGE
        FfiParsedTurnItemKind.CHECKPOINT -> RustParsedTurnItemKind.CHECKPOINT
        FfiParsedTurnItemKind.SCREEN_CELL -> RustParsedTurnItemKind.SCREEN_CELL
        FfiParsedTurnItemKind.UNKNOWN -> RustParsedTurnItemKind.UNKNOWN
    }

    fun mapSearchResultKind(v: FfiSearchResultKind): RustSearchResultKind = when (v) {
        FfiSearchResultKind.WEB -> RustSearchResultKind.WEB
        FfiSearchResultKind.FILE -> RustSearchResultKind.FILE
    }

    fun mapSearchResultEntry(v: FfiSearchResultEntry): RustSearchResultEntry = RustSearchResultEntry(
        kind = mapSearchResultKind(v.kind),
        title = v.title,
        url = v.url,
        snippet = v.snippet,
        fileName = v.fileName,
        line = v.line,
        column = v.column,
        preview = v.preview,
    )

    fun mapToolOutputLink(v: FfiToolOutputLink): RustToolOutputLink = RustToolOutputLink(
        uri = v.uri,
        name = v.name,
    )

    fun mapToolOutputImage(v: FfiToolOutputImage): RustToolOutputImage = RustToolOutputImage(
        index = v.index.toWave20Int(),
        attachmentId = v.attachmentId,
        mimeType = v.mimeType,
        base64Data = v.base64Data,
        source = when (v.source) {
            FfiToolOutputImageSource.ATTACHMENT -> RustToolOutputImageSource.ATTACHMENT
            FfiToolOutputImageSource.INLINE_BASE64 -> RustToolOutputImageSource.INLINE_BASE64
            FfiToolOutputImageSource.VIEWED_FILE -> RustToolOutputImageSource.VIEWED_FILE
        },
        state = when (v.state) {
            FfiToolOutputImageState.LOADABLE -> RustToolOutputImageState.LOADABLE
            FfiToolOutputImageState.PENDING_TOOL -> RustToolOutputImageState.PENDING_TOOL
            FfiToolOutputImageState.PENDING_FETCH -> RustToolOutputImageState.PENDING_FETCH
        },
        viewedImagePath = v.viewedImagePath,
    )

    fun mapParsedTurnItemSummary(v: FfiParsedTurnItemSummary): RustParsedTurnItemSummary = RustParsedTurnItemSummary(
        kind = mapParsedTurnItemKind(v.kind),
        itemId = v.itemId,
        toolName = v.toolName,
        callText = v.callText,
        outputText = v.outputText,
        exitCode = v.exitCode,
        indicatesFailure = v.indicatesFailure,
        outputOmitted = v.outputOmitted,
        inputSummarized = v.inputSummarized,
        needsLazyFetch = v.needsLazyFetch,
        canExpand = v.canExpand,
        searchQuery = v.searchQuery,
        searchGlob = v.searchGlob,
        searchTarget = v.searchTarget,
        searchResults = v.searchResults.map(::mapSearchResultEntry),
        outputLinks = v.outputLinks.map(::mapToolOutputLink),
        outputImages = v.outputImages.map(::mapToolOutputImage),
    )

    fun mapHydratedTurnItemStatus(v: FfiHydratedTurnItemStatus): RustHydratedTurnItemStatus = when (v) {
        FfiHydratedTurnItemStatus.LOADED -> RustHydratedTurnItemStatus.LOADED
        FfiHydratedTurnItemStatus.EMPTY -> RustHydratedTurnItemStatus.EMPTY
    }

    fun mapHydratedTurnItemDetail(v: FfiHydratedTurnItemDetail): RustHydratedTurnItemDetail = RustHydratedTurnItemDetail(
        status = mapHydratedTurnItemStatus(v.status),
        itemType = v.itemType,
        callText = v.callText,
        outputText = v.outputText,
        exitCode = v.exitCode,
        outputStillOmitted = v.outputStillOmitted,
        emptyNote = v.emptyNote,
        links = v.links.map(::mapToolOutputLink),
        images = v.images.map(::mapToolOutputImage),
    )

    fun mapTurnDiffStat(v: FfiTurnDiffStat): RustTurnDiffStat = RustTurnDiffStat(
        runId = v.runId,
        fileCount = v.fileCount.toWave20Int(),
        additions = v.additions.toWave20Int(),
        deletions = v.deletions.toWave20Int(),
        turnCount = v.turnCount?.toWave20Int(),
        filesLabel = v.filesLabel,
        compactLabel = v.compactLabel,
        fullLabel = v.fullLabel,
        accessibilityLabel = v.accessibilityLabel,
    )

    fun mapFileChangeInlineDiffStatus(v: FfiFileChangeInlineDiffStatus): RustFileChangeInlineDiffStatus = when (v) {
        FfiFileChangeInlineDiffStatus.LOADED -> RustFileChangeInlineDiffStatus.LOADED
        FfiFileChangeInlineDiffStatus.OMITTED_NEEDS_FETCH -> RustFileChangeInlineDiffStatus.OMITTED_NEEDS_FETCH
        FfiFileChangeInlineDiffStatus.FAILED -> RustFileChangeInlineDiffStatus.FAILED
        FfiFileChangeInlineDiffStatus.EMPTY -> RustFileChangeInlineDiffStatus.EMPTY
    }

    fun mapFileChangeInlineDiffResult(v: FfiFileChangeInlineDiffResult): RustFileChangeInlineDiffResult = RustFileChangeInlineDiffResult(
        status = mapFileChangeInlineDiffStatus(v.status),
        displayPath = v.displayPath,
        changedPaths = v.changedPaths,
        patch = v.patch,
        renderedLines = v.renderedLines,
        totalLines = v.totalLines.toWave20Int(),
        hunkLineCount = v.hunkLineCount.toWave20Int(),
        truncated = v.truncated,
        exceedsInlineLimit = v.exceedsInlineLimit,
        patchOmitted = v.patchOmitted,
        additions = v.additions?.toWave20Int(),
        deletions = v.deletions?.toWave20Int(),
        failureDetail = v.failureDetail,
        emptyNote = v.emptyNote,
    )
}
