package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.liveview.overlay.Wave11FAutomationStripSlot
import si.goat.mobile.features.liveview.overlay.Wave11FBoardSheetHost
import si.goat.mobile.features.liveview.overlay.Wave11FDictationControl
import si.goat.mobile.features.liveview.overlay.Wave11FFeedOverlays
import si.goat.mobile.features.liveview.overlay.Wave11FPreviewDockStrip
import si.goat.mobile.features.liveview.overlay.visiblePreviewChips
import si.goat.mobile.features.liveview.overlay.wave11fDictationActive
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
import androidx.compose.ui.zIndex
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.MachineInterestLevel
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.agents.CapsuleStopAction
import si.goat.mobile.features.threads.agents.CapsuleStopKind
import si.goat.mobile.features.threads.agents.SubagentFloatingCapsule
import si.goat.mobile.features.threads.agents.SubagentPillSegment
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuButton
import si.goat.mobile.features.threads.attach.ComposerAttachmentStrip
import si.goat.mobile.features.threads.attach.resolve
import si.goat.mobile.features.git.GitActionProgressOverlay
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.voice.live.ThreadLiveVoiceOverlayCard
import si.goat.mobile.features.voice.live.rememberLiveVoiceActive
import si.goat.mobile.features.voice.live.rememberThreadLiveVoiceController
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.theme.GoatTheme

private const val MAX_COMPUTER_USE_HISTORY_ENTRIES = 100
private val EmptyThreadMetadataFlow: StateFlow<Map<String, ThreadListItemMetadata>> = MutableStateFlow(emptyMap())

private data class ThreadHeaderSlice(
    val title: String,
    val projectName: String,
    val environmentName: String,
    val hasSnapshot: Boolean,
    val localWorkspaceAvailable: Boolean,
    val isStreaming: Boolean = false,
    val runBoundaries: List<ThreadRunBoundary> = emptyList(),
)

private data class ThreadFeedOverlaySlice(
    val environmentName: String,
    val isOffline: Boolean,
    val isStreaming: Boolean,
    val subagentPill: SubagentPillSegment?,
)

