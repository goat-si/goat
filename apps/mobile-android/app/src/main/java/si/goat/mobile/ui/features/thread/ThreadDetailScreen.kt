package si.goat.mobile.ui.features.thread

import si.goat.mobile.features.wave11f.Wave11FAutomationStripSlot
import si.goat.mobile.features.wave11f.Wave11FBoardSheetHost
import si.goat.mobile.features.wave11f.Wave11FComputerUseHistoryDialog
import si.goat.mobile.features.wave11f.Wave11FDictationControl
import si.goat.mobile.features.wave11f.Wave11FFeedOverlays
import si.goat.mobile.features.wave11f.Wave11FPreviewDockStrip
import si.goat.mobile.features.wave11f.visiblePreviewChips
import si.goat.mobile.features.wave11f.wave11fDictationActive
import si.goat.mobile.features.wave11f.rememberWave11FThreadSurfaces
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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.KeyboardArrowDown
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
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.core.ClientPresenceClient
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.agentawareness.CapsuleStopAction
import si.goat.mobile.features.agentawareness.CapsuleStopKind
import si.goat.mobile.features.agentawareness.SubagentFloatingCapsule
import si.goat.mobile.features.composerattach.ComposerAttachmentMenuButton
import si.goat.mobile.features.composerattach.ComposerAttachmentStrip
import si.goat.mobile.features.composerattach.resolve
import si.goat.mobile.features.git.GitActionProgressOverlay
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatHeaderCircleButton
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val ref = threadRef ?: resolveThreadRef(threadId, routeEnvironmentId, workspace)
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
    val viewModel = remember(coreClient, threadId, vmScope, draftStore, resources) {
        ThreadViewModel(
            threadId = threadKey,
            coreClient = coreClient,
            scope = vmScope,
            draftStore = draftStore,
            resolveComposerText = { it.resolve(resources) },
        )
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val feedController = remember(coreClient, threadKey, vmScope, resources) {
        ThreadFeedController(threadKey, coreClient, vmScope) { it.resolve(resources) }
    }
    val feed by feedController.uiState.collectAsStateWithLifecycle()
    val clipboard = LocalClipboardManager.current
    val wave11f = rememberWave11FThreadSurfaces(coreClient, environmentId, rawId)
    val boardBinding by wave11f.board.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel, boardBinding != null) {
        viewModel.setHasBoard(boardBinding != null)
    }
    var showComputerUseHistory by remember(coreClient, threadKey) { mutableStateOf(false) }
    val computerUseHistoryEntries = remember(state.items) {
        state.items.asReversed().mapNotNull { item ->
            if (item.toolCall == null) return@mapNotNull null
            val glyph = resolveWorkLogGlyph(item)
            if (glyph == WorkLogMicroGlyphKind.COMPUTER ||
                glyph == WorkLogMicroGlyphKind.BROWSER ||
                glyph == WorkLogMicroGlyphKind.PHONE
            ) {
                "${item.timestampLabel} · ${resolveWorkLogRowLabel(item, expanded = false)}"
            } else {
                null
            }
        }
    }
    val framePacedStreamState = rememberFramePacedStreamingText(viewModel.streamingDelta)
    // Keyed strictly per (coreClient, threadId) so scroll position never bleeds across threads.
    val listState = remember(coreClient, threadKey) { LazyListState() }
    var pendingRevealSubagents by remember(coreClient, threadKey) { mutableStateOf(false) }
    LaunchedEffect(pendingRevealSubagents, feed.rows) {
        if (!pendingRevealSubagents) return@LaunchedEffect
        val idx = feed.rows.asReversed().indexOfFirst { it is ThreadFeedRow.Subagents }
        if (idx >= 0) {
            pendingRevealSubagents = false
            listState.animateScrollToItem(idx)
        }
    }
    val showJumpToBottom by remember(listState) {
        derivedStateOf { listState.canScrollBackward }
    }

    val oldestVisible by remember(listState) {
        derivedStateOf { listState.layoutInfo.totalItemsCount > 0 && !listState.canScrollForward }
    }
    LaunchedEffect(feedController, oldestVisible, feed.hasMoreHistory, feed.rows.firstOrNull()?.key) {
        if (oldestVisible && feed.hasMoreHistory) feedController.loadOlderHistory()
    }
    val latestUserKey = feed.rows.lastOrNull {
        it is ThreadFeedRow.PendingMessage ||
            (it is ThreadFeedRow.Message && it.message.item.kind == si.goat.mobile.core.ThreadMessageKind.USER)
    }?.key
    var priorUserKey by remember(listState) { mutableStateOf(latestUserKey) }
    LaunchedEffect(listState, latestUserKey) {
        if (latestUserKey != null && latestUserKey != priorUserKey && feed.rows.isNotEmpty()) {
            listState.scrollToItem(0)
        }
        priorUserKey = latestUserKey
    }

    if (state.showModelPickerSheet) {
        ComposerModelPickerSheet(
            models = state.availableModels,
            selection = state.composerSelection,
            onSelect = viewModel::updateComposerSelection,
            onDismiss = viewModel::dismissModelPicker,
        )
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Box(modifier = Modifier.fillMaxWidth().zIndex(1f)) {
            ThreadRouteHeader(
                ref = ref,
                state = state,
                workspace = workspace,
                presentation = feed.presentation,
                surfaces = wave11f,
                onBack = onNavigateBack,
                destinations = destinations,
                onCopyThreadFeedback = viewModel::showFeedback,
                onOpenSideChat = viewModel::prepareSideChat,
                onOpenComputerUseHistory = { showComputerUseHistory = true },
            )
        }
        Wave11FAutomationStripSlot(wave11f)

        val navigator = si.goat.mobile.navigation.LocalGoatNavigator.current
        val online = !state.isOffline && !workspace.isOffline
        val richScope = remember(coreClient, ref, state.environmentName, feed.canOperateThread, online, navigator) {
            threadRichScope(coreClient, ref, state.environmentName, feed.canOperateThread, online, navigator)
        }
        ProvideRichContent(richScope) {
            val chips = visiblePreviewChips(wave11f)
            val hasFloatingBottomControl = state.subagentPill != null || showJumpToBottom || chips.isNotEmpty()
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                ThreadFeedList(
                    hasFloatingChips = hasFloatingBottomControl,
                    rows = feed.rows,
                    presentation = feed.presentation,
                    listState = listState,
                    streamingState = framePacedStreamState,
                    actions = ThreadFeedActions(
                        onToggleRunFold = feedController::toggleRunFold,
                        onToggleWorkGroup = feedController::toggleWorkGroup,
                        onToggleWorkRow = feedController::toggleWorkRow,
                        onCopy = { text -> clipboard.setText(AnnotatedString(text)) },
                        onRetryLoad = viewModel::retryLoad,
                        onRetryPending = viewModel::retryOutbox,
                        onCancelPending = viewModel::cancelOutbox,
                        onEditPending = viewModel::editPending,
                        onFork = onOpenThread?.let { open -> { messageId -> feedController.fork(messageId, open) } },
                        onOpenThread = onOpenThread,
                    ),
                )

                if (state.subagentPill != null || showJumpToBottom) {
                    Row(
                        modifier = Modifier
                            .align(Alignment.BottomEnd)
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        if (state.subagentPill != null) {
                            SubagentFloatingCapsule(
                                pill = state.subagentPill,
                                statusLabel = null,
                                stopAction = if (state.isStreaming && feed.canOperateThread) {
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
                                    viewModel.revealLatestSubagents()
                                    val immediateIdx = feed.rows.asReversed().indexOfFirst { it is ThreadFeedRow.Subagents }
                                    if (immediateIdx >= 0) {
                                        uiScope.launch { listState.animateScrollToItem(immediateIdx) }
                                    } else {
                                        val latestSubagentRunId = state.items.firstOrNull { it.subagent != null }?.runId
                                        val foldToExpand = feed.rows.asReversed()
                                            .filterIsInstance<ThreadFeedRow.RunFold>()
                                            .firstOrNull { !it.expanded && (latestSubagentRunId == null || it.fold.runId == latestSubagentRunId) }
                                            ?: feed.rows.asReversed().filterIsInstance<ThreadFeedRow.RunFold>().firstOrNull { !it.expanded }
                                        if (foldToExpand != null) {
                                            pendingRevealSubagents = true
                                            feedController.toggleRunFold(foldToExpand.fold.runId)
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
                if (environmentId.isNotBlank()) {
                    GitActionProgressOverlay(
                        ref = GoatThreadRef(environmentId, rawId),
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

            ThreadPendingRequestSlot(
                feed = feed,
                controller = feedController,
                environmentId = environmentId,
                hostCalls = coreClient,
                onStop = viewModel::stopRun,
            )
        }

        val popover = state.popoverState
        if (popover != null && popover.isVisible) {
            ThreadComposerPopover(
                state = popover,
                onSelect = { row ->
                    viewModel.selectPopoverRow(
                        row = row,
                        onOpenBoard = { wave11f.openBoard() },
                    )
                },
                onDismiss = viewModel::dismissPopover,
            )
        }

        if (state.feedbackMessage != null || (feed.errorMessage != null && feed.question == null && feed.approval == null)) {
            Box(modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp)) {
                GoatFeedbackBanner(
                    message = state.feedbackMessage ?: feed.errorMessage.orEmpty(),
                    isWarning = true,
                    onDismiss = { viewModel.dismissFeedback(); feedController.dismissError() },
                )
            }
        }

        ThreadComposerBar(
            state = state,
            onDraftChange = viewModel::updateDraftText,
            onSend = viewModel::sendMessage,
            onStop = viewModel::stopRun,
            onOpenModelPicker = viewModel::openModelPicker,
            onRemoveAttachment = viewModel::removeAttachment,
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
            hasPendingApproval = feed.approval != null && !feed.approvalClosed,
        )
    }
    Wave11FBoardSheetHost(wave11f) // Hook for Wave 11F (N5-201): RN MobileBoardHost.tsx
    if (showComputerUseHistory) {
        Wave11FComputerUseHistoryDialog(
            entries = computerUseHistoryEntries,
            onDismiss = { showComputerUseHistory = false },
        )
    }
}

@Composable
private fun JumpToBottomPill(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    // Scroll to end (RN floating-working-control.tsx; the floating control itself is lane 12G's and replaces this).
    GoatHeaderCircleButton(
        icon = Icons.Rounded.KeyboardArrowDown,
        contentDescription = "Scroll to end",
        onClick = onClick,
        modifier = modifier,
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
