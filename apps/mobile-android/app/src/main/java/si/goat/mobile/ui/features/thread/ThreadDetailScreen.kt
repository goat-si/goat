package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.features.composerattach.ComposerAttachmentMenuButton
import si.goat.mobile.features.composerattach.ComposerAttachmentStrip
import si.goat.mobile.features.composerattach.resolve
import si.goat.mobile.features.conversationfind.ConversationFindBar
import si.goat.mobile.features.conversationfind.ConversationFindEntry
import si.goat.mobile.features.conversationfind.HistorySearchHit
import si.goat.mobile.features.git.GitActionProgressOverlay
import si.goat.mobile.features.threadboard.ThreadBoardSheet
import si.goat.mobile.features.threadboard.ThreadBoardViewModel
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.ui.adaptive.ThreadCopyTarget
import si.goat.mobile.ui.adaptive.threadChipClipHtml
import si.goat.mobile.ui.adaptive.threadChipReference
import si.goat.mobile.ui.adaptive.writeThreadCopyTarget
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.LocalGoatHaptics
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * 120Hz-ready thread detail surface:
 * - `LazyColumn(reverseLayout = true)` with composite keys (`kind:id`) + `contentType`.
 * - `derivedStateOf { listState.canScrollBackward }` for jump-to-bottom pill with unread count.
 * - Streaming tail batched via `withFrameNanos` inside leaf composable without `animateItem()`.
 * - Full composer with `imePadding()`, `@mention` / `/slash` autocomplete, model/effort/mode
 *   picker, attachments, stop/send, and offline outbox retry/cancel.
 */
