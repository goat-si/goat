package si.goat.mobile.ui.features.thread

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
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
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
import si.goat.mobile.core.DiffScope
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.diffviewer.DiffViewerScreen
import si.goat.mobile.features.filesbrowser.FilesBrowserScreen
import si.goat.mobile.features.pullrequests.PullRequestsScreen
import si.goat.mobile.features.terminal.TerminalScreen
import si.goat.mobile.ui.components.GoatCircleIconButton
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

enum class ThreadDevSurfaceSheet {
    DIFF,
    FILES,
    TERMINAL,
    PULL_REQUESTS,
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
    /** Opens another thread (links, fork, child agents); null hides those entries until the route is registered. */
    onOpenThread: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val uiScope = rememberCoroutineScope()
    val vmScope = remember(coreClient, threadId) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    val viewModel = remember(coreClient, threadId, vmScope, draftStore) {
        ThreadViewModel(
            threadId = threadId,
            coreClient = coreClient,
            scope = vmScope,
            draftStore = draftStore,
        )
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val feedController = remember(coreClient, threadId, vmScope) { ThreadFeedController(threadId, coreClient, vmScope) }
    val feed by feedController.uiState.collectAsStateWithLifecycle()
    val clipboard = LocalClipboardManager.current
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
        ThreadDevSurfaceSheet.PULL_REQUESTS -> {
            PullRequestsScreen(
                coreClient = coreClient,
                onNavigateBack = { activeDevSheet = null },
                onJumpToDiff = {
                    pendingDiffScope = DiffScope.BRANCH_BASE
                    activeDevSheet = ThreadDevSurfaceSheet.DIFF
                },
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

    if (state.showAttachPickerSheet) {
        ComposerAttachPickerSheet(
            isPreviewDemoActive = isPreviewDemoActive,
            onAddAttachment = viewModel::addAttachment,
            onDismiss = viewModel::dismissAttachPicker,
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
        )

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        ThreadDevSurfaceToolbarStrip(
            onOpenDiff = {
                pendingDiffScope = DiffScope.WORKING_TREE
                activeDevSheet = ThreadDevSurfaceSheet.DIFF
            },
            onOpenFiles = { activeDevSheet = ThreadDevSurfaceSheet.FILES },
            onOpenTerminal = { activeDevSheet = ThreadDevSurfaceSheet.TERMINAL },
            onOpenPullRequests = { activeDevSheet = ThreadDevSurfaceSheet.PULL_REQUESTS },
        )

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            ThreadFeedList(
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
                    onFork = onOpenThread?.let { open -> { messageId -> feedController.fork(messageId, open) } },
                    onOpenThread = onOpenThread,
                ),
            )

            if (showJumpToBottom) {
                JumpToBottomPill(
                    onClick = {
                        viewModel.markScrolledToBottom()
                        uiScope.launch { listState.animateScrollToItem(0) }
                    },
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(16.dp),
                )
            }
        }

        ThreadPendingRequestSlot(
            feed = feed,
            controller = feedController,
            onStop = viewModel::stopRun,
        )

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

        if (feed.question == null) {
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

            ThreadComposerBar(
                state = state,
                onDraftChange = viewModel::updateDraftText,
                onSend = viewModel::sendMessage,
                onStop = viewModel::stopRun,
                onOpenModelPicker = viewModel::openModelPicker,
                onOpenAttachPicker = viewModel::openAttachPicker,
                onRemoveAttachment = viewModel::removeAttachment,
            )
        }
    }
}

@Composable
private fun ThreadDetailHeader(
    title: String,
    subtitle: String,
    isStreaming: Boolean,
    onNavigateBack: (() -> Unit)?,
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
    }
}

@Composable
private fun ThreadDevSurfaceToolbarStrip(
    onOpenDiff: () -> Unit,
    onOpenFiles: () -> Unit,
    onOpenTerminal: () -> Unit,
    onOpenPullRequests: () -> Unit,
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
        DevToolPillButton("PRs", Icons.Rounded.CallMerge, onOpenPullRequests)
    }
}

@Composable
private fun DevToolPillButton(
    label: String,
    icon: ImageVector,
    onClick: () -> Unit,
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
            Icon(icon, contentDescription = "Open $label", tint = colors.foreground, modifier = Modifier.size(16.dp))
            Text(label, style = MaterialTheme.typography.labelLarge, color = colors.foreground)
        }
    }
}

@Composable
private fun JumpToBottomPill(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    // Scroll to end (RN floating-working-control.tsx; the floating control itself is lane 12G's and replaces this).
    GoatCircleIconButton(onClick = onClick, contentDescription = "Scroll to end", modifier = modifier, circleSize = 40.dp) {
        Icon(Icons.Rounded.KeyboardArrowDown, contentDescription = null, modifier = Modifier.size(20.dp))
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
