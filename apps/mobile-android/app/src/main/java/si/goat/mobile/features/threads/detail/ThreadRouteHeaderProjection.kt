package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.placeThread

/** Capture the selected machine once, searching all paired and fleet threads by raw id before falling back. */
internal fun resolveThreadRef(id: String, routeEnvironment: String?, workspace: WorkspaceSnapshot): GoatThreadRef {
    val scoped = HostScopedThreadId.parse(id)
    val remote = si.goat.mobile.core.rpc.MobileWireFfi.parseRemoteThreadId(scoped.threadId)
        ?: si.goat.mobile.core.rpc.MobileWireFfi.parseRemoteThreadId(id.trim())
    val rawId = remote?.rawThreadId ?: scoped.threadId
    val matchingSummaryEnv = workspace.threads
        .filter { HostScopedThreadId.parse(it.id, it.environmentId).threadId == rawId }
        .singleOrNull()
        ?.environmentId
        ?.takeIf(String::isNotBlank)
    val env = remote?.machineNodeId?.takeIf(String::isNotBlank)
        ?: routeEnvironment?.takeIf(String::isNotBlank)
        ?: scoped.environmentId.takeIf(String::isNotBlank)
        ?: matchingSummaryEnv
        ?: (workspace.connectionState as? CoreConnectionState.Connected)?.environmentId.orEmpty()
    return GoatThreadRef(env, rawId)
}

/**
 * The ref with a bare thread id. A thread list row, and a link to a thread on another machine, hand over an id that also
 * names the machine. Left as it is, it matches no card, and the thread's files and terminal never show.
 */
internal fun GoatThreadRef.withBareThreadId(): GoatThreadRef {
    val scoped = HostScopedThreadId.parse(threadId)
    val remote = si.goat.mobile.core.rpc.MobileWireFfi.parseRemoteThreadId(scoped.threadId)
        ?: si.goat.mobile.core.rpc.MobileWireFfi.parseRemoteThreadId(threadId.trim())
    if (remote != null) return GoatThreadRef(remote.machineNodeId, remote.rawThreadId)
    return if (scoped.environmentId.isBlank()) this else GoatThreadRef(environmentId.ifBlank { scoped.environmentId }, scoped.threadId)
}

internal fun threadLinkOpener(
    navigator: GoatNavigator,
    environment: String,
    workspaceProvider: () -> WorkspaceSnapshot? = { null },
): ((String) -> Unit)? {
    if (environment.isBlank() || !navigator.canOpen(GoatRouteName.Thread)) return null
    return { id ->
        // An id that other computers have, and not the one of this page, opens nothing: it would be a guess.
        placeThread(id, workspaceProvider(), nearEnvironmentId = environment)?.let { ref ->
            val route = GoatRoute.Thread(GoatThreadTarget.Existing(ref))
            if (navigator.canDraw(route)) navigator.push(route)
        }
    }
}

internal fun WorkspaceSnapshot.summaryFor(ref: GoatThreadRef): ThreadSummary? =
    threads.firstOrNull { summary ->
        val parsed = HostScopedThreadId.parse(summary.id, summary.environmentId)
        parsed.threadId == ref.threadId && parsed.environmentId == ref.environmentId
    }

internal fun resolveThreadChromeMetadata(
    ref: GoatThreadRef,
    metadata: Map<String, ThreadListItemMetadata>,
): ThreadListItemMetadata? {
    if (metadata.isEmpty()) return null
    val composite = HostScopedThreadId.format(ref.environmentId, ref.threadId)
    metadata[composite]?.let { return it }
    if (ref.environmentId.isBlank()) {
        metadata[ref.threadId]?.let { return it }
    }
    return metadata.values.firstOrNull { entry ->
        val parsed = HostScopedThreadId.parse(entry.threadId, entry.environmentId)
        parsed.threadId == ref.threadId &&
            (ref.environmentId.isBlank() || parsed.environmentId == ref.environmentId)
    }
}

private fun remoteMachineNodeIdPrefix(rawThreadId: String): String? {
    if (!rawThreadId.startsWith("goat2-remote:")) return null
    val rest = rawThreadId.removePrefix("goat2-remote:")
    val sep = rest.indexOf(':')
    if (sep <= 0 || sep >= rest.lastIndex) return null
    return rest.substring(0, sep).takeIf { it.isNotBlank() }
}