@Composable
fun ThreadDetailScreen(
    threadId: String,
    coreClient: GoatCoreClient,
    onNavigateBack: (() -> Unit)?,
    draftStore: ThreadDraftStore? = null,
    isPreviewDemoActive: Boolean = false,
    modifier: Modifier = Modifier,
    /** The thread route's environment (RN ThreadRouteScreen route params); null where no route carries one. */
    routeEnvironmentId: String? = null,
    destinations: ThreadChromeDestinations = ThreadChromeDestinations.None,
    wave11FHooks: ThreadWave11FHooks = ThreadWave11FHooks.None,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val haptics = LocalGoatHaptics.current
    val uiScope = rememberCoroutineScope()
    val vmScope = remember(coreClient, threadId) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    val resources = LocalContext.current.resources
    val viewModel = remember(coreClient, threadId, vmScope, draftStore, resources) {
        ThreadViewModel(
            threadId = threadId,
            coreClient = coreClient,
            scope = vmScope,
            draftStore = draftStore,
            resolveComposerText = { it.resolve(resources) },
        )
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val explicitEnvId = routeEnvironmentId?.takeIf { it.isNotBlank() }
    val environmentId = explicitEnvId
        ?: workspace.threads.firstOrNull { it.id == threadId }
            ?.environmentId?.takeIf { it.isNotBlank() }
        ?: (workspace.connectionState as? CoreConnectionState.Connected)?.environmentId.orEmpty()
    val chrome by remember(coreClient, threadId, environmentId) {
        coreClient.observeThreadChrome(threadId = threadId, environmentId = environmentId)
    }.collectAsStateWithLifecycle()
    val framePacedStreamState = rememberFramePacedStreamingText(viewModel.streamingDelta)
    val imeVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    var findOpen by rememberSaveable(threadId) { mutableStateOf(false) }
    var findOpenId by rememberSaveable(threadId) { mutableIntStateOf(0) }
    var boardOpen by rememberSaveable(threadId) { mutableStateOf(false) }

    // Keyed strictly per (coreClient, threadId) so scroll position never bleeds across threads.
    val listState = remember(coreClient, threadId) { LazyListState() }
    val showJumpToBottom by remember(listState) {
        derivedStateOf { listState.canScrollBackward }
    }
    val resolvedEnvId = explicitEnvId ?: environmentId.ifBlank { chrome?.environmentId.orEmpty() }
    val resolvedTitle = threadHeaderTitle(state.title, chrome)
    val resolvedSubtitle = threadHeaderSubtitle(
        chrome = chrome,
        fallbackEnvironmentName = if (state.hasSnapshot) state.environmentName else null,
    )
    val canOpenBoard = wave11FHooks.boardClient != null && chrome?.board != null
    val resolvedDestinations = remember(
        destinations,
        resolvedEnvId,
        threadId,
        resolvedTitle,
        context,
        haptics,
        canOpenBoard,
    ) {
        destinations.withLocalActions(
            copyThread = {
                val ref = GoatThreadRef(resolvedEnvId, threadId)
                val chip = ThreadCopyTarget.ThreadChip(
                    text = threadChipReference(ref, resolvedTitle),
                    html = threadChipClipHtml(ref, resolvedTitle),
                )
                if (writeThreadCopyTarget(context, chip)) {
                    haptics.lightTap()
                }
            },
            openFind = {
                findOpen = true
                findOpenId += 1
            },
            openBoard = if (canOpenBoard) {
                { boardOpen = true }
            } else {
                null
            },
        )
    }
    val historyHitHandler: ((HistorySearchHit, String) -> Unit)? = remember(
        wave11FHooks.historySearchClient,
        wave11FHooks.onOpenHistoryHit,
        wave11FHooks.onOpenThread,
        threadId,
        state.items,
        uiScope,
        listState,
    ) {
        val explicit = wave11FHooks.onOpenHistoryHit
        when {
            explicit != null -> explicit
            wave11FHooks.historySearchClient != null -> { hit: HistorySearchHit, _: String ->
                if (hit.threadId == threadId) {
                    hit.messageId?.let { messageId ->
                        state.items.indexOfFirst { it.id == messageId }
                            .takeIf { it >= 0 }
                            ?.let { index -> uiScope.launch { listState.animateScrollToItem(index) } }
                    }
                } else {
                    wave11FHooks.onOpenThread?.invoke(hit.threadId)
                }
                Unit
            }
            else -> null
        }
    }
    val headerActions = remember(chrome, resolvedDestinations) {
        threadHeaderActions(chrome, resolvedDestinations)
    }
    val menuItems = remember(chrome, resolvedDestinations) {
        threadActionsMenuItems(chrome, resolvedDestinations)
    }
    val findEntries = remember(state.items) {
        state.items.asReversed()
            .filter {
                (it.kind == ThreadMessageKind.USER || it.kind == ThreadMessageKind.ASSISTANT) &&
                    it.body.isNotEmpty()
            }
            .map { ConversationFindEntry(it.id, it.body) }
    }

    if (state.showModelPickerSheet) {
        ComposerModelPickerSheet(
            models = state.availableModels,
            selection = state.composerSelection,
            onSelect = viewModel::updateComposerSelection,
            onDismiss = viewModel::dismissModelPicker,
        )
    }

    val boardEntry = chrome?.board
    val boardClient = wave11FHooks.boardClient
    if (boardOpen && boardEntry != null && boardClient != null) {
        val boardViewModel: ThreadBoardViewModel = viewModel(
            key = "board:$resolvedEnvId:$threadId:${boardEntry.boardId}",
        ) {
            ThreadBoardViewModel(
                client = boardClient,
                boardId = boardEntry.boardId,
                canWrite = chrome?.remoteManagementReason.isNullOrBlank(),
                threadId = threadId,
                rescueClient = wave11FHooks.boardRescueClient,
            )
        }
        LaunchedEffect(
            boardViewModel,
            wave11FHooks.boardActiveRunIds,
            wave11FHooks.boardForceStopAllowed,
            wave11FHooks.boardThreadForceStopSupported,
        ) {
            boardViewModel.applyRescueContext(
                activeRunIds = wave11FHooks.boardActiveRunIds,
                forceStopAllowed = wave11FHooks.boardForceStopAllowed,
                threadForceStopSupported = wave11FHooks.boardThreadForceStopSupported,
            )
        }
        ThreadBoardSheet(
            viewModel = boardViewModel,
            onDismiss = { boardOpen = false },
            onOpenEvent = {},
            rescueClient = wave11FHooks.boardRescueClient,
            onOpenThread = wave11FHooks.onOpenThread,
        )
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        ThreadHeaderBar(
            title = resolvedTitle,
            subtitle = resolvedSubtitle,
            onNavigateBack = onNavigateBack,
            directActions = headerActions,
            menuItems = menuItems,
            compact = imeVisible,
        )

        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            if (state.items.isEmpty()) {
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(24.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Surface(
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        color = colors.card,
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(20.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Text(
                                text = if (state.hasSnapshot) "Ready for messages" else "Thread unavailable",
                                style = MaterialTheme.typography.titleMedium,
                                color = colors.foreground,
                            )
                            Text(
                                text = if (state.hasSnapshot) {
                                    "Send a message, mention a bot with @, or run a /slash command to start " +
                                        "streaming output."
                                } else {
                                    "Connect a GOAT 2 host or enter interactive preview mode to open a live " +
                                        "thread session."
                                },
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            } else {
                LazyColumn(
                    state = listState,
                    reverseLayout = true,
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    items(
                        items = state.items,
                        key = { item -> item.compositeKey },
                        contentType = { item -> item.kind },
                    ) { item ->
                        ThreadFeedRow(
                            item = item,
                            streamingState = if (item.isStreaming) framePacedStreamState else null,
                            isToolExpanded = item.id in state.expandedToolCallIds,
                            draftAskAnswer = item.ask?.let { state.draftAskAnswers[it.askId] }.orEmpty(),
                            onToggleToolExpanded = { viewModel.toggleToolCallExpanded(item.id) },
                            onRespondApproval = viewModel::respondToApproval,
                            onAskDraftChange = viewModel::updateAskDraft,
                            onSubmitAskAnswer = viewModel::submitAskAnswer,
                            onCopyCode = { /* clipboard write handled in component */ },
                            environmentId = resolvedEnvId,
                            hostCalls = coreClient,
                            draftQuestionAttachments = state.draftQuestionAttachments,
                            onQuestionAttachmentsAdded = viewModel::addQuestionAttachments,
                            onRemoveQuestionAttachment = viewModel::removeQuestionAttachment,
                        )
                    }
                }
            }

            if (showJumpToBottom || state.unreadBelowCount > 0) {
                JumpToBottomPill(
                    unreadCount = state.unreadBelowCount,
                    onClick = {
                        viewModel.markScrolledToBottom()
                        uiScope.launch { listState.animateScrollToItem(0) }
                    },
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(16.dp),
                )
            }

            if (findOpen || resolvedEnvId.isNotBlank()) {
                Column(
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (findOpen) {
                        ConversationFindBar(
                            entries = findEntries,
                            hasOlderHistory = false,
                            onRevealMatch = { match ->
                                state.items.indexOfFirst { it.id == match.entryId }
                                    .takeIf { it >= 0 }
                                    ?.let { index -> uiScope.launch { listState.animateScrollToItem(index) } }
                            },
                            onClose = { findOpen = false },
                            modifier = Modifier.fillMaxWidth(),
                            openId = findOpenId,
                            threadId = threadId,
                            historySearchClient = wave11FHooks.historySearchClient,
                            onOpenHistoryHit = historyHitHandler,
                        )
                    }
                    // RN ThreadRouteScreen.tsx:1220-1224 GitActionProgressOverlay:
                    // git actions report here after their sheet closes.
                    if (resolvedEnvId.isNotBlank()) {
                        GitActionProgressOverlay(
                            ref = GoatThreadRef(resolvedEnvId, threadId),
                            prCalls = coreClient,
                        )
                    }
                }
            }
        }

        if (state.outbox.isNotEmpty()) {
            OutboxQueueSection(
                items = state.outbox,
                onRetry = viewModel::retryOutbox,
                onCancel = viewModel::cancelOutbox,
            )
        }

        if (state.autocompleteSuggestions.isNotEmpty()) {
            ComposerAutocompletePanel(
                suggestions = state.autocompleteSuggestions,
                onSelect = viewModel::applySuggestion,
            )
        }

        if (state.feedbackMessage != null) {
            Box(modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp)) {
                GoatFeedbackBanner(
                    message = state.feedbackMessage.orEmpty(),
                    isWarning = true,
                    onDismiss = viewModel::dismissFeedback,
                )
            }
        }

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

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
                    environmentId = resolvedEnvId,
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
        )
    }
}

@Composable
private fun JumpToBottomPill(
    unreadCount: Int,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(24.dp),
        color = colors.primary,
        contentColor = colors.onPrimary,
        modifier = modifier.height(GoatTokens.MinTouchTarget),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(
                imageVector = Icons.Rounded.KeyboardArrowDown,
                contentDescription = "Jump to latest message",
                tint = colors.onPrimary,
                modifier = Modifier.size(20.dp),
            )
            if (unreadCount > 0) {
                Text(
                    text = "$unreadCount new",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.onPrimary,
                )
            }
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
