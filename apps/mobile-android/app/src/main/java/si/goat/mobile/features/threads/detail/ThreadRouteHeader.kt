package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.ime
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.components.LocalGoatHaptics
import si.goat.mobile.features.adaptive.resolveThreadCopyTarget
import si.goat.mobile.features.adaptive.writeThreadCopyTarget
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.board.boardMenuSubtitle as localizedBoardMenuSubtitle
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator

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
        val parsed = HostScopedThreadId.parse(id)
        val resolvedEnv = parsed.environmentId.ifBlank {
            val raw = parsed.threadId
            val matches = workspaceProvider()?.threads.orEmpty().filter { summary ->
                HostScopedThreadId.parse(summary.id, summary.environmentId).threadId == raw
            }
            matches.singleOrNull()?.environmentId?.takeIf(String::isNotBlank)
                ?: matches.firstOrNull { it.environmentId == environment }?.environmentId
                ?: matches.firstOrNull { it.environmentId.isNotBlank() }?.environmentId
                ?: environment
        }
        val route = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(resolvedEnv, parsed.threadId)))
        if (navigator.canDraw(route)) navigator.push(route)
    }
}

private fun WorkspaceSnapshot.summaryFor(ref: GoatThreadRef): ThreadSummary? =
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
 * Resolves the merge-back target thread ID for a forked local operable thread, matching RN
 * `resolveMergeBackTargetThreadId` (`threadRelationships.ts:38-45`), `!remoteThread`,
 * `mergeBackRun !== null` (`ThreadRouteScreen.tsx:488-498, 974-975`), and same-environment scope.
 */
internal fun resolveMergeBackTarget(
    ref: GoatThreadRef,
    state: ThreadUiState,
    summary: ThreadSummary?,
    meta: ThreadListItemMetadata?,
): String? {
    if (meta == null || meta.isRemoteMachine || !meta.canOperate) return null
    if (!meta.launchedByKind.equals("fork", ignoreCase = true)) return null
    if (resolveMergeBackRunId(state, summary, meta) == null) return null
    val rawTarget = (meta.rawLaunchedByThreadId ?: meta.launchedByThreadId ?: summary?.parentThreadId)
        ?.trim()
        ?.takeIf { it.isNotEmpty() }
        ?: return null
    val explicitTargetEnv = (
        meta.rawLaunchedByEnvironmentId
            ?: meta.launchedByEnvironmentId
            ?: summary?.parentEnvironmentId
        )?.trim()?.takeIf { it.isNotEmpty() }
    val parsed = HostScopedThreadId.parse(rawTarget, explicitTargetEnv ?: ref.environmentId)
    val resolvedTargetEnv = parsed.environmentId.ifBlank { explicitTargetEnv.orEmpty() }
    if (ref.environmentId.isNotBlank() && resolvedTargetEnv.isNotBlank() && resolvedTargetEnv != ref.environmentId) {
        return null
    }
    return parsed.threadId.takeIf { it.isNotEmpty() && it != ref.threadId }
}

/** The person's first message, when the start of the thread is loaded. */
private fun loadedFirstPrompt(coreClient: GoatCoreClient?, threadKey: String): String? =
    coreClient?.let(::resolveLiveThreadRuntime)?.threadFlows?.get(threadKey)?.value?.takeIf { !it.hasMoreHistory }
        ?.items?.lastOrNull { it.kind == ThreadMessageKind.USER }?.body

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
        val remoteAllowed = meta?.isRemoteMachine != true || meta.remoteThreadCommandsSupported
        ThreadSideChatRole.MainThread(canOpen = !isSubagent && canOperate && remoteAllowed)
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
    onBackToMainThread: (() -> Unit)? = null,
    onArchiveSideChat: (() -> Unit)? = null,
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
        backToMainThread = resolvedBackToMain,
        archiveSideChat = resolvedArchiveSideChat,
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

/**
 * Navigates from a side chat back to its main thread (RN `useSideChatHeader.ts:51-65`):
 * pops when the main thread sits directly below on the navigation stack, otherwise replaces the
 * top entry so screens never pile up.
 */