/**
 * Resolves the live parent [ThreadSummary] of a side chat thread, matching RN `sideChatMarker`
 * (`apps/mobile/src/features/threads/sideChatMarker.ts:15-45`): same environment, matching remote
 * machine node scope when remote, and parent not archived.
 */
internal fun resolveSideChatParentSummary(
    ref: GoatThreadRef,
    meta: ThreadListItemMetadata?,
    workspace: WorkspaceSnapshot,
): ThreadSummary? {
    if (meta == null || meta.isSubagent) return null
    val parentIdRaw = meta.sideChatOfThreadId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    val parsedParent = HostScopedThreadId.parse(parentIdRaw, ref.environmentId)
    val expectedParentEnv = parsedParent.environmentId.ifBlank { ref.environmentId }
    if (ref.environmentId.isNotBlank() && expectedParentEnv != ref.environmentId) return null
    if (parsedParent.threadId == ref.threadId) return null
    val threadRemoteNode = remoteMachineNodeIdPrefix(ref.threadId)
    val parentRemoteNode = remoteMachineNodeIdPrefix(parsedParent.threadId)
    if (threadRemoteNode != parentRemoteNode) return null
    return workspace.threads.firstOrNull { candidate ->
        val parsed = HostScopedThreadId.parse(candidate.id, candidate.environmentId)
        !candidate.isArchived &&
            parsed.threadId == parsedParent.threadId &&
            (expectedParentEnv.isBlank() || parsed.environmentId == expectedParentEnv)
    }
}

internal fun resolveSideChatParentRef(
    ref: GoatThreadRef,
    meta: ThreadListItemMetadata?,
    workspace: WorkspaceSnapshot,
): GoatThreadRef? {
    val parent = resolveSideChatParentSummary(ref, meta, workspace) ?: return null
    val parsed = HostScopedThreadId.parse(parent.id, parent.environmentId)
    val env = parsed.environmentId.ifBlank { ref.environmentId }
    return GoatThreadRef(env, parsed.threadId)
}

/**
 * Resolves the latest mergeable run ID for a thread, matching RN `resolveLatestMergeBackRun`
 * (`packages/client-runtime/src/state/threadWorkflows.ts:54-70`): requires a finished run with no
 * active/streaming run or newer unfinished run blocking it.
 */
internal fun resolveMergeBackRunId(
    state: ThreadUiState,
    summary: ThreadSummary?,
    meta: ThreadListItemMetadata?,
): String? {
    if (state.isStreaming || summary?.isRunning == true || meta?.hasActiveRun == true) return null
    val boundaries = state.runBoundaries
    if (boundaries.isEmpty()) return null
    val latestFinishedIdx = boundaries.indexOfLast {
        it.finishedAtEpochMs != null && it.runId.isNotBlank()
    }
    if (latestFinishedIdx < 0) return null
    val hasNewerUnfinished = boundaries.subList(latestFinishedIdx + 1, boundaries.size)
        .any { it.finishedAtEpochMs == null }
    return if (hasNewerUnfinished) null else boundaries[latestFinishedIdx].runId
}

/**
 * Pure presentation output for [ThreadRouteHeader], matching RN `ThreadHeader.tsx`,
 * `useSideChatHeader.ts`, and `ThreadRouteScreen.tsx`.
 */
internal data class ThreadRouteHeaderPresentation(
    val title: String,
    val subtitle: String?,
    val chrome: ThreadChromeSnapshot,
    val destinations: ThreadChromeDestinations,
    val directActions: List<ThreadHeaderAction>,
    val menuItems: List<ThreadActionsMenuItem>,
)

