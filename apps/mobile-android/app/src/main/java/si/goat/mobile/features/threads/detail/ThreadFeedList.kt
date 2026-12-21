package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.liveview.overlay.Wave11FBoardBinding
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.media.TurnArtifactTarget
import si.goat.mobile.features.richcontent.rememberTurnArtifacts
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.devtools.mcpapp.ThreadMcpAppInline
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import si.goat.mobile.features.adaptive.goatChatColumn
import si.goat.mobile.designsystem.components.GoatEmptyState
import si.goat.mobile.designsystem.components.GoatErrorState
import si.goat.mobile.designsystem.components.GoatLoadingSkeleton
import si.goat.mobile.designsystem.components.rememberGoatHaptics
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.GoatTheme

/** Everything the feed can do; null actions are hidden (lane rule: unregistered destinations stay hidden). */
@Immutable
data class ThreadFeedActions(
    val onToggleRunFold: (runId: String) -> Unit,
    val onToggleWorkGroup: (groupId: String) -> Unit,
    val onToggleWorkRow: (rowId: String, standInGroupId: String?) -> Unit,
    val onCopy: (String) -> Unit,
    val onRetryLoad: (() -> Unit)?,
    val onRetryPending: (outboxId: String) -> Unit,
    val onCancelPending: (outboxId: String) -> Unit,
    val onEditPending: (outboxId: String) -> Unit,
    val onPromoteToSteer: ((outboxId: String) -> Unit)? = null,
    val onMoveQueuedUp: ((outboxId: String) -> Unit)? = null,
    val onFork: ((messageId: String) -> Unit)?,
    val onOpenThread: ((threadId: String) -> Unit)?,
    val onOpenBoard: (() -> Unit)? = null,
    val onOpenAutomation: ((scheduledTaskId: String) -> Unit)? = null,
    val onApprovePlan: (suspend (itemId: String) -> CoreActionResult)? = null,
    val onRevisePlan: (suspend (itemId: String, feedback: String) -> CoreActionResult)? = null,
    val onSavePlanToWorkspace: (suspend (relativePath: String, markdown: String) -> CoreActionResult)? = null,
    val onRevertCheckpoint: ((runId: String, turnIndex: Int) -> Unit)? = null,
    val checkpointTurnByRunId: Map<String, Int> = emptyMap(),
    val canOperateThread: Boolean = true,
    val workspaceRoot: String? = null,
    val boardFlow: StateFlow<Wave11FBoardBinding?>? = null,
    val workspaceFlow: StateFlow<WorkspaceSnapshot>? = null,
    val metadataFlow: StateFlow<Map<String, ThreadListItemMetadata>>? = null,
    val currentEnvironmentId: String? = null,
    val resolveDeliverySource: ((threadId: String?, machine: String?) -> ThreadDeliverySourceResolution?)? = null,
    val onRetryFileChangeDiff: ((rowId: String) -> Unit)? = null,
)

/** Optional test observer invoked on each [ThreadFeedList] composition; always null in production. */
internal var onThreadFeedListComposeForTests: ((ThreadFeedActions) -> Unit)? = null

/**
 * The thread feed (RN `ThreadFeed.tsx`): placeholders for unavailable and first-load states (`:718-754`), otherwise a
 * bottom-anchored list keyed by the presenter's stable row keys. A stationary tap on the feed drops the keyboard
 * (`ThreadDetailScreen.tsx:1393`); streamed text reaches only the streaming reply's leaf.
 */