internal fun navigateBackToMainThread(
    navigator: GoatNavigator,
    parentRef: GoatThreadRef?,
    onOpenThread: ((String) -> Unit)? = null,
    onBack: (() -> Unit)? = null,
) {
    if (parentRef == null) {
        if (onBack != null) onBack() else navigator.goBack()
        return
    }
    val stack = navigator.stack
    val belowRef = if (stack.size >= 2) {
        (stack[stack.lastIndex - 1].route as? GoatRoute.Thread)?.threadRef
    } else {
        null
    }
    if (belowRef == parentRef) {
        navigator.goBack()
        return
    }
    val target = GoatRoute.Thread(GoatThreadTarget.Existing(parentRef))
    when {
        stack.isNotEmpty() && navigator.canDraw(target) -> navigator.replace(target)
        navigator.canDraw(target) -> navigator.selectDetail(target)
        onOpenThread != null -> onOpenThread(HostScopedThreadId.format(parentRef.environmentId, parentRef.threadId))
        onBack != null -> onBack()
        else -> navigator.goBack()
    }
}

/**
 * Calls `create_side_chat` on [client] and navigates to the created side chat thread on success.
 */
internal suspend fun openSideChatAndNavigate(
    client: ThreadExtendedActionsClient,
    threadKey: String,
    prompt: String?,
    onOpenThread: ((String) -> Unit)?,
    onFeedback: ((String) -> Unit)? = null,
): CoreActionResult {
    return try {
        val (result, createdId) = client.createSideChat(threadKey, prompt)
        if (result == CoreActionResult.Accepted && !createdId.isNullOrBlank()) {
            onOpenThread?.invoke(createdId)
        } else if (result == CoreActionResult.Accepted) {
            onFeedback?.invoke("Could not open side chat.")
        } else {
            actionResultFeedback(result)?.let { onFeedback?.invoke(it) }
        }
        result
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        val category = error::class.simpleName ?: "ActionError"
        onFeedback?.invoke("Could not open side chat ($category).")
        CoreActionResult.Rejected("Could not open side chat ($category).")
    }
}

/**
 * Archives the current side chat thread and returns to its main thread on `Accepted`
 * (RN `useSideChatHeader.ts:66-71`).
 */
internal suspend fun archiveSideChatAndReturn(
    coreClient: GoatCoreClient,
    threadKey: String,
    onNavigateBackToMain: () -> Unit,
    onFeedback: ((String) -> Unit)? = null,
): CoreActionResult {
    return try {
        val result = coreClient.setThreadArchived(threadKey, archived = true)
        if (result == CoreActionResult.Accepted) {
            onNavigateBackToMain()
        } else {
            actionResultFeedback(result)?.let { onFeedback?.invoke(it) }
        }
        result
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        val category = error::class.simpleName ?: "ActionError"
        onFeedback?.invoke("Could not archive side chat ($category).")
        CoreActionResult.Rejected("Could not archive side chat ($category).")
    }
}

/**
 * Runs `merge_back` and navigates to the target thread on `Accepted`
 * (RN `ThreadRouteScreen.tsx:507-522`).
 */
internal suspend fun executeMergeBackAndNavigate(
    ops: ThreadControlOperationsClient,
    threadKey: String,
    targetThreadId: String,
    environmentId: String,
    runId: String? = null,
    onOpenThread: ((String) -> Unit)? = null,
    onFeedback: ((String) -> Unit)? = null,
): CoreActionResult {
    return try {
        val result = ops.mergeBack(threadKey, targetThreadId, runId)
        if (result == CoreActionResult.Accepted) {
            onOpenThread?.invoke(HostScopedThreadId.format(environmentId, targetThreadId))
        } else {
            actionResultFeedback(result)?.let { onFeedback?.invoke(it) }
        }
        result
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        val category = error::class.simpleName ?: "ActionError"
        onFeedback?.invoke("Could not merge back thread ($category).")
        CoreActionResult.Rejected("Could not merge back thread ($category).")
    }
}