/** RN ThreadRouteScreen.tsx:616-623,1228-1244. Project the actual selected route and current detail. */
internal fun headerProjection(
    ref: GoatThreadRef,
    state: ThreadUiState,
    workspace: WorkspaceSnapshot,
    loading: Boolean = false,
    metadata: Map<String, ThreadListItemMetadata> = emptyMap(),
    board: ThreadBoardEntrySummary? = null,
    projectScripts: List<ThreadProjectScript> = emptyList(),
    liveTerminalCount: Int = 0,
): ThreadChromeSnapshot {
    val summary = workspace.summaryFor(ref)
    val host = workspace.hosts.firstOrNull { it.id == ref.environmentId }
    val meta = resolveThreadChromeMetadata(ref, metadata)
    val isSideChat = meta != null &&
        !meta.isSubagent &&
        (meta.isSideChat || !meta.sideChatOfThreadId.isNullOrBlank())
    val sideChatRole = if (isSideChat) {
        val parent = resolveSideChatParentSummary(ref, meta, workspace)
        val parentMeta = parent?.let {
            val parsed = HostScopedThreadId.parse(it.id, it.environmentId)
            resolveThreadChromeMetadata(
                GoatThreadRef(parsed.environmentId.ifBlank { ref.environmentId }, parsed.threadId),
                metadata,
            )
        }
        val subtitle = parent?.let { "${it.title} · ${sideChatParentStatusLabel(it, parentMeta)}" }
        val canArchive = meta!!.canOperate && !meta.isRemoteMachine && meta.canArchive
        ThreadSideChatRole.SideChat(
            hasParent = parent != null,
            canArchive = canArchive,
            subtitle = subtitle,
        )
    } else {
        val isSubagent = meta?.isSubagent == true
        val canOperate = meta?.canOperate ?: true
        ThreadSideChatRole.MainThread(canOpen = !isSubagent && canOperate && canStartSideChat(meta))
    }
    val remoteManagementReason = if (meta?.isRemoteMachine == true) {
        val machineName = meta.remoteMachineName?.takeIf(String::isNotBlank)
            ?: host?.name?.takeIf(String::isNotBlank)
            ?: summary?.environmentName?.takeIf(String::isNotBlank)
            ?: "the remote Mac"
        "Manage this thread on $machineName."
    } else {
        null
    }
    return ThreadChromeSnapshot(
        threadId = ref.threadId,
        environmentId = ref.environmentId,
        projectTitle = state.projectName.ifBlank { summary?.projectName.orEmpty() },
        remoteMachineName = meta?.remoteMachineName?.takeIf(String::isNotBlank),
        environmentLabel = summary?.environmentName?.takeIf(String::isNotBlank) ?: host?.name ?: state.environmentName,
        localWorkspaceAvailable = state.hasSnapshot && state.localWorkspaceAvailable,
        hasThreadCwd = !summary?.threadCwd.isNullOrBlank(),
        hasWorkspaceRoot = !summary?.workspaceRoot.isNullOrBlank(),
        canOpenTerminal = summary?.canOpenTerminal == true,
        isComputerOnline = host?.isOnline ?: !state.isOffline,
        canOperateTerminal = meta?.canOperate ?: true,
        liveTerminalCount = liveTerminalCount.coerceAtLeast(0),
        projectScripts = projectScripts,
        mergeTarget = resolveMergeBackTarget(ref, state, summary, meta),
        board = board,
        sideChat = sideChatRole,
        remoteManagementReason = remoteManagementReason,
        syncStatus = if (loading || state.isSyncing) ThreadSyncStatus.SYNCHRONIZING else ThreadSyncStatus.READY,
        contentKind = if (loading) ThreadContentKind.LOADING else ThreadContentKind.READY,
    )
}

/**
 * Pure header/chrome resolver combining projected metadata with routed/local destinations so
 * `Side chat`, `Back to main thread`, `Archive side chat`, `Board`, `Find in thread` /
 * `Search history`, `Computer use history`, `Follow/Unfollow`, and `Merge back` are never left
 * `null` when supported.
 */
