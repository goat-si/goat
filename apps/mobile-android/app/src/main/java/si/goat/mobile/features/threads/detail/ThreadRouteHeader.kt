package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.ime
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.liveview.overlay.Wave11FThreadActionId
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.features.liveview.overlay.wave11fThreadActionItems
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.adaptive.resolveThreadCopyTarget
import si.goat.mobile.features.adaptive.writeThreadCopyTarget
import si.goat.mobile.designsystem.components.LocalGoatHaptics

/** Capture the selected machine once, searching all paired and fleet threads by raw id before falling back. */
internal fun resolveThreadRef(id: String, routeEnvironment: String?, workspace: WorkspaceSnapshot): GoatThreadRef {
    val scoped = HostScopedThreadId.parse(id)
    val rawId = scoped.threadId
    val matchingSummaryEnv = workspace.threads
        .filter { HostScopedThreadId.parse(it.id, it.environmentId).threadId == rawId }
        .singleOrNull()
        ?.environmentId
        ?.takeIf(String::isNotBlank)
    val env = routeEnvironment?.takeIf(String::isNotBlank)
        ?: scoped.environmentId.takeIf(String::isNotBlank)
        ?: matchingSummaryEnv
        ?: (workspace.connectionState as? CoreConnectionState.Connected)?.environmentId.orEmpty()
    return GoatThreadRef(env, rawId)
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

/** RN ThreadRouteScreen.tsx:616-623,1228-1244. Project the actual selected route and current detail. */
internal fun headerProjection(
    ref: GoatThreadRef,
    state: ThreadUiState,
    workspace: WorkspaceSnapshot,
    loading: Boolean = false,
): ThreadChromeSnapshot {
    val summary = workspace.summaryFor(ref)
    val host = workspace.hosts.firstOrNull { it.id == ref.environmentId }
    return ThreadChromeSnapshot(
        threadId = ref.threadId,
        environmentId = ref.environmentId,
        projectTitle = state.projectName.ifBlank { summary?.projectName.orEmpty() },
        environmentLabel = summary?.environmentName?.takeIf(String::isNotBlank) ?: host?.name ?: state.environmentName,
        localWorkspaceAvailable = state.hasSnapshot && state.localWorkspaceAvailable,
        hasThreadCwd = !summary?.threadCwd.isNullOrBlank(),
        hasWorkspaceRoot = !summary?.workspaceRoot.isNullOrBlank(),
        canOpenTerminal = summary?.canOpenTerminal == true,
        syncStatus = if (loading) ThreadSyncStatus.SYNCHRONIZING else ThreadSyncStatus.READY,
        contentKind = if (loading) ThreadContentKind.LOADING else ThreadContentKind.READY,
    )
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
    latestCheckpointTurn: Int? = null,
    onRequestRevertCheckpoint: ((Int) -> Unit)? = null,
) {
    val context = LocalContext.current
    val haptics = LocalGoatHaptics.current
    val navigator = LocalGoatNavigator.current
    val copiedLabel = stringResource(R.string.adaptive_copy_thread_success)
    val binding by surfaces.board.collectAsStateWithLifecycle()
    val summary = binding?.let { it.summary.collectAsStateWithLifecycle().value }
    val baseChrome = headerProjection(ref, state, workspace, presentation == ThreadContentPresentation.Loading)
    val routes = destinations ?: ThreadChromeDestinations.routed(
        navigator, ref, workspace.summaryFor(ref)?.threadCwd, baseChrome.projectTitle,
    )
    val resolvedSideChat = routes.openSideChat ?: onOpenSideChat
    val resolvedComputerUseHistory = routes.openComputerUseHistory ?: onOpenComputerUseHistory
    val chrome = baseChrome.copy(
        sideChat = if (resolvedSideChat != null && baseChrome.sideChat is ThreadSideChatRole.MainThread) {
            ThreadSideChatRole.MainThread(canOpen = true)
        } else {
            baseChrome.sideChat
        },
        canReadComputerUseHistory = baseChrome.canReadComputerUseHistory || resolvedComputerUseHistory != null,
    )
    val title = threadHeaderTitle(state.title, chrome)
    val copy: (() -> Unit)? = if (ref.environmentId.isBlank()) null else ({
        if (writeThreadCopyTarget(context, resolveThreadCopyTarget(ref, title, null))) {
            haptics.lightTap()
            onCopyThreadFeedback?.invoke(copiedLabel)
        }
    })
    // N17-102. Use #6708's binding and single Board/Find hosts. Copy belongs between their menu entries.
    val actions = wave11fThreadActionItems(summary).map { item ->
        val board = item.id == Wave11FThreadActionId.BOARD
        ThreadActionsMenuItem(
            id = if (board) "board" else "find-in-thread",
            title = item.title.resolve(),
            subtitle = item.subtitleParts.map { it.resolve() }.joinToString(" · ").ifBlank { null },
            onClick = if (board) surfaces::openBoard else ({ surfaces.openFind() }),
        )
    }
    val other = threadActionsMenuItems(
        chrome,
        routes.copy(
            copyThread = copy,
            openFind = null,
            openBoard = null,
            openSideChat = resolvedSideChat,
            openComputerUseHistory = resolvedComputerUseHistory,
            mergeBack = routes.mergeBack ?: chrome.mergeTarget?.takeIf { it.isNotBlank() }?.let { target ->
                controlCoordinator?.takeIf { it.isAvailable }?.let { coord -> { coord.mergeBack(target) } }
            },
            restoreWorkspace = routes.restoreWorkspace ?: if (chrome.hasWorkspaceRoot && !chrome.localWorkspaceAvailable && controlCoordinator?.isAvailable == true) {
                { controlCoordinator.restoreThreadWorkspace() }
            } else {
                null
            },
            resumeQueue = routes.resumeQueue ?: if (hasQueuedMessages && controlCoordinator?.isAvailable == true) {
                { controlCoordinator.resumeQueue() }
            } else {
                null
            },
            revertCheckpoint = routes.revertCheckpoint ?: if (
                chrome.localWorkspaceAvailable &&
                controlCoordinator?.isAvailable == true &&
                latestCheckpointTurn != null &&
                onRequestRevertCheckpoint != null
            ) {
                { onRequestRevertCheckpoint(latestCheckpointTurn) }
            } else {
                null
            },
        ),
    )
    val menu = actions.filter { it.id == "board" } + other.filter { it.id == "copy-thread" } +
        actions.filter { it.id == "find-in-thread" } + other.filter { it.id != "copy-thread" }
    val resolvedRoutes = routes.copy(
        mergeBack = routes.mergeBack ?: chrome.mergeTarget?.takeIf { it.isNotBlank() }?.let { target ->
            controlCoordinator?.takeIf { it.isAvailable }?.let { coord -> { coord.mergeBack(target) } }
        },
    )
    ThreadHeaderBar(
        title = title,
        subtitle = threadHeaderSubtitle(chrome),
        onNavigateBack = onBack,
        directActions = threadHeaderActions(chrome, resolvedRoutes),
        menuItems = menu,
        compact = WindowInsets.ime.getBottom(LocalDensity.current) > 0,
    )
}
