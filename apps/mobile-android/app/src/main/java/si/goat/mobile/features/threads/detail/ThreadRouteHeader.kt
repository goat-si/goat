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
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.designsystem.components.LocalGoatHaptics
import si.goat.mobile.features.adaptive.resolveThreadCopyTarget
import si.goat.mobile.features.adaptive.writeThreadCopyTarget
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.board.boardMenuSubtitle as localizedBoardMenuSubtitle
import si.goat.mobile.features.threads.openSideChat
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator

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
 * Goes to the side chat the thread has. Without one, or with a [prompt], `create_side_chat` on [client] starts one first.
 */
internal suspend fun openSideChatAndNavigate(
    client: ThreadExtendedActionsClient,
    threadKey: String,
    prompt: String?,
    onOpenThread: ((String) -> Unit)?,
    onFeedback: ((String) -> Unit)? = null,
    startsNew: Boolean = false,
): CoreActionResult {
    return try {
        val (result, createdId) = if (startsNew) client.createSideChat(threadKey, prompt) else client.openSideChat(threadKey, prompt)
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
    val liveViewThread = LocalLiveViewThread.current ?: { ref }
    val routes = destinations ?: ThreadChromeDestinations.routed(
        navigator = navigator,
        ref = ref,
        cwd = workspace.summaryFor(ref)?.threadCwd,
        projectName = baseChrome.projectTitle,
        liveViewThread = liveViewThread,
    )
    val runScript = routes.runProjectScript
    val scriptRoutes = if (runScript == null) routes else routes.copy(
        runProjectScript = { scriptId -> ThreadSavedProjectScripts.stageIfSaved(ref, projectScripts, scriptId); runScript(scriptId) },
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
    val deleteSideChatBusy = remember(effectiveThreadKey) { AtomicBoolean(false) }
    val mergeBackBusy = remember(effectiveThreadKey) { AtomicBoolean(false) }
    var confirmsDeleteSideChat by remember(effectiveThreadKey) { mutableStateOf(false) }
    var showsSideChatsSheetFromMenu by remember(effectiveThreadKey) { mutableStateOf(false) }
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
    val sideChats = rememberSideChats(coreClient, ref)
    val newSideChat = effectiveOnOpenThread?.let { rememberNewSideChat(coreClient, ref, it) { problem -> feedbackSink?.invoke(problem) } }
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
    val defaultDeleteSideChat: (() -> Unit)? = (coreClient as? ThreadsListActionsClient)?.let {
        { confirmsDeleteSideChat = true }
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
        onControl = { action -> if (action == GoalControlAction.CLEAR && operations != null) operations.askToClearGoal() else controlCoordinator?.goalControl(action) },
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
        routes = scriptRoutes,
        copyThread = copy,
        onOpenBoard = binding?.let { { surfaces.openBoard() } },
        onOpenFind = { surfaces.openFind() },
        onOpenHistorySearch = null,
        onOpenSideChat = if (sideChats.chats.isEmpty() && sideChats.archivedChats.isNotEmpty()) {
            { showsSideChatsSheetFromMenu = true }
        } else {
            defaultOpenSideChat
        },
        onNewSideChat = newSideChat.takeIf { sideChats.chats.isNotEmpty() || sideChats.archivedChats.isNotEmpty() },
        onBackToMainThread = if (parentRef != null) resolvedBackToMainAction else null,
        onArchiveSideChat = defaultArchiveSideChat,
        onDeleteSideChat = defaultDeleteSideChat,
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

    val localizedBoardSubtitle = boardCounts?.let { counts ->
        localizedBoardMenuSubtitle(counts.needsYou, counts.active)
            .map { it.resolve() }
            .joinToString(" · ")
            .ifBlank { null }
    }
    val localizedMenu = model.menuItems.map { item ->
        val shown = item.localized(baseChrome.projectScripts, resumeTarget)
        if (item.id == "board") shown.copy(subtitle = localizedBoardSubtitle ?: item.subtitle) else shown
    }
    val localizedActions = model.directActions.map { it.localized(baseChrome.liveTerminalCount) }

    val title = if (baseChrome.sideChat is ThreadSideChatRole.SideChat || baseChrome.isDraft) localizedHeaderTitle(model.title, baseChrome) else {
        threadDisplayTitle(
            title = model.title, summary = summary,
            firstPrompt = if (summary?.title.isNullOrBlank()) loadedFirstPrompt(coreClient, effectiveThreadKey) else null,
            project = baseChrome.projectTitle, machine = baseChrome.machineLabel,
        ) ?: stringResource(R.string.b24o_untitled)
    }
    val isSideChatHeader = baseChrome.sideChat is ThreadSideChatRole.SideChat
    val deleteFailedFallback = stringResource(R.string.secondary_ux_side_chat_delete_failed)
    if (confirmsDeleteSideChat) {
        GoatConfirmDialog(
            title = stringResource(R.string.secondary_ux_side_chat_delete_title),
            message = stringResource(R.string.secondary_ux_side_chat_delete_message, title),
            confirmLabel = stringResource(R.string.secondary_ux_side_chat_delete),
            dismissLabel = stringResource(R.string.action_cancel),
            onConfirm = {
                confirmsDeleteSideChat = false
                val deleter = coreClient as? ThreadsListActionsClient ?: return@GoatConfirmDialog
                if (deleteSideChatBusy.compareAndSet(false, true)) {
                    headerScope.launch {
                        try {
                            val result = deleter.deleteThread(effectiveThreadKey)
                            if (result == CoreActionResult.Accepted) {
                                resolvedBackToMainAction()
                            } else {
                                actionResultFeedback(result)?.let { feedbackSink?.invoke(it) }
                            }
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                    } catch (error: Throwable) {
                        feedbackSink?.invoke(error.message?.takeIf { it.isNotBlank() } ?: deleteFailedFallback)
                    } finally {
                            deleteSideChatBusy.set(false)
                        }
                    }
                }
            },
            onDismiss = { confirmsDeleteSideChat = false },
        )
    }
    if (showsSideChatsSheetFromMenu && coreClient != null) {
        val canManage = meta?.canOperate != false && meta?.isRemoteMachine != true
        ThreadSideChatsSheet(
            sideChats = sideChats,
            onOpen = { chat ->
                (coreClient as? ThreadExtendedActionsClient)?.noteOpenedSideChat(effectiveThreadKey, chat.thread.id)
                effectiveOnOpenThread?.invoke(chat.thread.id)
            },
            onStart = (newSideChat ?: defaultOpenSideChat).takeIf { canManage },
            onClose = { showsSideChatsSheetFromMenu = false },
            canManage = canManage,
            onArchive = { chat ->
                actionResultFeedback(coreClient.setThreadArchived(coreClient.threadKey(chat.thread.environmentId, chat.thread.id), archived = true))
            },
            onUnarchive = { chat ->
                actionResultFeedback(coreClient.setThreadArchived(coreClient.threadKey(chat.thread.environmentId, chat.thread.id), archived = false))
            },
            onDelete = (coreClient as? ThreadsListActionsClient)?.let { deleter ->
                { chat -> actionResultFeedback(deleter.deleteThread(coreClient.threadKey(chat.thread.environmentId, chat.thread.id))) }
            },
        )
    }
    ThreadHeaderBar(
        title = title,
        subtitle = threadLinkSubtitle(presentation.link) ?: model.subtitle,
        onNavigateBack = if (isSideChatHeader && parentRef != null) resolvedBackToMainAction else onBack,
        directActions = localizedActions,
        // [workspace] only holds this thread and its computer, and the parent can be on another one.
        menuItems = localizedMenu.withParentThread(resolveThreadParent(ref, meta, coreClient?.workspace?.value ?: workspace), effectiveOnOpenThread),
        compact = WindowInsets.ime.getBottom(LocalDensity.current) > 0,
        autoReviewActive = summary?.autoReviewActive == true,
        isSideChat = isSideChatHeader,
    )
}