internal fun resolveThreadRouteHeaderModel(
    ref: GoatThreadRef,
    state: ThreadUiState,
    workspace: WorkspaceSnapshot,
    loading: Boolean,
    metadata: Map<String, ThreadListItemMetadata> = emptyMap(),
    boardSummary: ThreadBoardEntrySummary? = null,
    projectScripts: List<ThreadProjectScript> = emptyList(),
    liveTerminalCount: Int = 0,
    routes: ThreadChromeDestinations = ThreadChromeDestinations.None,
    copyThread: (() -> Unit)? = null,
    onOpenBoard: (() -> Unit)? = null,
    onOpenFind: (() -> Unit)? = null,
    onOpenHistorySearch: ((String) -> Unit)? = null,
    onOpenSideChat: (() -> Unit)? = null,
    onNewSideChat: (() -> Unit)? = null,
    onBackToMainThread: (() -> Unit)? = null,
    onArchiveSideChat: (() -> Unit)? = null,
    onDeleteSideChat: (() -> Unit)? = null,
    onOpenComputerUseHistory: (() -> Unit)? = null,
    onMergeBack: (() -> Unit)? = null,
    onFollowThread: (() -> Unit)? = null,
    onStopFollowing: (() -> Unit)? = null,
    onRestoreWorkspace: (() -> Unit)? = null,
    onPauseGoal: (() -> Unit)? = null,
    onResumeGoal: (() -> Unit)? = null,
    onClearGoal: (() -> Unit)? = null,
    onResumeQueue: (() -> Unit)? = null,
    onRevertCheckpoint: (() -> Unit)? = null,
): ThreadRouteHeaderPresentation {
    val summary = workspace.summaryFor(ref)
    val meta = resolveThreadChromeMetadata(ref, metadata)
    val isBotSession = meta?.isBotSession == true || !summary?.botId.isNullOrBlank()
    val baseChrome = headerProjection(ref, state, workspace, loading, metadata, boardSummary, projectScripts, liveTerminalCount)

    val resolvedCopy = routes.copyThread ?: copyThread
    val resolvedBoard = routes.openBoard ?: onOpenBoard
    val resolvedFind = routes.openFind ?: onOpenFind
    val resolvedHistorySearch = routes.openHistorySearch ?: onOpenHistorySearch
    val resolvedSideChat = routes.openSideChat ?: onOpenSideChat
    val resolvedBackToMain = routes.backToMainThread ?: onBackToMainThread
    val resolvedArchiveSideChat = routes.archiveSideChat ?: onArchiveSideChat
    val resolvedDeleteSideChat = routes.deleteSideChat ?: onDeleteSideChat
    val resolvedComputerUseHistory = routes.openComputerUseHistory ?: onOpenComputerUseHistory
    val resolvedMergeBack = routes.mergeBack ?: onMergeBack
    val resolvedFollow = if (isBotSession) null else (routes.followThread ?: onFollowThread)
    val resolvedStopFollowing = if (isBotSession) null else (routes.stopFollowing ?: onStopFollowing)
    val resolvedRestoreWorkspace = routes.restoreWorkspace ?: onRestoreWorkspace
    val resolvedPauseGoal = if (isBotSession) null else (routes.pauseGoal ?: onPauseGoal)
    val resolvedResumeGoal = if (isBotSession) null else (routes.resumeGoal ?: onResumeGoal)
    val resolvedClearGoal = if (isBotSession) null else (routes.clearGoal ?: onClearGoal)
    val resolvedResumeQueue = routes.resumeQueue ?: onResumeQueue
    val resolvedRevertCheckpoint = routes.revertCheckpoint ?: onRevertCheckpoint

    val chrome = baseChrome.copy(
        canReadComputerUseHistory = baseChrome.canReadComputerUseHistory || resolvedComputerUseHistory != null,
        followAvailable = !isBotSession && (
            baseChrome.followAvailable || resolvedFollow != null || resolvedStopFollowing != null
            ),
    )
    val resolvedDestinations = routes.copy(
        copyThread = resolvedCopy,
        openBoard = resolvedBoard,
        openFind = resolvedFind,
        openHistorySearch = resolvedHistorySearch,
        openSideChat = resolvedSideChat,
        newSideChat = routes.newSideChat ?: onNewSideChat,
        backToMainThread = resolvedBackToMain,
        archiveSideChat = resolvedArchiveSideChat,
        deleteSideChat = resolvedDeleteSideChat,
        openComputerUseHistory = resolvedComputerUseHistory,
        mergeBack = resolvedMergeBack,
        followThread = resolvedFollow,
        stopFollowing = resolvedStopFollowing,
        restoreWorkspace = resolvedRestoreWorkspace,
        pauseGoal = resolvedPauseGoal,
        resumeGoal = resolvedResumeGoal,
        clearGoal = resolvedClearGoal,
        resumeQueue = resolvedResumeQueue,
        revertCheckpoint = resolvedRevertCheckpoint,
    )
    return ThreadRouteHeaderPresentation(
        title = threadHeaderTitle(state.title, chrome),
        subtitle = threadHeaderSubtitle(chrome),
        chrome = chrome,
        destinations = resolvedDestinations,
        directActions = threadHeaderActions(chrome, resolvedDestinations),
        menuItems = threadActionsMenuItems(chrome, resolvedDestinations),
    )
}
