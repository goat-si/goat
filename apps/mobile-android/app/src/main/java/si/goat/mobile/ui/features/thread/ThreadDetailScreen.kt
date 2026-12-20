package si.goat.mobile.ui.features.thread

import si.goat.mobile.features.wave11f.Wave11FAutomationStripSlot
import si.goat.mobile.features.wave11f.Wave11FBoardSheetHost
import si.goat.mobile.features.wave11f.Wave11FDictationControl
import si.goat.mobile.features.wave11f.Wave11FFeedOverlays
import si.goat.mobile.features.wave11f.wave11fDictationActive
import si.goat.mobile.features.wave11f.Wave11FThreadActionsButton
import si.goat.mobile.features.wave11f.rememberWave11FThreadSurfaces
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.material.icons.rounded.CallMerge
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.DiffScope
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.composerattach.ComposerAttachmentMenuButton
import si.goat.mobile.features.composerattach.ComposerAttachmentStrip
import si.goat.mobile.features.composerattach.resolve
import si.goat.mobile.features.diffviewer.DiffViewerScreen
import si.goat.mobile.features.filesbrowser.FilesBrowserScreen
import si.goat.mobile.features.git.GitActionProgressOverlay
import si.goat.mobile.features.terminal.TerminalScreen
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

enum class ThreadDevSurfaceSheet {
    DIFF,
    FILES,
    TERMINAL,
}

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
    /** Opens the thread's linked pull requests (RN ThreadPullRequests sheet); null hides the PRs pill. */
    onOpenPullRequests: (() -> Unit)? = null,
    /** The thread route's environment (RN ThreadRouteScreen route params); null where no route carries one. */
    routeEnvironmentId: String? = null,
) {
    val colors = GoatTheme.colors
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
    val environmentId = routeEnvironmentId?.takeIf { it.isNotBlank() } ?: workspace.threads.firstOrNull { it.id == threadId }
        ?.environmentId?.takeIf { it.isNotBlank() }
        ?: (workspace.connectionState as? CoreConnectionState.Connected)?.environmentId.orEmpty()
    val navigator = LocalGoatNavigator.current
    val wave11f = rememberWave11FThreadSurfaces(coreClient, environmentId, threadId) // Hook for Wave 11F (N5-201)
    val framePacedStreamState = rememberFramePacedStreamingText(viewModel.streamingDelta)
    var activeDevSheet by rememberSaveable(threadId) { mutableStateOf<ThreadDevSurfaceSheet?>(null) }
    var pendingDiffScope by rememberSaveable(threadId) { mutableStateOf(DiffScope.WORKING_TREE) }

    BackHandler(enabled = activeDevSheet != null) {
        activeDevSheet = null
    }

    when (activeDevSheet) {
        ThreadDevSurfaceSheet.DIFF -> {
            DiffViewerScreen(
                threadId = threadId,
                coreClient = coreClient,
                initialScope = pendingDiffScope,
                onNavigateBack = { activeDevSheet = null },
                modifier = modifier,
            )
            return
        }
        ThreadDevSurfaceSheet.FILES -> {
            FilesBrowserScreen(
                threadId = threadId,
                coreClient = coreClient,
                onNavigateBack = { activeDevSheet = null },
                modifier = modifier,
            )
            return
        }
        ThreadDevSurfaceSheet.TERMINAL -> {
            TerminalScreen(
                threadId = threadId,
                coreClient = coreClient,
                onNavigateBack = { activeDevSheet = null },
                modifier = modifier,
            )
            return
        }
        null -> Unit
    }

    // Keyed strictly per (coreClient, threadId) so scroll position never bleeds across threads.
    val listState = remember(coreClient, threadId) { LazyListState() }
    val showJumpToBottom by remember(listState) {
        derivedStateOf { listState.canScrollBackward }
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
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        ThreadDetailHeader(
            title = state.title,
            subtitle = if (state.hasSnapshot) {
                "${state.environmentName} · ${state.modelLabel}"
            } else {
                "Waiting for core runtime"
            },
            isStreaming = state.isStreaming,
            onNavigateBack = onNavigateBack,
            trailing = { Wave11FThreadActionsButton(wave11f) }, // Hook for Wave 11F (N5-201): Thread actions
        )

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        Wave11FAutomationStripSlot(wave11f) // Hook for Wave 11F (N5-201): RN ThreadDetailScreen.tsx:1456-1467

        ThreadDevSurfaceToolbarStrip(
            onOpenDiff = {
                pendingDiffScope = DiffScope.WORKING_TREE
                activeDevSheet = ThreadDevSurfaceSheet.DIFF
            },
            onOpenFiles = { activeDevSheet = ThreadDevSurfaceSheet.FILES },
            onOpenTerminal = { activeDevSheet = ThreadDevSurfaceSheet.TERMINAL },
            onOpenPullRequests = onOpenPullRequests,
            // RN ThreadHeader.tsx:171-176 "Open git controls" -> ThreadRouteScreen.tsx:674-684 GitOverview on phones.
            onOpenGitControls = if (
                state.localWorkspaceAvailable && environmentId.isNotBlank() && navigator.canOpen(GoatRouteName.GitOverview)
            ) {
                { navigator.navigate(GoatRoute.GitOverview(GoatThreadRef(environmentId, threadId))) }
            } else {
                null
            },
        )

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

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
                                    "Send a message, mention a bot with @, or run a /slash command to start streaming output."
                                } else {
                                    "Connect a GOAT 2 host or enter interactive preview mode to open a live thread session."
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
                            environmentId = environmentId,
                            hostCalls = coreClient,
                            draftQuestionAttachments = state.draftQuestionAttachments,
                            onQuestionAttachmentsAdded = viewModel::addQuestionAttachments,
                            onRemoveQuestionAttachment = viewModel::removeQuestionAttachment,
                            onStopThread = if (state.isStreaming) viewModel::stopRun else null,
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

            // RN ThreadRouteScreen.tsx:1220-1224 GitActionProgressOverlay: git actions report here after their sheet closes.
            if (environmentId.isNotBlank()) {
                GitActionProgressOverlay(
                    ref = GoatThreadRef(environmentId, threadId),
                    prCalls = coreClient,
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                )
            }
            Wave11FFeedOverlays(wave11f, state.items, listState) // Hook for Wave 11F (N5-201): browser cards, find bar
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
        )
    }
    Wave11FBoardSheetHost(wave11f) // Hook for Wave 11F (N5-201): RN MobileBoardHost.tsx
}

