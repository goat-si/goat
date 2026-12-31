package si.goat.mobile.features.threads.detail

import si.goat.mobile.designsystem.components.hideKeyboardOnTap
import si.goat.mobile.designsystem.components.ownsKeyboard
import kotlinx.coroutines.flow.drop
import androidx.compose.runtime.snapshotFlow
import si.goat.mobile.designsystem.components.rememberBoundedClipboard
import si.goat.mobile.features.liveview.overlay.Wave11FBoardSheetHost
import si.goat.mobile.features.liveview.overlay.Wave11FFeedOverlays
import si.goat.mobile.features.liveview.overlay.Wave11FPreviewDockStrip
import si.goat.mobile.features.liveview.overlay.rememberWave11FThreadSurfaces
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import si.goat.mobile.features.quotes.LocalQuoteHighlight
import si.goat.mobile.features.quotes.QuoteOriginalSheet
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.bots.chat.botChatOpener
import si.goat.mobile.features.threads.LocalAiReportProvider
import si.goat.mobile.features.threads.aiReportProvider
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import si.goat.mobile.features.threads.MachineInterestLevel
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import si.goat.mobile.features.git.GitActionProgressOverlay
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.designsystem.theme.GoatTheme


private data class ThreadFeedOverlaySlice(
    val environmentName: String,
    val isOffline: Boolean,
)

private data class ThreadFeedActionSlice(
    val canOperateThread: Boolean,
    val checkpointTurnByRunId: Map<String, Int>,
)