private data class ThreadComposerFeedSlice(
    val errorMessage: String?,
    val hasOpenRequest: Boolean,
    val hasPendingApproval: Boolean,
    val canOperateThread: Boolean,
    val heldTurnId: String?,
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
    val ref = threadRef ?: refFlow!!.collectAsStateWithLifecycle(
        initialValue = resolveThreadRef(threadId, routeEnvironmentId, coreClient.workspace.value),
    ).value
    val environmentId = ref.environmentId
    val rawId = ref.threadId
    val threadKey = coreClient.threadKey(environmentId, rawId)
    val vmScope = remember(coreClient, threadKey) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    DisposableEffect(coreClient, environmentId, rawId) {
        val presence = coreClient as? ClientPresenceClient
        if (presence != null && environmentId.isNotBlank() && rawId.isNotBlank()) {
            presence.setActiveThreadPresence(environmentId, rawId)
        }
        onDispose {
            if (presence != null && environmentId.isNotBlank() && rawId.isNotBlank()) {
                presence.clearActiveThreadPresence(environmentId, rawId)
            }
        }
    }
    val resources = LocalContext.current.resources
    val viewModel = remember(coreClient, threadKey, vmScope, draftStore, resources) {
        ThreadViewModel(
            threadId = threadKey,
            coreClient = coreClient,
            scope = vmScope,
            draftStore = draftStore,
            resolveComposerText = { it.resolve(resources) },
            includeLegacyPresentationRows = false,
        )
    }
    val feedController = remember(coreClient, threadKey, vmScope, resources) {
        ThreadFeedController(threadKey, coreClient, vmScope) { it.resolve(resources) }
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
    var revertCheckpointTurn by remember(coreClient, threadKey) { mutableStateOf<Int?>(null) }
    val onOpenComputerUseHistory = remember(coreClient, threadKey) { { showComputerUseHistory = true } }
    // Keyed strictly per (coreClient, threadId) so scroll position never bleeds across threads.
    val listState = remember(coreClient, threadKey) { LazyListState() }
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
    val feedActions = remember(
        feedController, viewModel, controlCoordinator, clipboard, onOpenThread, wave11f, coreClient,
        environmentId, rawId, navigator, workspaceRoot, actionSlice,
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
            onFork = onOpenThread?.let { open -> { messageId -> feedController.fork(messageId, open) } },
            onOpenThread = onOpenThread,
            onOpenBoard = { wave11f.openBoard() },
            onOpenAutomation = openAutomationSettings(navigator),
            onApprovePlan = {
                feedController.sendPlanDecision("Approved. Please proceed with the plan.", viewModel.uiState.value.composerSelection)
            },
            onRevisePlan = { _, feedback ->
                val prompt = if (feedback.isBlank()) "Please reject this plan and propose an alternative." else "Please revise the plan:\n$feedback"
                feedController.sendPlanDecision(prompt, viewModel.uiState.value.composerSelection)
            },
            onSavePlanToWorkspace = { relPath, md ->
                saveProposedPlanToWorkspaceRpc(coreClient, environmentId, rawId, workspaceRoot.orEmpty(), relPath, md)
            },
            onRevertCheckpoint = if (controlCoordinator.isAvailable) { { _, turn -> revertCheckpointTurn = turn } } else null,
            checkpointTurnByRunId = actionSlice.checkpointTurnByRunId,
            canOperateThread = actionSlice.canOperateThread,
            workspaceRoot = workspaceRoot,
            boardFlow = wave11f.board,
            workspaceFlow = coreClient.workspace,
            metadataFlow = (coreClient as? ThreadsListClient)?.threadsListMetadata,
            currentEnvironmentId = environmentId,
            onRetryFileChangeDiff = feedController::retryFileChangeDiff,
        )
    }

    ThreadModelPickerSlot(viewModel = viewModel)

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .navigationBarsPadding()
            .imePadding(),
    ) {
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
            onRequestRevertCheckpoint = { turn -> revertCheckpointTurn = turn },
        )
        Wave11FAutomationStripSlot(wave11f)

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

        ThreadComposerSection(
            threadId = threadId,
            environmentId = environmentId,
            coreClient = coreClient,
            viewModel = viewModel,
            feedController = feedController,
            controlCoordinator = controlCoordinator,
            draftStore = draftStore,
            wave11f = wave11f,
            onOpenThread = onOpenThread,
        )
    }
    Wave11FBoardSheetHost(wave11f) // Hook for Wave 11F (N5-201): RN MobileBoardHost.tsx
    revertCheckpointTurn?.let { turn ->
        ThreadCheckpointRevertDialog(
            targetTurn = turn,
            onRevertWithFiles = { controlCoordinator.revertCheckpoint(restoreFiles = true, turn = turn) },
            onRevertConversationOnly = { controlCoordinator.revertCheckpoint(restoreFiles = false, turn = turn) },
            onUndoLastRevert = { controlCoordinator.revertCheckpoint(restoreFiles = true, undo = true) },
            onDismiss = { revertCheckpointTurn = null },
        )
    }
    if (showComputerUseHistory) {
        ThreadComputerUseHistorySlot(
            viewModel = viewModel,
            onDismiss = { showComputerUseHistory = false },
        )
    }
}