@Composable
internal fun ThreadFeedList(
    rows: List<ThreadFeedRow>,
    presentation: ThreadContentPresentation,
    listState: LazyListState,
    streamingState: State<String>,
    actions: ThreadFeedActions,
    hasFloatingChips: Boolean,
    modifier: Modifier = Modifier,
) {
    onThreadFeedListComposeForTests?.invoke(actions)
    val focusManager = LocalFocusManager.current
    val tapToDismiss = remember(focusManager) {
        Modifier.pointerInput(focusManager) { detectTapGestures(onTap = { focusManager.clearFocus() }) }
    }
    if (presentation is ThreadContentPresentation.Unavailable) {
        val retry = actions.onRetryLoad?.takeIf { canRetryThreadContentPresentation(presentation) }
        ThreadFeedPlaceholder(
            presentation.title, presentation.detail, loading = false, onRetry = retry,
            modifier = modifier.then(tapToDismiss),
        )
        return
    }
    if (presentation is ThreadContentPresentation.Loading && rows.isEmpty()) {
        ThreadFeedPlaceholder(
            "Syncing conversation…",
            "Loading recent messages from the host.",
            loading = true,
            onRetry = null,
            modifier = modifier.then(tapToDismiss),
        )
        return
    }
    var readerText by remember { mutableStateOf<String?>(null) }
    var copiedKey by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(copiedKey) {
        if (copiedKey != null) {
            delay(1_200)
            copiedKey = null
        }
    }
    val haptics = rememberGoatHaptics()
    val copy: (String, String) -> Unit = remember(actions, haptics) {
        { key, text ->
            actions.onCopy(text)
            haptics.selection()
            copiedKey = key
        }
    }
    val onToggleHaptic: () -> Unit = remember(haptics) { { haptics.selection() } }
    val onReadCallback: (String) -> Unit = remember { { text: String -> readerText = text } }
    val terminalIds = remember(rows) {
        rows.filterIsInstance<ThreadFeedRow.Message>().filter { it.showsAssistantMeta }.map { it.message.item.id }
    }
    val artifacts = rememberTurnArtifacts(terminalIds)
    val keyedReversed = remember(rows) { deduplicateStableFeedRowKeys(rows.asReversed()) }
    val firstServerQueuedId = remember(rows) {
        rows.asSequence()
            .filterIsInstance<ThreadFeedRow.PendingMessage>()
            .map { it.item.id }
            .firstOrNull(ThreadControlCoordinator::isServerQueuedInputId)
    }
    LazyColumn(
        state = listState,
        reverseLayout = true,
        contentPadding = PaddingValues(
            start = 16.dp, end = 16.dp, top = 12.dp, bottom = threadFeedBottomPadding(hasFloatingChips).dp,
        ),
        verticalArrangement = Arrangement.spacedBy(2.dp),
        modifier = modifier.goatChatColumn().fillMaxSize().then(tapToDismiss),
    ) {
        items(items = keyedReversed, key = { it.first }, contentType = { stableFeedRowContentType(it.second) }) { (_, row) ->
            ThreadFeedRowView(
                row = row,
                artifacts = if (row is ThreadFeedRow.Message) artifacts[row.message.item.id].orEmpty() else emptyList(),
                streamingState = streamingState,
                copied = copiedKey == row.key,
                firstServerQueuedId = firstServerQueuedId,
                actions = actions,
                onToggle = onToggleHaptic,
                onCopy = copy,
                onRead = onReadCallback,
            )
        }
    }
    readerText?.let { text -> ThreadAssistantReader(text, onClose = { readerText = null }) }
}