@Composable
fun ThreadDetailScreen(
    threadId: String,
    coreClient: GoatCoreClient,
    onNavigateBack: (() -> Unit)?,
    draftStore: ThreadDraftStore? = null,
    isPreviewDemoActive: Boolean = false,
    modifier: Modifier = Modifier,
    /** Opens another thread (links, fork, child agents); null hides those entries until the route is registered. */
    onOpenThread: ((String) -> Unit)? = null,
    routeEnvironmentId: String? = null,
    threadRef: GoatThreadRef? = null,
    destinations: ThreadChromeDestinations? = null,
) {
    val colors = GoatTheme.colors
    val uiScope = rememberCoroutineScope()
    val refFlow = remember(coreClient, threadId, routeEnvironmentId, threadRef) {
        if (threadRef != null) {
            null
        } else {
            coreClient.workspace
                .map { resolveThreadRef(threadId, routeEnvironmentId, it) }
                .distinctUntilChanged()
        }
    }
    val ref = threadRef?.withBareThreadId() ?: refFlow!!.collectAsStateWithLifecycle(
        initialValue = resolveThreadRef(threadId, routeEnvironmentId, coreClient.workspace.value),
    ).value
    val environmentId = ref.environmentId
    val rawId = ref.threadId
    val threadKey = coreClient.threadKey(environmentId, rawId)
    val opened = threadRef ?: GoatThreadRef(routeEnvironmentId.orEmpty(), threadId)
    val liveViewThread = remember(opened, ref, coreClient) { { liveViewThreadRef(opened, ref, resolveLiveThreadRuntime(coreClient)) } }
    DisposableEffect(coreClient, environmentId, rawId) {
        val presence = coreClient as? ClientPresenceClient
        // The page of the same thread that was left a moment ago can still slide out below this one.
        val screen = Any()
        if (presence != null && environmentId.isNotBlank() && rawId.isNotBlank()) {
            presence.enterThread(environmentId, rawId, screen)
        }
        onDispose {
            if (presence != null && environmentId.isNotBlank() && rawId.isNotBlank()) {
                presence.leaveThread(environmentId, rawId, screen)
            }
        }
    }
    val resources = LocalContext.current.resources
    val session = rememberThreadScreenSession(coreClient, threadKey, draftStore, resources)
    val vmScope = session.scope
    val viewModel = session.viewModel
    val feedController = session.feedController
    LifecycleResumeEffect(viewModel) {
        viewModel.refreshPreferences()
        // The kept session does not subscribe again by itself when the person comes back from another page.
        coreClient.observeThread(threadKey)
        onPauseOrDispose {}
    }
    val controlCoordinator = remember(coreClient, threadKey, environmentId, vmScope, viewModel) {
        ThreadControlCoordinator(
            threadKey = threadKey,
            environmentId = environmentId,
            coreClient = coreClient,
            scope = vmScope,
            onFeedback = viewModel::showFeedback,
        )
    }
    val operations = remember(coreClient, threadKey, ref, vmScope, viewModel) {
        ThreadOperationsController(coreClient, threadKey, ref, vmScope, viewModel::showFeedback)
    }
    LaunchedEffect(operations) { operations.run() }
    val shareNotices by ThreadShareComposerBridge.notices.collectAsStateWithLifecycle()
    val pendingShareNotice = shareNotices[threadKey]
    LaunchedEffect(threadKey, pendingShareNotice) {
        if (pendingShareNotice != null) {
            viewModel.showFeedback(pendingShareNotice)
            ThreadShareComposerBridge.consumeNotice(threadKey)
        }
    }
    DisposableEffect(controlCoordinator, coreClient, environmentId) {
        val remoteFleetEnv = coreClient.newTaskCatalog.value.environments
            .firstOrNull { it.environmentId == environmentId && it.fleet != null }
        val hubEnvId = remoteFleetEnv?.fleet?.transportEnvironmentId?.takeIf { it.isNotBlank() }
        val machineName = remoteFleetEnv?.label?.takeIf { it.isNotBlank() }
            ?: coreClient.workspace.value.hosts.firstOrNull { it.id == environmentId }?.name
            ?: environmentId
        if (hubEnvId != null && environmentId.isNotBlank()) {
            controlCoordinator.setMachineInterest(
                hubEnvironmentId = hubEnvId,
                machineNodeId = environmentId,
                machineName = machineName,
                level = MachineInterestLevel.FOCUS,
            )
        }
        onDispose {
            if (hubEnvId != null && environmentId.isNotBlank()) {
                // Use detached scope because `vmScope` is cancelled in the same disposal pass.
                controlCoordinator.setMachineInterest(
                    hubEnvironmentId = hubEnvId,
                    machineNodeId = environmentId,
                    machineName = machineName,
                    level = MachineInterestLevel.VISIBLE,
                    survivingScope = true,
                )
            }
        }
    }
    val clipboard = rememberBoundedClipboard()
    val navigator = si.goat.mobile.navigation.LocalGoatNavigator.current
    val resolvedOnOpenThread = remember(onOpenThread, navigator, environmentId, coreClient) {
        onOpenThread ?: threadLinkOpener(navigator, environmentId) { coreClient.workspace.value }
    }
    val wave11f = rememberWave11FThreadSurfaces(coreClient, environmentId, rawId)
    ThreadBoardBindingSync(viewModel = viewModel, wave11f = wave11f)
    var showComputerUseHistory by remember(coreClient, threadKey) { mutableStateOf(false) }
    val onOpenComputerUseHistory = remember(coreClient, threadKey) { { showComputerUseHistory = true } }
    // One per thread session, so scroll position never bleeds across threads.
    val listState = rememberThreadListState(session)
    ThreadLinkedPromptEffect(session)
    ThreadPendingJumpEffect(threadKey, feedController, listState)
    val pendingMessages = remember(coreClient, threadKey, vmScope) { ThreadPendingMessageActions(coreClient, threadKey, vmScope) }
    val workspaceRootFlow = remember(coreClient, ref) {
        coreClient.workspace.map { resolveThreadWorkspaceRoot(it, ref) }.distinctUntilChanged()
    }
    val workspaceRoot by workspaceRootFlow.collectAsStateWithLifecycle(
        initialValue = resolveThreadWorkspaceRoot(coreClient.workspace.value, ref),
    )
    val actionSliceFlow = remember(feedController) {
        feedController.uiState
            .map { ThreadFeedActionSlice(it.canOperateThread, it.checkpointTurnByRunId) }
            .distinctUntilChanged()
    }
    val actionSlice by actionSliceFlow.collectAsStateWithLifecycle(
        initialValue = ThreadFeedActionSlice(
            feedController.uiState.value.canOperateThread,
            feedController.uiState.value.checkpointTurnByRunId,
        ),
    )
    val branchDispatcher = remember(coreClient, threadKey, vmScope, resolvedOnOpenThread, viewModel) {
        ThreadMessageBranchDispatcher(
            coreClient = coreClient,
            threadKey = threadKey,
            scope = vmScope,
            onOpenThread = resolvedOnOpenThread,
            onFeedback = viewModel::showFeedback,
        )
    }
    val canSteerNowFlow = remember(viewModel) { viewModel.uiState.map { it.isStreaming && it.canSteerActiveTurn }.distinctUntilChanged() }
    val canSteerNow by canSteerNowFlow.collectAsStateWithLifecycle(initialValue = viewModel.uiState.value.let { it.isStreaming && it.canSteerActiveTurn })
    val quoteOriginals = rememberThreadQuoteOriginals(coreClient, threadKey, feedController, listState)
    val feedActions = remember(
        canSteerNow, feedController, viewModel, controlCoordinator, branchDispatcher, clipboard, resolvedOnOpenThread, wave11f, coreClient,
        environmentId, rawId, navigator, workspaceRoot, actionSlice, pendingMessages, quoteOriginals,
    ) {
        ThreadFeedActions(
            onToggleRunFold = feedController::toggleRunFold,
            onToggleWorkGroup = feedController::toggleWorkGroup,
            onToggleWorkRow = feedController::toggleWorkRow,
            onCopy = { text -> clipboard.copy(text) },
            onRetryLoad = viewModel::retryLoad,
            onRetryPending = viewModel::retryOutbox,
            onCancelPending = viewModel::cancelOutbox,
            onEditPending = viewModel::editPending,
            onPromoteToSteer = if (controlCoordinator.isAvailable && canSteerNow) {
                { inputId ->
                    if (ThreadControlCoordinator.isServerQueuedInputId(inputId)) {
                        controlCoordinator.promoteQueuedToSteer(inputId)
                    }
                }
            } else null,
            onMoveQueuedUp = if (controlCoordinator.isAvailable) {
                { inputId ->
                    val serverQueuedIds = viewModel.uiState.value.outbox
                        .map { it.id }
                        .filter(ThreadControlCoordinator::isServerQueuedInputId)
                    if (ThreadControlCoordinator.isServerQueuedInputId(inputId)) {
                        controlCoordinator.moveQueuedInputUp(serverQueuedIds, inputId)
                    }
                }
            } else null,
            onFork = resolvedOnOpenThread?.let { open -> { messageId -> feedController.fork(messageId, open) } },
            onOpenThread = resolvedOnOpenThread,
            onOpenBot = botChatOpener(navigator),
            onForkNewWorktree = resolvedOnOpenThread?.let { open ->
                { runId ->
                    vmScope.launch {
                        val (result, createdId) = forkIntoNewWorktree(coreClient, feedController.extras.threadKeyOfRun(runId), runId)
                        if (createdId != null) open(createdId) else actionResultFeedback(result)?.let(viewModel::showFeedback)
                    }
                }
            },
            onOpenBoard = { wave11f.openBoard() },
            onOpenAutomation = openAutomationSettings(navigator),
            onApprovePlan = { itemId ->
                feedController.extras.decidePlan(itemId, ThreadPlanDecision.APPROVED) {
                    feedController.sendPlanDecision("Approved. Please proceed with the plan.", viewModel.uiState.value.composerSelection)
                }
            },
            onRevisePlan = { itemId, feedback ->
                val prompt = if (feedback.isBlank()) "Please reject this plan and propose an alternative." else "Please revise the plan:\n$feedback"
                feedController.extras.decidePlan(itemId, if (feedback.isBlank()) ThreadPlanDecision.REJECTED else ThreadPlanDecision.REVISED) {
                    feedController.sendPlanDecision(prompt, viewModel.uiState.value.composerSelection)
                }
            },
            onSavePlanToWorkspace = { relPath, md ->
                saveProposedPlanToWorkspaceRpc(coreClient, environmentId, rawId, workspaceRoot.orEmpty(), relPath, md)
            },
            checkpointTurnByRunId = actionSlice.checkpointTurnByRunId,
            canOperateThread = actionSlice.canOperateThread,
            workspaceRoot = workspaceRoot,
            boardFlow = wave11f.board,
            workspaceFlow = coreClient.workspace,
            metadataFlow = (coreClient as? ThreadsListClient)?.threadsListMetadata,
            currentEnvironmentId = environmentId,
            currentMachine = decodeRemoteMachineThreadId(rawId)?.nodeId,
            onRetryFileChangeDiff = feedController::retryFileChangeDiff,
            onQuoteReply = { item, words, selected ->
                quoteOfMessage(item, words, resources.getString(R.string.quote_author_you), resources.getString(R.string.quote_author_assistant), selected)
                    ?.let(viewModel::setQuote)
            },
            onOpenQuote = quoteOriginals::open,
            onPreCompactFork = if (branchDispatcher.isAvailable) branchDispatcher::preCompactFork else null,
            branchOptions = { runId -> ThreadLogFactsStore.branchesFor(rawId).optionsFor(runId) { resources.getString(R.string.b22t_version, it) } },
            pendingMessages = pendingMessages,
            controlCoordinator = controlCoordinator,
            onLoadOlder = feedController::loadOlderHistory,
        )
    }

    ThreadModelPickerSlot(viewModel = viewModel)
    ThreadStatusSheetSlot(viewModel, coreClient, threadKey, branchDispatcher)
    val branchControls = rememberThreadBranchControls(session, draftStore, resolvedOnOpenThread)
    ThreadBranchEditSheet(branchControls)
    QuoteOriginalSheet(quoteOriginals)

    Column(
        modifier = modifier
            .ownsKeyboard()
            .fillMaxSize()
            .background(colors.screen)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        CompositionLocalProvider(LocalThreadOperations provides operations, LocalLiveViewThread provides liveViewThread) {
            Box(Modifier.hideKeyboardOnTap()) {
                ThreadHeaderSlot(
                    ref = ref,
                    threadKey = threadKey,
                    coreClient = coreClient,
                    viewModel = viewModel,
                    feedController = feedController,
                    controlCoordinator = controlCoordinator,
                    wave11f = wave11f,
                    onNavigateBack = onNavigateBack,
                    onOpenThread = resolvedOnOpenThread,
                    destinations = destinations,
                    onOpenComputerUseHistory = onOpenComputerUseHistory,
                )
            }
        }

        val findReportProvider = remember(viewModel) { { viewModel.uiState.value.let { aiReportProvider(it.availableModels, it.composerSelection) } } }
        CompositionLocalProvider(
            LocalThreadBranchControls provides branchControls, LocalLiveViewThread provides liveViewThread, LocalAiReportProvider provides findReportProvider,
            LocalQuoteHighlight provides quoteOriginals.highlight,
        ) {
            ThreadFeedPane(
                coreClient = coreClient,
                ref = ref,
                viewModel = viewModel,
                feedController = feedController,
                controlCoordinator = controlCoordinator,
                wave11f = wave11f,
                listState = listState,
                anchor = session.feedAnchor,
                feedActions = feedActions,
                uiScope = uiScope,
                modifier = Modifier.weight(1f).fillMaxWidth().hideKeyboardOnTap(),
            )
        }
        CompositionLocalProvider(LocalCrossThreadBotSource provides rememberCrossThreadBotSource(feedActions), LocalLiveViewThread provides liveViewThread) {
            ThreadComposerSection(
                threadId = threadId,
                environmentId = environmentId,
                coreClient = coreClient,
                viewModel = viewModel,
                feedController = feedController,
                controlCoordinator = controlCoordinator,
                draftStore = draftStore,
                wave11f = wave11f,
                onOpenThread = resolvedOnOpenThread,
                operations = operations,
                ref = ref,
                scope = vmScope,
                requests = {
                    ThreadRequestsSlot(feedController, viewModel, coreClient, environmentId)
                    ThreadRewoundBranchBanner(branchControls)
                },
            )
        }
    }
    Wave11FBoardSheetHost(wave11f) // Hook for Wave 11F (N5-201): RN MobileBoardHost.tsx
    if (showComputerUseHistory) {
        ThreadComputerUseHistorySlot(
            coreClient = coreClient,
            threadKey = threadKey,
            viewModel = viewModel,
            onDismiss = { showComputerUseHistory = false },
        )
    }
}