@Composable
private fun ThreadHeaderSlot(
    ref: GoatThreadRef,
    threadKey: String,
    coreClient: GoatCoreClient,
    viewModel: ThreadViewModel,
    feedController: ThreadFeedController,
    controlCoordinator: ThreadControlCoordinator,
    wave11f: Wave11FThreadSurfaces,
    onNavigateBack: (() -> Unit)?,
    onOpenThread: ((String) -> Unit)?,
    destinations: ThreadChromeDestinations?,
    onOpenComputerUseHistory: () -> Unit,
    onRequestRevertCheckpoint: (Int) -> Unit,
) {
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val metadataFlow = remember(coreClient) {
        (coreClient as? ThreadsListClient)?.threadsListMetadata ?: EmptyThreadMetadataFlow
    }
    val threadMetadata by metadataFlow.collectAsStateWithLifecycle()
    val headerFlow = remember(viewModel) {
        viewModel.uiState
            .map {
                ThreadHeaderSlice(
                    title = it.title,
                    projectName = it.projectName,
                    environmentName = it.environmentName,
                    hasSnapshot = it.hasSnapshot,
                    localWorkspaceAvailable = it.localWorkspaceAvailable,
                    isStreaming = it.isStreaming,
                    runBoundaries = it.runBoundaries,
                )
            }
            .distinctUntilChanged()
    }
    val initialHeader = remember(viewModel) {
        val current = viewModel.uiState.value
        ThreadHeaderSlice(
            title = current.title,
            projectName = current.projectName,
            environmentName = current.environmentName,
            hasSnapshot = current.hasSnapshot,
            localWorkspaceAvailable = current.localWorkspaceAvailable,
            isStreaming = current.isStreaming,
            runBoundaries = current.runBoundaries,
        )
    }
    val headerSlice by headerFlow.collectAsStateWithLifecycle(initialValue = initialHeader)
    val headerFeedFlow = remember(feedController) {
        feedController.uiState.map { it.presentation to it.latestCheckpointTurn }.distinctUntilChanged()
    }
    val (presentation, latestCheckpointTurn) = headerFeedFlow.collectAsStateWithLifecycle(
        initialValue = feedController.uiState.value.presentation to feedController.uiState.value.latestCheckpointTurn,
    ).value
    val headerState = remember(headerSlice) {
        ThreadUiState(
            title = headerSlice.title,
            projectName = headerSlice.projectName,
            environmentName = headerSlice.environmentName,
            hasSnapshot = headerSlice.hasSnapshot,
            localWorkspaceAvailable = headerSlice.localWorkspaceAvailable,
            isStreaming = headerSlice.isStreaming,
            runBoundaries = headerSlice.runBoundaries,
        )
    }
    val hasQueuedFlow = remember(viewModel) {
        viewModel.uiState
            .map { state -> state.outbox.any { ThreadControlCoordinator.isServerQueuedInputId(it.id) } }
            .distinctUntilChanged()
    }
    val hasQueuedMessages by hasQueuedFlow.collectAsStateWithLifecycle(
        initialValue = viewModel.uiState.value.outbox.any { ThreadControlCoordinator.isServerQueuedInputId(it.id) },
    )
    Box(modifier = Modifier.fillMaxWidth().zIndex(1f)) {
        ThreadRouteHeader(
            ref = ref,
            state = headerState,
            workspace = workspace,
            presentation = presentation,
            surfaces = wave11f,
            onBack = onNavigateBack,
            destinations = destinations,
            onCopyThreadFeedback = viewModel::showFeedback,
            onOpenComputerUseHistory = onOpenComputerUseHistory,
            controlCoordinator = controlCoordinator,
            hasQueuedMessages = hasQueuedMessages,
            coreClient = coreClient,
            threadKey = threadKey,
            threadMetadata = threadMetadata,
            onOpenThread = onOpenThread,
            onFeedback = viewModel::showFeedback,
            latestCheckpointTurn = latestCheckpointTurn,
            onRequestRevertCheckpoint = onRequestRevertCheckpoint,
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
    val oldestVisible by remember(listState) {
        derivedStateOf { listState.layoutInfo.totalItemsCount > 0 && !listState.canScrollForward }
    }
    LaunchedEffect(feedController, oldestVisible, feed.hasMoreHistory, feed.rows.firstOrNull()?.key) {
        if (oldestVisible && feed.hasMoreHistory) feedController.loadOlderHistory()
    }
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
        )
    }
    ProvideRichContent(richScope) {
        val chips = visiblePreviewChips(wave11f)
        val hasFloatingBottomControl = effectiveSubagentPill != null || showJumpToBottom || chips.isNotEmpty()
        Column(modifier = modifier) {
            ThreadWorktreeSetupSlot(feed = feed, controller = feedController, controlCoordinator = controlCoordinator)
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                ThreadFeedList(
                    hasFloatingChips = hasFloatingBottomControl,
                    rows = feed.rows,
                    presentation = feed.presentation,
                    listState = listState,
                    streamingState = framePacedStreamState,
                    actions = feedActions,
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
                val messages = remember(feed.rows) {
                    feed.rows.asReversed().mapNotNull { (it as? ThreadFeedRow.Message)?.message?.item }
                }
                Wave11FFeedOverlays(wave11f, messages, listState, chips) { id ->
                    feed.rows.asReversed().indexOfFirst { it is ThreadFeedRow.Message && it.message.item.id == id }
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

@Composable
private fun ThreadComposerSection(
    threadId: String,
    environmentId: String,
    coreClient: GoatCoreClient,
    viewModel: ThreadViewModel,
    feedController: ThreadFeedController,
    controlCoordinator: ThreadControlCoordinator,
    draftStore: ThreadDraftStore?,
    wave11f: Wave11FThreadSurfaces,
    onOpenThread: ((String) -> Unit)? = null,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val feedSliceFlow = remember(feedController) {
        feedController.uiState
            .map {
                ThreadComposerFeedSlice(
                    errorMessage = it.errorMessage,
                    hasOpenRequest = it.question != null || it.approval != null || it.secretRequest != null || it.handoffRequest != null || it.pendingResend != null || it.usageLimitRecovery != null,
                    hasPendingApproval = it.approval != null && !it.approvalClosed,
                    canOperateThread = it.canOperateThread,
                    heldTurnId = it.heldTurnId,
                )
            }
            .distinctUntilChanged()
    }
    val initialFeedSlice = remember(feedController) {
        val current = feedController.uiState.value
        ThreadComposerFeedSlice(
            errorMessage = current.errorMessage,
            hasOpenRequest = current.question != null || current.approval != null || current.secretRequest != null || current.handoffRequest != null || current.pendingResend != null || current.usageLimitRecovery != null,
            hasPendingApproval = current.approval != null && !current.approvalClosed,
            canOperateThread = current.canOperateThread,
            heldTurnId = current.heldTurnId,
        )
    }
    val feedSlice by feedSliceFlow.collectAsStateWithLifecycle(initialValue = initialFeedSlice)

    val popover = state.popoverState
    if (popover != null && popover.isVisible) {
        ThreadComposerPopover(
            state = popover,
            onSelect = { row ->
                viewModel.selectPopoverRow(
                    row = row,
                    onOpenBoard = { wave11f.openBoard() },
                    onOpenThread = onOpenThread,
                )
            },
            onDismiss = viewModel::dismissPopover,
        )
    }

    if (state.feedbackMessage != null || (feedSlice.errorMessage != null && !feedSlice.hasOpenRequest)) {
        Box(modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp)) {
            GoatFeedbackBanner(
                message = state.feedbackMessage ?: feedSlice.errorMessage.orEmpty(),
                isWarning = true,
                onDismiss = { viewModel.dismissFeedback(); feedController.dismissError() },
            )
        }
    }

    val liveVoice = rememberThreadLiveVoiceController(coreClient, environmentId, threadId)
    var liveVoiceOpen by remember(coreClient, threadId) { mutableStateOf(false) }
    val liveVoiceActive = rememberLiveVoiceActive(liveVoice)
    if (liveVoiceOpen && liveVoice != null) {
        ThreadLiveVoiceOverlayCard(controller = liveVoice, onDismiss = { liveVoiceOpen = false })
    }

    ThreadQueueStripSlot(
        outbox = state.outbox,
        heldTurnId = feedSlice.heldTurnId,
        canOperateThread = feedSlice.canOperateThread,
        controlCoordinator = controlCoordinator,
        onCancelOutbox = viewModel::cancelOutbox,
    )

    ThreadComposerBar(
        state = state, onDraftChange = viewModel::updateDraftText, onSend = viewModel::sendMessage, onAlternateSend = viewModel::sendAlternateMessage,
        onStop = viewModel::stopRun, onOpenModelPicker = viewModel::openModelPicker, onRemoveAttachment = viewModel::removeAttachment,
        attachButton = {
            ComposerAttachmentMenuButton(
                threadId = threadId,
                environmentId = environmentId,
                coreClient = coreClient,
                existingAttachmentCount = state.attachments.size,
                disabled = !state.hasSnapshot || state.isSending,
                isDraft = false,
                onAttachmentsAdded = viewModel::addAttachments,
            )
        },
        attachmentsStrip = {
            ComposerAttachmentStrip(
                attachments = state.attachments,
                onRemove = viewModel::removeAttachment,
            )
        },
        dictation = if (wave11f.dictationTranscriber == null) null else { m -> Wave11FDictationControl(wave11f, draftStore, state.title, !state.hasSnapshot || state.isSending, state.draftText, viewModel::updateDraftText, viewModel::sendMessage, m) }, // Hook for Wave 11F (N5-201)
        dictationActive = wave11fDictationActive(wave11f), // Hook for Wave 11F (N5-201)
        sendAllowed = feedSlice.canOperateThread,
        hasPendingApproval = feedSlice.hasPendingApproval,
        onStartLiveVoice = liveVoice?.let { c -> { liveVoiceOpen = true; if (!c.snapshot.value.isActive) c.start() } },
        liveVoiceActive = liveVoiceActive,
    )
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