@Composable
private fun ThreadFeedRowView(
    row: ThreadFeedRow,
    artifacts: List<TurnArtifactTarget>,
    streamingState: State<String>,
    copied: Boolean,
    firstServerQueuedId: String?,
    actions: ThreadFeedActions,
    onToggle: () -> Unit,
    onCopy: (String, String) -> Unit,
    onRead: (String) -> Unit,
) {
    val plainUserRow = remember(row, firstServerQueuedId, actions) {
        resolvePlainUserRowInput(row, firstServerQueuedId, actions)
    }
    if (plainUserRow != null) {
        ThreadUserMessageRow(
            item = plainUserRow.item,
            footer = plainUserRow.footer,
            onCopy = { onCopy(row.key, it) },
            onOpenThreadLink = actions.onOpenThread,
        )
        return
    }
    when (row) {
        is ThreadFeedRow.McpApp -> {
            val scope = LocalRichContentScope.current ?: return
            val threadId = scope.threadId ?: return
            ThreadMcpAppInline(scope.environmentId, threadId, threadId, row.itemId, row.revision, scope.host)
        }
        is ThreadFeedRow.HtmlRender -> {
            ThreadHtmlRenderRetainedCard(row = row)
        }
        is ThreadFeedRow.Message -> {
            val item = row.message.item
            val uriHandler = LocalUriHandler.current
            val remoteReports = if (item.kind == ThreadMessageKind.SYSTEM || item.kind == ThreadMessageKind.USER) {
                remember(item.id, item.body) { ThreadRemoteReportsParser.parse(item.body) }
            } else null
            val prWatch = if (remoteReports == null && item.kind == ThreadMessageKind.SYSTEM) {
                remember(item.id, item.body) { ThreadPrWatchParser.parse(item.body) }
            } else null
            val boardWake = if (remoteReports == null && prWatch == null && item.kind == ThreadMessageKind.SYSTEM) {
                remember(item.id, item.body) { ThreadBoardWakeParser.parse(item.body) }
            } else null
            val deliveryNotice = if (remoteReports == null && prWatch == null && boardWake == null && item.kind == ThreadMessageKind.SYSTEM) {
                remember(
                    item.id,
                    item.body,
                    item.isInternalDelivery,
                    item.deliverySenderLabel,
                    item.deliverySenderThreadId,
                ) { ThreadInternalDeliveryClassifier.classify(item) }
            } else null
            when {
                remoteReports != null -> ThreadRemoteReportsCard(
                    parsed = remoteReports,
                    onCopy = { onCopy(row.key, it) },
                    onOpenThreadLink = actions.onOpenThread,
                    workspaceFlow = actions.workspaceFlow,
                    currentEnvironmentId = actions.currentEnvironmentId,
                    resolveSource = actions.resolveDeliverySource,
                    attachments = item.attachments,
                )
                prWatch != null -> ThreadPrWatchEventRow(
                    id = item.id,
                    wake = prWatch,
                    timestampLabel = item.timestampLabel,
                    onCopy = { onCopy(row.key, it) },
                    onOpenUrl = { url ->
                        if (SAFE_EXTERNAL_URL_REGEX.matches(url)) {
                            runCatching { uriHandler.openUri(url) }
                        }
                    },
                    onOpenThreadLink = actions.onOpenThread,
                    attachments = item.attachments,
                )
                boardWake != null -> ThreadBoardWakeEventRow(
                    id = item.id,
                    wake = boardWake,
                    timestampLabel = item.timestampLabel,
                    onCopy = { onCopy(row.key, it) },
                    onOpenThreadLink = actions.onOpenThread,
                    onOpenBoard = actions.onOpenBoard,
                    boardFlow = actions.boardFlow,
                    attachments = item.attachments,
                )
                deliveryNotice != null -> ThreadInternalDeliveryCard(
                    id = item.id,
                    presentation = deliveryNotice,
                    timestampLabel = item.timestampLabel,
                    attachments = item.attachments,
                    onCopy = { onCopy(row.key, it) },
                    onOpenThreadLink = actions.onOpenThread,
                    workspaceFlow = actions.workspaceFlow,
                    currentEnvironmentId = actions.currentEnvironmentId,
                    resolveSource = actions.resolveDeliverySource,
                )
                item.kind == ThreadMessageKind.SYSTEM &&
                    (item.authorLabel == SECRET_REQUEST_AUTHOR_LABEL || item.authorLabel == HANDOFF_REQUEST_AUTHOR_LABEL) -> {
                    // Pending secret and handoff requests render in `ThreadPendingRequestSlot`.
                    Text(
                        text = "${item.authorLabel} · ${item.deliverySenderLabel?.ifBlank { item.body } ?: item.body}",
                        style = PendingNoteStyle,
                        color = GoatTheme.colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp),
                    )
                }
                isAutomationFeedItem(item) -> ThreadAutomationMessageRow(
                    item = item,
                    scheduledTaskId = resolveAutomationScheduledTaskId(item),
                    taskTitle = item.deliverySenderLabel,
                    onCopy = { onCopy(row.key, it) },
                    onOpenAutomation = actions.onOpenAutomation,
                    onOpenThreadLink = actions.onOpenThread,
                )
                item.kind == ThreadMessageKind.USER -> ThreadUserMessageRow(
                    item = item,
                    footer = ThreadUserMessageFooter(
                        intentBadge = steerIntentBadge(row.message.intent, row.message.isUnread),
                        pending = false,
                    ),
                    onCopy = { onCopy(row.key, it) },
                    onOpenThreadLink = actions.onOpenThread,
                )
                isProposedPlanFeedItem(item) -> ThreadProposedPlanCard(
                    markdown = item.body,
                    canOperateThread = actions.canOperateThread,
                    workspaceRoot = actions.workspaceRoot,
                    isStreaming = item.isStreaming,
                    planKey = item.id,
                    onApprove = {
                        actions.onApprovePlan?.invoke(item.id)
                            ?: CoreActionResult.Unavailable("Approving plans requires a connected host.")
                    },
                    onRevise = { feedback ->
                        actions.onRevisePlan?.invoke(item.id, feedback)
                            ?: CoreActionResult.Unavailable("Revising plans requires a connected host.")
                    },
                    onSaveToWorkspace = { path ->
                        actions.onSavePlanToWorkspace?.invoke(path, item.body)
                            ?: CoreActionResult.Unavailable("Saving plans requires a connected host.")
                    },
                    onCopy = { onCopy(row.key, it) },
                    onOpenThreadLink = actions.onOpenThread,
                )
                else -> {
                    val footer = if (row.showsAssistantMeta) {
                        val sanitizedResponse = remember(row.responseText) {
                            ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(row.responseText)
                        }
                        ThreadAssistantFooter(
                            onCopy = { onCopy(row.key, sanitizedResponse) },
                            onFork = actions.onFork?.let { fork -> { fork(item.id) } },
                            onRead = if (row.canRead) ({ onRead(sanitizedResponse) }) else null,
                        )
                    } else {
                        null
                    }
                    val mergedArtifacts = remember(item.artifacts, artifacts) {
                        when {
                            item.artifacts.isEmpty() -> artifacts
                            artifacts.isEmpty() -> item.artifacts
                            else -> (item.artifacts + artifacts).distinctBy { it.artifactId }
                        }
                    }
                    ThreadAssistantMessageRow(
                        item = item,
                        streamingState = if (item.isStreaming) streamingState else null,
                        footer = footer,
                        artifacts = mergedArtifacts,
                    )
                }
            }
        }
        is ThreadFeedRow.PendingMessage -> {
            val isServerQueued = ThreadControlCoordinator.isServerQueuedInputId(row.item.id)
            ThreadUserMessageRow(
                item = si.goat.mobile.features.threads.ThreadFeedItem(
                    id = row.item.id,
                    kind = ThreadMessageKind.USER,
                    authorLabel = "",
                    body = row.item.text,
                    timestampLabel = row.item.createdRelativeLabel,
                    attachments = row.item.attachments,
                ),
                footer = ThreadUserMessageFooter(
                    intentBadge = steerIntentBadge(row.item.intent, true),
                    pending = true,
                    waitReason = row.waitReason,
                    onRetry = if (row.canRetry) ({ actions.onRetryPending(row.item.id) }) else null,
                    onEditPending = if (row.canEdit) ({ actions.onEditPending(row.item.id) }) else null,
                    onPromoteToSteer = if (isServerQueued && row.canEdit && !row.item.intent.isSteer) {
                        actions.onPromoteToSteer?.let { promote -> { promote(row.item.id) } }
                    } else {
                        null
                    },
                    onMoveQueuedUp = if (isServerQueued && row.canEdit && firstServerQueuedId != null && row.item.id != firstServerQueuedId) {
                        actions.onMoveQueuedUp?.let { moveUp -> { moveUp(row.item.id) } }
                    } else {
                        null
                    },
                ),
                onCopy = { onCopy(row.key, it) },
                onOpenThreadLink = actions.onOpenThread,
            )
        }
        is ThreadFeedRow.RunFold -> {
            val verifiedTurn = actions.checkpointTurnByRunId[row.fold.runId]
            ThreadRunFoldRow(
                label = row.fold.label,
                expanded = row.expanded,
                lineCounts = row.checkpoint?.let { si.goat.mobile.features.threads.ThreadFeedLineCounts(it.additions, it.deletions) },
                onToggle = { actions.onToggleRunFold(row.fold.runId) },
                onRevert = if (row.checkpoint != null && verifiedTurn != null && actions.onRevertCheckpoint != null) {
                    { actions.onRevertCheckpoint.invoke(row.fold.runId, verifiedTurn) }
                } else null,
            )
        }
        is ThreadFeedRow.Working -> ThreadWorkingRow(row.startedAt)
        is ThreadFeedRow.Thinking -> ThreadThinkingRow(row.label)
        is ThreadFeedRow.WorkGroup -> ThreadWorkGroupHeader(
            glyph = row.glyph,
            summary = row.summary,
            lineCounts = row.lineCounts,
            expanded = row.expanded,
            live = row.live,
            hasFailure = row.hasFailure,
            thought = row.thoughtPreview?.takeIf { row.live && !row.expanded },
            hiddenCount = row.activities.size,
            onToggle = {
                onToggle()
                actions.onToggleWorkGroup(row.groupId)
            },
        )
        is ThreadFeedRow.WorkRow -> {
            val child = row.opensChildThreadId
            val open = actions.onOpenThread
            ThreadWorkActivityRow(
                activity = row.activity,
                glyph = threadWorkGlyph(listOf(row.activity)),
                expanded = row.expanded,
                live = row.live,
                copied = copied,
                onTap = when {
                    child != null && open != null -> ({ open(child) })
                    row.canExpand -> ({
                        onToggle()
                        actions.onToggleWorkRow(row.activity.id, row.standInGroupId)
                    })
                    else -> null
                },
                onLongPress = { onCopy(row.key, row.activity.copyText) },
                inlineDiffState = row.inlineDiffState,
                onCopyDiff = { diffText -> onCopy(row.key, diffText) },
                onRetryInlineDiff = actions.onRetryFileChangeDiff?.let { retry -> { retry(row.activity.id) } },
            )
        }
        is ThreadFeedRow.ErrorRow -> ThreadWorkErrorRow(
            title = row.message,
            message = null,
            timeLabel = null,
            usageLimit = row.usageLimit,
            copied = copied,
            onLongPress = { onCopy(row.key, row.message) },
        )
        is ThreadFeedRow.Subagents -> {
            ThreadSubagentGroup(
                subagents = row.subagents,
                statusSummary = subagentStatusSummary(row.statusCounts),
                expanded = row.expanded,
                onToggle = {
                    onToggle()
                    actions.onToggleWorkGroup(row.key)
                },
                onOpenChild = actions.onOpenThread,
            )
        }
        is ThreadFeedRow.TurnThreadCards -> {
            TurnThreadCardsView(
                runId = row.runId,
                targets = row.targets,
                workspaceFlow = actions.workspaceFlow,
                metadataFlow = actions.metadataFlow,
                currentEnvironmentId = actions.currentEnvironmentId,
                onOpenThread = actions.onOpenThread,
            )
        }
    }
}

