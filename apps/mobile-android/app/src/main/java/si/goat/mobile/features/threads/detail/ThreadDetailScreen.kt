package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.liveview.overlay.Wave11FAutomationStripSlot
import si.goat.mobile.features.liveview.overlay.Wave11FBoardSheetHost
import si.goat.mobile.features.liveview.overlay.Wave11FFeedOverlays
import si.goat.mobile.features.liveview.overlay.Wave11FPreviewDockStrip
import si.goat.mobile.features.liveview.overlay.visiblePreviewChips
import si.goat.mobile.features.liveview.overlay.rememberWave11FThreadSurfaces
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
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
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.bots.chat.botChatOpener
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import si.goat.mobile.features.threads.MachineInterestLevel
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.agents.CapsuleStopAction
import si.goat.mobile.features.threads.agents.CapsuleStopKind
import si.goat.mobile.features.threads.agents.SubagentFloatingCapsule
import si.goat.mobile.features.threads.agents.SubagentPillSegment
import si.goat.mobile.features.git.GitActionProgressOverlay
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.designsystem.theme.GoatTheme

private const val MAX_COMPUTER_USE_HISTORY_ENTRIES = 100

private data class ThreadFeedOverlaySlice(
    val environmentName: String,
    val isOffline: Boolean,
    val isStreaming: Boolean,
    val subagentPill: SubagentPillSegment?,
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
    val clipboard = LocalClipboardManager.current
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
    val feedActions = remember(
        feedController, viewModel, controlCoordinator, branchDispatcher, clipboard, resolvedOnOpenThread, wave11f, coreClient,
        environmentId, rawId, navigator, workspaceRoot, actionSlice, pendingMessages,
    ) {
        ThreadFeedActions(
            onToggleRunFold = feedController::toggleRunFold,
            onToggleWorkGroup = feedController::toggleWorkGroup,
            onToggleWorkRow = feedController::toggleWorkRow,
            onCopy = { text -> clipboard.setText(AnnotatedString(text)) },
            onRetryLoad = viewModel::retryLoad,
            onRetryPending = viewModel::retryOutbox,
            onCancelPending = viewModel::cancelOutbox,
            onEditPending = viewModel::editPending,
            onPromoteToSteer = if (controlCoordinator.isAvailable) {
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
            onQuoteReply = { quoted ->
                viewModel.updateDraftText(
                    ThreadMessageActionsResolver.mergeQuotedIntoDraft(viewModel.uiState.value.draftText, quoted),
                )
            },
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

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        CompositionLocalProvider(LocalThreadOperations provides operations) {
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
        Wave11FAutomationStripSlot(wave11f)

        CompositionLocalProvider(LocalThreadBranchControls provides branchControls) {
            ThreadFeedPane(
                coreClient = coreClient,
                ref = ref,
                viewModel = viewModel,
                feedController = feedController,
                controlCoordinator = controlCoordinator,
                wave11f = wave11f,
                listState = listState,
                feedActions = feedActions,
                uiScope = uiScope,
                modifier = Modifier.weight(1f).fillMaxWidth(),
            )
        }
        ThreadRewoundBranchBanner(branchControls)

        CompositionLocalProvider(LocalCrossThreadBotSource provides rememberCrossThreadBotSource(feedActions)) {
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
            )
        }
    }
    Wave11FBoardSheetHost(wave11f) // Hook for Wave 11F (N5-201): RN MobileBoardHost.tsx
    if (showComputerUseHistory) {
        ThreadComputerUseHistorySlot(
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
                    isStreaming = it.isStreaming,
                    subagentPill = it.subagentPill,
                )
            }
            .distinctUntilChanged()
    }
    val initialOverlay = remember(viewModel) {
        val current = viewModel.uiState.value
        ThreadFeedOverlaySlice(
            environmentName = current.environmentName,
            isOffline = current.isOffline,
            isStreaming = current.isStreaming,
            subagentPill = current.subagentPill,
        )
    }
    val overlay by overlayFlow.collectAsStateWithLifecycle(initialValue = initialOverlay)
    val workspaceOfflineFlow = remember(coreClient) {
        coreClient.workspace.map { it.isOffline }.distinctUntilChanged()
    }
    val workspaceOffline by workspaceOfflineFlow.collectAsStateWithLifecycle(
        initialValue = coreClient.workspace.value.isOffline,
    )
    val effectiveSubagentPill = rememberEffectiveAgentsCapsulePill(ref, coreClient, overlay.subagentPill)
    val framePacedStreamState = rememberFramePacedStreamingText(viewModel.streamingDelta)
    var pendingRevealSubagents by remember(coreClient, ref) { mutableStateOf(false) }
    LaunchedEffect(pendingRevealSubagents, feed.rows) {
        if (!pendingRevealSubagents) return@LaunchedEffect
        val idx = feed.rows.asReversed().indexOfFirst { it is ThreadFeedRow.Subagents }
        if (idx >= 0) {
            pendingRevealSubagents = false
            listState.animateScrollToItem(idx)
        }
    }
    val jumpThresholdPx = with(androidx.compose.ui.platform.LocalDensity.current) { ThreadFeedEndFollow.DEFAULT_THRESHOLD_DP.roundToPx() }
    val showJumpToBottom by remember(listState, jumpThresholdPx) {
        derivedStateOf { ThreadFeedEndFollow.shouldShowJumpToBottom(listState, jumpThresholdPx) }
    }
    ThreadOlderHistoryEffect(listState, feed, feedController)
    val latestUserKey = feed.rows.lastOrNull {
        it is ThreadFeedRow.PendingMessage ||
            (it is ThreadFeedRow.Message && it.message.item.kind == si.goat.mobile.features.threads.ThreadMessageKind.USER)
    }?.key
    var priorUserKey by remember(listState) { mutableStateOf(latestUserKey) }
    LaunchedEffect(listState, latestUserKey) {
        if (latestUserKey != null && latestUserKey != priorUserKey && feed.rows.isNotEmpty()) {
            listState.scrollToItem(0)
        }
        priorUserKey = latestUserKey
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
                    viewModel.updateDraftText(listOf(viewModel.uiState.value.draftText.trimEnd(), text.trim()).filter(String::isNotEmpty).joinToString("\n"))
                    viewModel.showFeedback(resources.getString(R.string.b24f_follow_up_waits))
                } else feedController.extras.sendFollowUp(text, onResult = { actionResultFeedback(it)?.let(viewModel::showFeedback) }) {
                    feedController.sendPlanDecision(it, viewModel.uiState.value.composerSelection)
                }
            },
            onComposerPrefill = { draft ->
                val current = viewModel.uiState.value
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
        val chips = visiblePreviewChips(wave11f)
        val hasFloatingBottomControl = effectiveSubagentPill != null || showJumpToBottom || chips.isNotEmpty()
        Column(modifier = modifier) {
            CompositionLocalProvider(LocalPreparationActions provides preparationActions) {
                ThreadWorktreeSetupSlot(feed = feed, controller = feedController, canWork = online && feed.canOperateThread, onOpenThread = feedActions.onOpenThread)
            }
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                ThreadFeedList(
                    hasFloatingChips = hasFloatingBottomControl,
                    olderHistory = feed.olderHistory,
                    refresh = rememberThreadRefresh(coreClient, coreClient.threadKey(ref.environmentId, ref.threadId), viewModel::showFeedback),
                    rows = feed.rows,
                    presentation = feed.presentation,
                    listState = listState,
                    streamingState = framePacedStreamState,
                    actions = feedActions,
                    extras = extras,
                )

                if (effectiveSubagentPill != null || showJumpToBottom) {
                    Row(
                        modifier = Modifier
                            .align(Alignment.BottomEnd)
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        val pill = effectiveSubagentPill
                        if (pill != null) {
                            SubagentFloatingCapsule(
                                pill = pill,
                                statusLabel = null,
                                stopAction = if (overlay.isStreaming && feed.canOperateThread) {
                                    CapsuleStopAction(
                                        kind = CapsuleStopKind.BACKGROUND_STOP,
                                        label = "Stop",
                                        accessibilityLabel = "Stop active run",
                                        enabled = true,
                                    )
                                } else {
                                    null
                                },
                                onOpenAgents = {
                                    if (navigator.canOpen(GoatRouteName.ThreadAgents)) {
                                        navigator.navigate(GoatRoute.ThreadAgents(ref))
                                    } else {
                                        viewModel.revealLatestSubagents()
                                        val immediateIdx = feed.rows.asReversed().indexOfFirst { it is ThreadFeedRow.Subagents }
                                        if (immediateIdx >= 0) {
                                            uiScope.launch { listState.animateScrollToItem(immediateIdx) }
                                        } else {
                                            val latestSubagentRunId = viewModel.uiState.value.items
                                                .firstOrNull { it.subagent != null }?.runId
                                            val foldToExpand = feed.rows.asReversed()
                                                .filterIsInstance<ThreadFeedRow.RunFold>()
                                                .firstOrNull { !it.expanded && (latestSubagentRunId == null || it.fold.runId == latestSubagentRunId) }
                                                ?: feed.rows.asReversed().filterIsInstance<ThreadFeedRow.RunFold>().firstOrNull { !it.expanded }
                                            if (foldToExpand != null) {
                                                pendingRevealSubagents = true
                                                feedController.toggleRunFold(foldToExpand.fold.runId)
                                            }
                                        }
                                    }
                                },
                                onStop = { viewModel.stopRun() },
                            )
                        }
                        if (showJumpToBottom) {
                            JumpToBottomPill(
                                onClick = {
                                    viewModel.markScrolledToBottom()
                                    uiScope.launch { listState.animateScrollToItem(0) }
                                },
                            )
                        }
                    }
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
                    wave11f, messages, listState, chips,
                    hasOlderHistory = feed.hasMoreHistory, isLoadingOlder = feed.olderHistory == ThreadOlderHistory.LOADING, onLoadOlder = feedController::loadOlderHistory,
                ) { id ->
                    val index = feed.rows.asReversed().indexOfFirst { it is ThreadFeedRow.Message && it.message.item.id == id }
                    if (index < 0) uiScope.launch { feedController.findMessageRow(id)?.let { listState.animateScrollToItem(it) } }
                    index
                }
            }

            Wave11FPreviewDockStrip(
                surfaces = wave11f,
                chips = chips,
                modifier = Modifier.fillMaxWidth(),
            )

            var hadPendingResend by remember(coreClient, ref) { mutableStateOf(feed.pendingResend != null) }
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
                environmentId = ref.environmentId,
                hostCalls = coreClient,
                onStop = viewModel::stopRun,
                onResendResolved = { viewModel.clearResendSwitchFeedback(); feedController.dismissError() },
            )
        }
    }
}

/**
 * Batches rapid streaming token updates to Choreographer frame boundaries (`withFrameNanos`) so
 * multi-token bursts commit at most once per display refresh.
 */
@Composable
fun rememberFramePacedStreamingText(source: StateFlow<String>): State<String> {
    val rendered = remember(source) { mutableStateOf(source.value) }
    LaunchedEffect(source) {
        source.collect { latest ->
            if (rendered.value != latest) {
                withFrameNanos {
                    rendered.value = source.value
                }
            }
        }
    }
    return rendered
}