@Composable
private fun ThreadFeedPane(
    coreClient: GoatCoreClient,
    ref: GoatThreadRef,
    viewModel: ThreadViewModel,
    feedController: ThreadFeedController,
    controlCoordinator: ThreadControlCoordinator,
    wave11f: Wave11FThreadSurfaces,
    listState: LazyListState,
    anchor: ThreadFeedAnchor,
    feedActions: ThreadFeedActions,
    uiScope: CoroutineScope,
    modifier: Modifier = Modifier,
) {
    val feed by feedController.uiState.collectAsStateWithLifecycle()
    val extras by feedController.extras.state.collectAsStateWithLifecycle()
    val resources = LocalContext.current.resources
    val overlayFlow = remember(viewModel) {
        viewModel.uiState
            .map {
                ThreadFeedOverlaySlice(
                    environmentName = it.environmentName,
                    isOffline = it.isOffline,
                )
            }
            .distinctUntilChanged()
    }
    val initialOverlay = remember(viewModel) {
        val current = viewModel.uiState.value
        ThreadFeedOverlaySlice(
            environmentName = current.environmentName,
            isOffline = current.isOffline,
        )
    }
    val overlay by overlayFlow.collectAsStateWithLifecycle(initialValue = initialOverlay)
    val workspaceOfflineFlow = remember(coreClient) {
        coreClient.workspace.map { it.isOffline }.distinctUntilChanged()
    }
    val workspaceOffline by workspaceOfflineFlow.collectAsStateWithLifecycle(
        initialValue = coreClient.workspace.value.isOffline,
    )
    val framePacedStreamState = rememberFramePacedStreamingText(viewModel.streamingDelta)
    val jumpThresholdPx = with(androidx.compose.ui.platform.LocalDensity.current) { ThreadFeedEndFollow.DEFAULT_THRESHOLD_DP.roundToPx() }
    val showJumpToBottom by remember(listState, jumpThresholdPx) {
        derivedStateOf { ThreadFeedEndFollow.shouldShowJumpToBottom(listState, jumpThresholdPx) }
    }
    ThreadOlderHistoryEffect(listState, feed, feedController)
    val ownSends = remember(listState) { ThreadOwnSends(feed.rows) }
    LaunchedEffect(listState, feed.rows) { if (ownSends.hasNew(feed.rows) && viewModel.composerSends.take()) anchor.showEnd(listState) }
    LaunchedEffect(listState, viewModel) {
        snapshotFlow { listState.isScrollInProgress }.drop(1).collect { if (it) viewModel.composerSends.forget() }
    }

    val navigator = si.goat.mobile.navigation.LocalGoatNavigator.current
    val online = !overlay.isOffline && !workspaceOffline
    val richScope = remember(coreClient, ref, overlay.environmentName, feed.canOperateThread, online, navigator, viewModel) {
        threadRichScope(
            client = coreClient,
            ref = ref,
            label = overlay.environmentName,
            canOperate = feed.canOperateThread,
            online = online,
            navigator = navigator,
            onUseArtifactTemplate = { template ->
                viewModel.updateDraftText("Use the ${template.displayName} template ($${template.skillName}): ")
            },
            onRequestVisualFix = { errorText ->
                viewModel.updateDraftText("Please fix this visual rendering error:\n$errorText")
            },
            mathRenderingEnabled = true,
            onFollowUp = { text ->
                val now = feedController.uiState.value
                // An open request is answered first, so the words wait in the composer (web ThreadColumn.tsx:358-373).
                if (now.approval != null || now.question != null) {
                    viewModel.updateDraftText(listOf(viewModel.currentDraft().draftText.trimEnd(), text.trim()).filter(String::isNotEmpty).joinToString("\n"))
                    viewModel.showFeedback(resources.getString(R.string.b24f_follow_up_waits))
                } else feedController.extras.sendFollowUp(text, onResult = { actionResultFeedback(it)?.let(viewModel::showFeedback) }) {
                    feedController.sendPlanDecision(it, viewModel.uiState.value.composerSelection)
                }
            },
            onComposerPrefill = { draft ->
                val current = viewModel.currentDraft()
                val isFree = current.draftText.isBlank() && current.attachments.isEmpty()
                if (isFree) viewModel.updateDraftText(draft) else viewModel.showFeedback(resources.getString(R.string.b24f_draft_first))
                isFree
            },
        )
    }
    val preparationActions = extras.preparation?.let { state ->
        PreparationActions(state, enabled = online && feed.canOperateThread, onRetry = feedController.extras::retryPreparation)
    }
    ProvideRichContent(richScope) {
        Column(modifier = modifier) {
            CompositionLocalProvider(LocalPreparationActions provides preparationActions) {
                ThreadWorktreeSetupSlot(feed = feed, controller = feedController, canWork = online && feed.canOperateThread, onOpenThread = feedActions.onOpenThread)
            }
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                ThreadFeedList(
                    // Nothing floats over the feed but the round button, and only while the end is out of sight.
                    hasFloatingChips = false,
                    hidesRows = feed.hidesRows,
                    olderHistory = feed.olderHistory,
                    refresh = rememberThreadRefresh(coreClient, coreClient.threadKey(ref.environmentId, ref.threadId), viewModel::showFeedback),
                    rows = feed.rows,
                    presentation = feed.presentation,
                    listState = listState,
                    anchor = anchor,
                    streamingState = framePacedStreamState,
                    actions = feedActions,
                    extras = extras,
                )

                if (showJumpToBottom) {
                    JumpToBottomPill(
                        onClick = {
                            viewModel.markScrolledToBottom()
                            uiScope.launch { anchor.goToEnd(listState) }
                        },
                        modifier = Modifier.align(Alignment.BottomEnd).padding(horizontal = 16.dp, vertical = 10.dp),
                    )
                }

                // RN ThreadRouteScreen.tsx:1220-1224 GitActionProgressOverlay: git actions report here after their sheet closes.
                if (ref.environmentId.isNotBlank()) {
                    GitActionProgressOverlay(
                        ref = ref,
                        prCalls = coreClient,
                        modifier = Modifier
                            .align(Alignment.TopCenter)
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                }
                // Find also reads the messages a closed fold hides, and opens the fold to show one.
                val messages = remember(feed.rows, extras.messages) { findableMessages(feed.rows, extras.messages) }
                Wave11FFeedOverlays(
                    wave11f, messages, listState,
                    hasOlderHistory = feed.hasMoreHistory, isLoadingOlder = feed.olderHistory == ThreadOlderHistory.LOADING, onLoadOlder = feedController::loadOlderHistory,
                ) { id ->
                    val index = feedListIndexOf(feed.rows) { it is ThreadFeedRow.Message && it.message.item.id == id }
                    if (index < 0) uiScope.launch { feedController.findMessageRow(id)?.let { listState.animateScrollToItem(it) } }
                    index
                }
            }

            Wave11FPreviewDockStrip(
                surfaces = wave11f,
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

@Composable
private fun ThreadRequestsSlot(feedController: ThreadFeedController, viewModel: ThreadViewModel, coreClient: GoatCoreClient, environmentId: String) {
    val feed by feedController.uiState.collectAsStateWithLifecycle()
    var hadPendingResend by remember(feedController) { mutableStateOf(feed.pendingResend != null) }
    LaunchedEffect(feed.pendingResend) {
        val nowPresent = feed.pendingResend != null
        if (hadPendingResend && !nowPresent) {
            viewModel.clearResendSwitchFeedback()
            feedController.dismissError()
        }
        hadPendingResend = nowPresent
    }
    ThreadPendingRequestSlot(
        feed = feed,
        controller = feedController,
        environmentId = environmentId,
        hostCalls = coreClient,
        onStop = viewModel::stopRun,
        onResendResolved = { viewModel.clearResendSwitchFeedback(); feedController.dismissError() },
    )
}

/**
 * Commits streaming text on frame boundaries (`withFrameNanos`), at most once per [minIntervalMs]. The first and the last
 * update of a burst are always shown.
 */
@Composable
fun rememberFramePacedStreamingText(
    source: StateFlow<String>,
    minIntervalMs: Long = 48L,
): State<String> {
    val rendered = remember(source) { mutableStateOf(source.value) }
    LaunchedEffect(source, minIntervalMs) {
        var lastCommitAtMs = Long.MIN_VALUE
        source.collect { latest ->
            if (rendered.value == latest) return@collect
            if (latest.isNotEmpty() && minIntervalMs > 0L && lastCommitAtMs != Long.MIN_VALUE && latest.startsWith(rendered.value)) {
                val elapsed = (System.nanoTime() / 1_000_000L) - lastCommitAtMs
                if (elapsed in 0L until minIntervalMs) delay(minIntervalMs - elapsed)
            }
            withFrameNanos {
                rendered.value = source.value
                lastCommitAtMs = System.nanoTime() / 1_000_000L
            }
        }
    }
    return rendered
}