/** "2 working · 1 done" (RN `packages/client-runtime/src/state/subagentDisplay.ts:27-42`). */
internal fun subagentStatusSummary(counts: Map<ThreadFeedSubagentStatus, Int>): String {
    val working = counts.filterKeys { it.isActive }.values.sum()
    val done = counts[ThreadFeedSubagentStatus.COMPLETED] ?: 0
    val failed = counts[ThreadFeedSubagentStatus.FAILED] ?: 0
    val stopped = (counts[ThreadFeedSubagentStatus.STOPPED] ?: 0) + (counts[ThreadFeedSubagentStatus.IDLE] ?: 0)
    return listOfNotNull(
        working.takeIf { it > 0 }?.let { "$it working" },
        done.takeIf { it > 0 }?.let { "$it done" },
        failed.takeIf { it > 0 }?.let { "$it failed" },
        stopped.takeIf { it > 0 }?.let { "$it stopped" },
    ).joinToString(" · ")
}

/**
 * RN `ThreadFeedPlaceholder` (`ThreadFeed.tsx:718-754`) on lane A4's shared states (look rows 19-20): the first
 * load is a skeleton under RN's two lines, an unavailable thread its title and detail with Retry where RN offers it.
 */
@Composable
private fun ThreadFeedPlaceholder(
    title: String,
    detail: String,
    loading: Boolean,
    onRetry: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    when {
        loading -> Column(modifier.fillMaxSize().padding(top = 24.dp)) {
            Text(
                detail,
                style = GoatType.Caption.copy(textAlign = TextAlign.Center),
                color = colors.foregroundMuted,
                modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp),
            )
            GoatLoadingSkeleton(label = title)
        }
        onRetry != null -> Box(modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            GoatErrorState(title = title, message = detail, onRetry = onRetry)
        }
        else -> Box(modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            GoatEmptyState(icon = Icons.Outlined.ChatBubbleOutline, title = title, subtitle = detail)
        }
    }
}

/** RN floating-working-control.tsx:39-43,71-72. The overlay consumes 44 + 8 - 6 + 8 dp. */
internal fun threadFeedBottomPadding(hasFloatingChips: Boolean): Int = 12 + if (hasFloatingChips) 54 else 0

/**
 * Guarantees strictly unique `LazyColumn` item keys across multi-page history loads so Compose
 * never throws `IllegalArgumentException: Key "..." was already used` while scrolling up.
 */
internal fun deduplicateFeedRowKeys(rows: List<ThreadFeedRow>): List<Pair<String, ThreadFeedRow>> {
    if (rows.isEmpty()) return emptyList()
    val seen = HashMap<String, Int>(rows.size)
    return rows.map { row ->
        val base = row.key
        val count = seen[base] ?: 0
        seen[base] = count + 1
        val uniqueKey = if (count == 0) base else "$base#$count"
        uniqueKey to row
    }
}