@Composable
internal fun ThreadRouteHeader(
    ref: GoatThreadRef,
    state: ThreadUiState,
    workspace: WorkspaceSnapshot,
    presentation: ThreadContentPresentation,
    surfaces: Wave11FThreadSurfaces,
    onBack: (() -> Unit)?,
    destinations: ThreadChromeDestinations?,
    onCopyThreadFeedback: ((String) -> Unit)? = null,
    onOpenSideChat: (() -> Unit)? = null,
    onOpenComputerUseHistory: (() -> Unit)? = null,
    controlCoordinator: ThreadControlCoordinator? = null,
    hasQueuedMessages: Boolean = false,
    coreClient: GoatCoreClient? = null,
    threadKey: String? = null,
    threadMetadata: Map<String, ThreadListItemMetadata> = emptyMap(),
    onOpenThread: ((String) -> Unit)? = null,
    onFeedback: ((String) -> Unit)? = null,
    latestRunId: String? = null,
    onFollowThread: (() -> Unit)? = null,
    onStopFollowing: (() -> Unit)? = null,
    goalState: ThreadGoalMenuState = ThreadGoalMenuState.NONE,
    latestCheckpointTurn: Int? = null,
    onRequestRevertCheckpoint: ((Int) -> Unit)? = null,
) {
    val context = LocalContext.current
    val haptics = LocalGoatHaptics.current
    val navigator = LocalGoatNavigator.current
    val headerScope = rememberCoroutineScope()
    val copiedLabel = stringResource(R.string.adaptive_copy_thread_success)
    val binding by surfaces.board.collectAsStateWithLifecycle()
    val boardCounts = binding?.let { it.summary.collectAsStateWithLifecycle().value }
    val boardSummary = binding?.let { active ->
        ThreadBoardEntrySummary(
            boardId = active.boardId,
            needsYou = boardCounts?.needsYou ?: 0,
            active = boardCounts?.active ?: 0,
        )
    }
    val effectiveThreadKey = threadKey?.takeIf(String::isNotBlank)
        ?: coreClient?.threadKey(ref.environmentId, ref.threadId)
        ?: HostScopedThreadId.format(ref.environmentId, ref.threadId)
    val effectiveOnOpenThread = onOpenThread ?: threadLinkOpener(navigator, ref.environmentId) { workspace }
    val feedbackSink = onFeedback ?: onCopyThreadFeedback

    val meta = resolveThreadChromeMetadata(ref, threadMetadata)
    val parentRef = resolveSideChatParentRef(ref, meta, workspace)
    val loading = presentation is ThreadContentPresentation.Loading
    val summary = workspace.summaryFor(ref)
    val isBotSession = meta?.isBotSession == true || !summary?.botId.isNullOrBlank()
    var projectScripts by remember(effectiveThreadKey, summary?.workspaceRoot) { mutableStateOf<List<ThreadProjectScript>>(emptyList()) }
    var liveTerminalCount by remember(effectiveThreadKey) { mutableIntStateOf(0) }
    LaunchedEffect(coreClient, effectiveThreadKey, ref.environmentId, summary?.workspaceRoot) {
        val client = coreClient ?: return@LaunchedEffect
        projectScripts = loadThreadProjectScriptsCached(client, effectiveThreadKey, ref.environmentId, summary?.workspaceRoot)
    }
    LaunchedEffect(coreClient, effectiveThreadKey, summary?.canOpenTerminal) {
        val client = coreClient ?: return@LaunchedEffect
        if (summary?.canOpenTerminal == true) {
            liveTerminalCount = loadThreadLiveTerminalCount(client, effectiveThreadKey)
        }
    }
    val baseChrome = headerProjection(ref, state, workspace, loading, threadMetadata, boardSummary, projectScripts, liveTerminalCount)
    val routes = destinations ?: ThreadChromeDestinations.routed(
        navigator = navigator,
        ref = ref,
        cwd = workspace.summaryFor(ref)?.threadCwd,
        projectName = baseChrome.projectTitle,
    )
    val resolvedBackToMainAction: () -> Unit = {
        navigateBackToMainThread(
            navigator = navigator,
            parentRef = parentRef,
            onOpenThread = effectiveOnOpenThread,
            onBack = onBack,
        )
    }
    val sideChatBusy = remember(effectiveThreadKey) { AtomicBoolean(false) }
    val archiveSideChatBusy = remember(effectiveThreadKey) { AtomicBoolean(false) }
    val mergeBackBusy = remember(effectiveThreadKey) { AtomicBoolean(false) }
    val defaultOpenSideChat: (() -> Unit)? = when {
        onOpenSideChat != null -> onOpenSideChat
        coreClient is ThreadExtendedActionsClient && effectiveOnOpenThread != null -> ({
            if (sideChatBusy.compareAndSet(false, true)) {
                headerScope.launch {
                    try {
                        openSideChatAndNavigate(
                            client = coreClient,
                            threadKey = effectiveThreadKey,
                            prompt = null,
                            onOpenThread = effectiveOnOpenThread,
                            onFeedback = feedbackSink,
                        )
                    } finally {
                        sideChatBusy.set(false)
                    }
                }
            }
        })
        else -> null
    }
    val defaultArchiveSideChat: (() -> Unit)? = coreClient?.let { client ->
        {
            if (archiveSideChatBusy.compareAndSet(false, true)) {
                headerScope.launch {
                    try {
                        archiveSideChatAndReturn(
                            coreClient = client,
                            threadKey = effectiveThreadKey,
                            onNavigateBackToMain = resolvedBackToMainAction,
                            onFeedback = feedbackSink,
                        )
                    } finally {
                        archiveSideChatBusy.set(false)
                    }
                }
            }
        }
    }
    val mergeTarget = baseChrome.mergeTarget?.takeIf(String::isNotBlank)
    val mergeRunId = resolveMergeBackRunId(state, workspace.summaryFor(ref), meta) ?: latestRunId
    val controlOps = coreClient?.let(::resolveThreadControlOperationsClient)
    val defaultMergeBack: (() -> Unit)? = mergeTarget?.let { target ->
        when {
            controlOps != null -> ({
                if (mergeBackBusy.compareAndSet(false, true)) {
                    headerScope.launch {
                        try {
                            executeMergeBackAndNavigate(
                                ops = controlOps,
                                threadKey = effectiveThreadKey,
                                targetThreadId = target,
                                environmentId = ref.environmentId,
                                runId = mergeRunId,
                                onOpenThread = effectiveOnOpenThread,
                                onFeedback = feedbackSink,
                            )
                        } finally {
                            mergeBackBusy.set(false)
                        }
                    }
                }
            })
            controlCoordinator?.isAvailable == true -> ({ controlCoordinator.mergeBack(target, mergeRunId) })
            else -> null
        }
    }
    val titleForCopy = threadHeaderTitle(state.title, baseChrome)
    val copy: (() -> Unit)? = if (ref.environmentId.isBlank()) null else ({
        if (writeThreadCopyTarget(context, resolveThreadCopyTarget(ref, titleForCopy, null))) {
            haptics.lightTap()
            onCopyThreadFeedback?.invoke(copiedLabel)
        }
    })
    val defaultRestoreWorkspace: (() -> Unit)? =
        if (baseChrome.hasWorkspaceRoot && !baseChrome.localWorkspaceAvailable && controlCoordinator?.isAvailable == true) {
            { controlCoordinator.restoreThreadWorkspace() }
        } else {
            null
        }
    val operations = LocalThreadOperations.current
    val operationalCard = operations?.let { it.card.collectAsStateWithLifecycle().value }
    val resumeTarget = resolveThreadResumeTarget(operationalCard, hasQueuedMessages, state.isStreaming, meta?.canOperate != false)
    val defaultResumeQueue: (() -> Unit)? = when {
        resumeTarget == null -> null
        resumeTarget != ThreadResumeTarget.QUEUE -> operations?.let { { it.resume(resumeTarget) } }
        controlCoordinator?.isAvailable == true -> ({ controlCoordinator.resumeQueue() })
        else -> null
    }
    val defaultRevertCheckpoint: (() -> Unit)? =
        if (
            baseChrome.localWorkspaceAvailable &&
            controlCoordinator?.isAvailable == true &&
            latestCheckpointTurn != null &&
            onRequestRevertCheckpoint != null
        ) {
            { onRequestRevertCheckpoint(latestCheckpointTurn) }
        } else {
            null
        }

    val canControlGoal = controlCoordinator?.isAvailable == true && !isBotSession && meta?.canOperate != false
    val goalActions = resolveDefaultGoalMenuActions(
        canControlGoal = canControlGoal,
        goalState = goalState.takeUnless { it == ThreadGoalMenuState.NONE } ?: operationalCard?.goal?.menuState ?: ThreadGoalMenuState.NONE,
        onControl = { action -> controlCoordinator?.goalControl(action) },
    )

    val model = resolveThreadRouteHeaderModel(
        ref = ref,
        state = state,
        workspace = workspace,
        loading = loading,
        metadata = threadMetadata,
        boardSummary = boardSummary,
        projectScripts = projectScripts,
        liveTerminalCount = liveTerminalCount,
        routes = routes,
        copyThread = copy,
        onOpenBoard = binding?.let { { surfaces.openBoard() } },
        onOpenFind = { surfaces.openFind() },
        onOpenHistorySearch = null,
        onOpenSideChat = defaultOpenSideChat,
        onBackToMainThread = if (parentRef != null) resolvedBackToMainAction else null,
        onArchiveSideChat = defaultArchiveSideChat,
        onOpenComputerUseHistory = onOpenComputerUseHistory,
        onMergeBack = defaultMergeBack,
        onFollowThread = onFollowThread,
        onStopFollowing = onStopFollowing,
        onRestoreWorkspace = defaultRestoreWorkspace,
        onPauseGoal = goalActions.onPauseGoal,
        onResumeGoal = goalActions.onResumeGoal,
        onClearGoal = goalActions.onClearGoal,
        onResumeQueue = defaultResumeQueue,
        onRevertCheckpoint = defaultRevertCheckpoint,
    )

    val localizedBoardTitle = stringResource(R.string.w11f_board_title)
    val localizedBoardSubtitle = boardCounts?.let { counts ->
        localizedBoardMenuSubtitle(counts.needsYou, counts.active)
            .map { it.resolve() }
            .joinToString(" · ")
            .ifBlank { null }
    }
    val localizedFindTitle = stringResource(R.string.w11f_find_in_thread)
    val localizedSideChatTitle = stringResource(R.string.w11f_mount_open_side_chat)
    val localizedComputerUseTitle = stringResource(R.string.w11f_mount_computer_use_history)
    val localizedMenu = model.menuItems.map { item ->
        when (item.id) {
            "board" -> item.copy(title = localizedBoardTitle, subtitle = localizedBoardSubtitle ?: item.subtitle)
            "find-in-thread" -> item.copy(title = localizedFindTitle)
            "side-chat-open" -> item.copy(title = localizedSideChatTitle)
            "input-history" -> item.copy(title = localizedComputerUseTitle)
            "resume-queue" -> if (resumeTarget == ThreadResumeTarget.QUEUE) item else item.copy(title = ThreadOperationalCopy.resumeRun())
            else -> item
        }
    }

    val title = if (baseChrome.sideChat is ThreadSideChatRole.SideChat || baseChrome.isDraft) model.title else {
        threadDisplayTitle(
            title = model.title, summary = summary,
            firstPrompt = if (summary?.title.isNullOrBlank()) loadedFirstPrompt(coreClient, effectiveThreadKey) else null,
            project = baseChrome.projectTitle, machine = baseChrome.machineLabel,
        ) ?: stringResource(R.string.b24o_untitled)
    }
    ThreadHeaderBar(
        title = title,
        subtitle = threadLinkSubtitle(presentation.link) ?: model.subtitle,
        onNavigateBack = onBack,
        directActions = model.directActions,
        // [workspace] only holds this thread and its computer, and the parent can be on another one.
        menuItems = localizedMenu.withParentThread(resolveThreadParent(ref, meta, coreClient?.workspace?.value ?: workspace), effectiveOnOpenThread),
        compact = WindowInsets.ime.getBottom(LocalDensity.current) > 0,
    )
}