@Composable
private fun ThreadDetailHeader(
    title: String,
    subtitle: String,
    isStreaming: Boolean,
    onNavigateBack: (() -> Unit)?,
    trailing: @Composable () -> Unit = {}, // Hook for Wave 11F (N5-201)
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(GoatTokens.HeaderRowHeight)
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (onNavigateBack != null) {
            IconButton(
                onClick = onNavigateBack,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = stringResource(R.string.action_back),
                    tint = colors.foreground,
                )
            }
        }

        Column(
            modifier = Modifier
                .weight(1f)
                .padding(horizontal = 8.dp),
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = if (isStreaming) "$subtitle · Streaming" else subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = if (isStreaming) colors.statusOnline else colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        trailing() // Hook for Wave 11F (N5-201)
    }
}

@Composable
private fun ThreadDevSurfaceToolbarStrip(
    onOpenDiff: () -> Unit,
    onOpenFiles: () -> Unit,
    onOpenTerminal: () -> Unit,
    onOpenPullRequests: (() -> Unit)?,
    onOpenGitControls: (() -> Unit)?,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        DevToolPillButton("Diff", Icons.Rounded.Code, onOpenDiff)
        DevToolPillButton("Files", Icons.Rounded.Folder, onOpenFiles)
        DevToolPillButton("Terminal", Icons.Rounded.Terminal, onOpenTerminal)
        if (onOpenGitControls != null) {
            DevToolPillButton("Git", Icons.Rounded.AccountTree, onOpenGitControls, contentDescription = "Open git controls")
        }
        if (onOpenPullRequests != null) DevToolPillButton("PRs", Icons.Rounded.CallMerge, onOpenPullRequests)
    }
}

@Composable
private fun DevToolPillButton(
    label: String,
    icon: ImageVector,
    onClick: () -> Unit,
    contentDescription: String = "Open $label",
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(20.dp),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.height(GoatTokens.MinTouchTarget),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(icon, contentDescription = contentDescription, tint = colors.foreground, modifier = Modifier.size(16.dp))
            Text(label, style = MaterialTheme.typography.labelLarge, color = colors.foreground)
        }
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
