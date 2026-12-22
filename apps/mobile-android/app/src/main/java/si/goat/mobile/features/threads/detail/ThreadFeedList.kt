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
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.Beta18NoReplySuppression
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.features.liveview.overlay.Wave11FBoardBinding
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient
import si.goat.mobile.core.media.TurnArtifactTarget
import si.goat.mobile.features.richcontent.rememberTurnArtifacts
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.devtools.mcpapp.ThreadMcpAppInline
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.rounded.CloudOff
import androidx.compose.material.icons.rounded.WarningAmber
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
    val onMoveQueuedDown: ((outboxId: String) -> Unit)? = null,
    /** Forks at the end of a run: the host looks the id up among run ids, so a feed item id is refused. */
    val onFork: ((runId: String) -> Unit)?,
    val onOpenThread: ((threadId: String) -> Unit)?,
    val onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Unit)? = null,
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
    val onRetryTurnItemDetail: ((rowId: String) -> Unit)? = null,
    val onQuoteReply: ((text: String) -> Unit)? = null,
    val onEditAndResend: ((targetRunId: String, newText: String) -> Unit)? = null,
    val onSwitchBranch: ((targetRunId: String) -> Unit)? = null,
    val onPreCompactFork: (() -> Unit)? = null,
    val siblingBranches: List<ThreadSiblingBranchOption> = emptyList(),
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
            title = presentation.title,
            detail = presentation.detail,
            loading = false,
            onRetry = retry,
            isOffline = ThreadSheetActionHelper.isOfflineUncachedPresentation(presentation),
            modifier = modifier.then(tapToDismiss),
        )
        return
    }
    if (presentation is ThreadContentPresentation.Loading && rows.isEmpty()) {
        ThreadFeedPlaceholder(
            title = ThreadSheetActionHelper.syncingConversationTitle(),
            detail = ThreadSheetActionHelper.syncingConversationDetail(),
            loading = true,
            onRetry = null,
            modifier = modifier.then(tapToDismiss),
        )
        return
    }
    var readerText by remember { mutableStateOf<String?>(null) }
    var activeActionTarget by remember { mutableStateOf<ThreadMessageActionTarget?>(null) }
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
    val navigator = LocalGoatNavigator.current
    val richScope = LocalRichContentScope.current
    val hasRichScopeThreadId = !richScope?.threadId.isNullOrBlank()
    val visibleRows = remember(rows, hasRichScopeThreadId) {
        filterVisibleFeedRows(rows, hasRichScopeThreadId = hasRichScopeThreadId)
    }
    val terminalIds = remember(visibleRows) {
        visibleRows.filterIsInstance<ThreadFeedRow.Message>().filter { it.showsAssistantMeta }.map { it.message.item.id }
    }
    val artifacts = rememberTurnArtifacts(terminalIds)
    val keyedReversed = remember(visibleRows) { deduplicateStableFeedRowKeys(visibleRows.asReversed()) }
    FeedScrollAnchorGuard(
        listState = listState,
        rowCount = keyedReversed.size,
        bottomRowKey = keyedReversed.firstOrNull()?.first,
    )
    val serverQueuedIds = remember(visibleRows) {
        visibleRows.asSequence()
            .filterIsInstance<ThreadFeedRow.PendingMessage>()
            .map { it.item.id }
            .filter(ThreadControlCoordinator::isServerQueuedInputId)
            .toList()
    }
    val firstServerQueuedId = serverQueuedIds.firstOrNull()
    val lastServerQueuedId = serverQueuedIds.lastOrNull()
    val foldRunIds = remember(visibleRows) {
        visibleRows.asSequence().filterIsInstance<ThreadFeedRow.RunFold>().map { it.fold.runId }.toSet()
    }
    val coroutineScope = rememberCoroutineScope()
    val effectiveOnOpenTurnDiff: ((ThreadFeedCheckpoint) -> Unit)? = remember(actions.onOpenTurnDiff, actions.currentEnvironmentId, richScope, navigator) {
        actions.onOpenTurnDiff ?: run {
            val envId = richScope?.environmentId?.takeIf { it.isNotBlank() } ?: actions.currentEnvironmentId?.takeIf { it.isNotBlank() }
            val tid = richScope?.threadId?.takeIf { it.isNotBlank() }
            if (envId != null && tid != null && navigator.canOpen(GoatRouteName.ThreadReview)) {
                { _ -> navigator.navigate(GoatRoute.ThreadReview(GoatThreadRef(envId, tid))) }
            } else {
                null
            }
        }
    }
    var queueFeedback by remember { mutableStateOf<String?>(null) }
    val effectiveMoveQueuedDown: ((String) -> Unit)? = remember(actions.onMoveQueuedDown, serverQueuedIds, richScope, coroutineScope) {
        actions.onMoveQueuedDown ?: run {
            val hostClient = richScope?.host as? GoatCoreClient
            val envId = richScope?.environmentId?.takeIf { it.isNotBlank() } ?: actions.currentEnvironmentId.orEmpty()
            val tid = richScope?.threadId?.takeIf { it.isNotBlank() }
            if (hostClient != null && tid != null && resolveThreadControlOperationsClient(hostClient) != null) {
                val threadKey = if (envId.isNotBlank()) HostScopedThreadId.format(envId, tid) else tid
                val coordinator = ThreadControlCoordinator(threadKey, envId, hostClient, coroutineScope, onFeedback = { msg -> queueFeedback = msg })
                val moveDown: (String) -> Unit = { inputId -> coordinator.moveQueuedInputDown(serverQueuedIds, inputId) }
                moveDown
            } else {
                null
            }
        }
    }
    val metaRev by TurnItemRichMetadataStore.revisionFlow.collectAsStateWithLifecycle()
    val lazyRev by TurnItemLazyDetailStore.revisionFlow.collectAsStateWithLifecycle()
    val deferredRev by DeferredFoldStatusStore.revisionFlow.collectAsStateWithLifecycle()
    val storeRevision = metaRev + lazyRev + deferredRev
    Column(modifier = modifier.goatChatColumn().fillMaxSize().then(tapToDismiss)) {
        ThreadSheetActionHelper.BlockerBanner(errorMessage = queueFeedback, onDismiss = { queueFeedback = null })
        LazyColumn(
            state = listState,
            reverseLayout = true,
            contentPadding = PaddingValues(
                start = 16.dp, end = 16.dp, top = 12.dp, bottom = threadFeedBottomPadding(hasFloatingChips).dp,
            ),
            verticalArrangement = Arrangement.spacedBy(2.dp),
            modifier = Modifier.weight(1f).fillMaxWidth(),
        ) {
            items(items = keyedReversed, key = { it.first }, contentType = { stableFeedRowContentType(it.second) }) { (_, row) ->
                ThreadFeedRowView(
                    row = row,
                    artifacts = if (row is ThreadFeedRow.Message) artifacts[row.message.item.id].orEmpty() else emptyList(),
                    streamingState = streamingState,
                    copied = copiedKey == row.key,
                    firstServerQueuedId = firstServerQueuedId,
                    lastServerQueuedId = lastServerQueuedId,
                    foldRunIds = foldRunIds,
                    storeRevision = storeRevision,
                    onOpenTurnDiff = effectiveOnOpenTurnDiff,
                    onMoveQueuedDown = effectiveMoveQueuedDown,
                    actions = actions,
                    onToggle = onToggleHaptic,
                    onCopy = copy,
                    onRead = onReadCallback,
                    onOpenMessageActions = { activeActionTarget = it },
                )
            }
        }
    }
    readerText?.let { text -> ThreadAssistantReader(text, onClose = { readerText = null }) }
    ThreadMessageActionSheetHost(
        target = activeActionTarget,
        actions = actions,
        onCopy = copy,
        onDismiss = { activeActionTarget = null },
    )
}

@Composable
private fun ThreadFeedRowView(
    row: ThreadFeedRow,
    artifacts: List<TurnArtifactTarget>,
    streamingState: State<String>,
    copied: Boolean,
    firstServerQueuedId: String?,
    lastServerQueuedId: String?,
    foldRunIds: Set<String>,
    storeRevision: Long,
    onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Unit)?,
    onMoveQueuedDown: ((String) -> Unit)?,
    actions: ThreadFeedActions,
    onToggle: () -> Unit,
    onCopy: (String, String) -> Unit,
    onRead: (String) -> Unit,
    onOpenMessageActions: (ThreadMessageActionTarget) -> Unit,
) {
    val plainUserRow = remember(row, firstServerQueuedId, actions) {
        resolvePlainUserRowInput(row, firstServerQueuedId, actions)
    }
    if (plainUserRow != null) {
        val runId = (row as? ThreadFeedRow.Message)?.message?.runId ?: plainUserRow.item.runId
        ThreadUserMessageRow(
            item = plainUserRow.item,
            footer = plainUserRow.footer,
            onCopy = { onCopy(row.key, it) },
            onOpenThreadLink = actions.onOpenThread,
            onOpenActions = if (!plainUserRow.footer.pending) {
                {
                    onOpenMessageActions(
                        ThreadMessageActionTarget(
                            key = row.key,
                            item = plainUserRow.item,
                            isUser = true,
                            rawMarkdown = plainUserRow.item.body,
                            runId = runId,
                        ),
                    )
                }
            } else null,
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
            if (isSessionClearedEntryId(item.id)) {
                SessionClearedDividerRow(entryId = item.id)
                return
            }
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
                        onCopyPromptLink = { link -> onCopy(row.key, link) },
                    ),
                    onCopy = { onCopy(row.key, it) },
                    onOpenThreadLink = actions.onOpenThread,
                    onOpenActions = {
                        onOpenMessageActions(
                            ThreadMessageActionTarget(
                                key = row.key,
                                item = item,
                                isUser = true,
                                rawMarkdown = item.body,
                                runId = row.message.runId ?: item.runId,
                            ),
                        )
                    },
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
                    val suppressedSettled = !item.isStreaming && item.attachments.isEmpty() && (
                        Beta18NoReplySuppression.isSuppressedSettledAssistant(item.body) ||
                            ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(item.body).isBlank()
                        )
                    if (suppressedSettled) return
                    val footer = if (row.showsAssistantMeta) {
                        val sanitizedResponse = remember(row.responseText) {
                            ThreadRemoteReportsParser.visibleAssistantReply(row.responseText, streaming = false)
                        }
                        ThreadAssistantFooter(
                            onCopy = { onCopy(row.key, sanitizedResponse) },
                            onFork = actions.onFork?.let { fork ->
                                (row.message.runId ?: item.runId)?.takeIf(String::isNotBlank)?.let { runId -> { fork(runId) } }
                            },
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
                    val turnCheckpoint = remember(row.message.checkpoint, row.message.runId, foldRunIds, storeRevision) {
                        row.message.checkpoint
                            ?: row.message.runId?.takeIf { it !in foldRunIds }?.let(TurnItemRichMetadataStore::checkpointForRun)
                    }
                    val threadTargets = remember(row.message.runId, item.runId, storeRevision) {
                        TurnItemRichMetadataStore.threadCreatedForRun(row.message.runId ?: item.runId)
                    }
                    val sanitizedForActions = remember(row.responseText, item.body) {
                        ThreadRemoteReportsParser.visibleAssistantReply(row.responseText.ifBlank { item.body }, streaming = false)
                    }
                    ThreadAssistantMessageRow(
                        item = item,
                        streamingState = if (item.isStreaming) streamingState else null,
                        footer = footer,
                        artifacts = mergedArtifacts,
                        checkpoint = turnCheckpoint,
                        onOpenTurnDiff = onOpenTurnDiff,
                        threadTargets = threadTargets,
                        currentEnvironmentId = actions.currentEnvironmentId,
                        workspaceFlow = actions.workspaceFlow,
                        onOpenThread = actions.onOpenThread,
                        onOpenActions = if (sanitizedForActions.isNotBlank()) {
                            {
                                onOpenMessageActions(
                                    ThreadMessageActionTarget(
                                        key = row.key,
                                        item = item,
                                        isUser = false,
                                        rawMarkdown = sanitizedForActions,
                                        runId = row.message.runId ?: item.runId,
                                    ),
                                )
                            }
                        } else null,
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
                    onCancelQueued = if (row.canCancel) ({ actions.onCancelPending(row.item.id) }) else null,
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
                    onMoveQueuedDown = if (isServerQueued && row.canEdit && lastServerQueuedId != null && row.item.id != lastServerQueuedId) {
                        onMoveQueuedDown?.let { moveDown -> { moveDown(row.item.id) } }
                    } else {
                        null
                    },
                    onCopyPromptLink = { link -> onCopy(row.key, link) },
                ),
                onCopy = { onCopy(row.key, it) },
                onOpenThreadLink = actions.onOpenThread,
            )
        }
        is ThreadFeedRow.RunFold -> {
            val resolvedCheckpoint = remember(row.checkpoint, row.fold.runId, storeRevision) {
                row.checkpoint ?: TurnItemRichMetadataStore.checkpointForRun(row.fold.runId)
            }
            val deferredLoading = remember(row.fold.runId, storeRevision) {
                DeferredFoldStatusStore.isLoading(row.fold.runId)
            }
            val deferredError = remember(row.fold.runId, storeRevision) {
                DeferredFoldStatusStore.errorFor(row.fold.runId)
            }
            val verifiedTurn = actions.checkpointTurnByRunId[row.fold.runId]
            ThreadRunFoldRowWithDiff(
                label = row.fold.label,
                expanded = row.expanded,
                checkpoint = resolvedCheckpoint,
                deferredLoading = deferredLoading,
                deferredError = deferredError,
                onToggle = { actions.onToggleRunFold(row.fold.runId) },
                onOpenTurnDiff = onOpenTurnDiff,
                onRevert = if (resolvedCheckpoint != null && verifiedTurn != null && actions.onRevertCheckpoint != null) {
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
            if (isMediaGenRow(row)) {
                ThreadMediaGenRow(row, storeRevision)
                return
            }
            val itemId = row.activity.resolvedTurnItemId
            if (isSessionClearedEntryId(itemId)) {
                SessionClearedDividerRow(entryId = itemId)
                return
            }
            val threadCreated = remember(itemId, storeRevision) { TurnItemRichMetadataStore.threadCreatedForItem(itemId) }
            val child = row.opensChildThreadId ?: threadCreated?.let { target ->
                resolveTurnThreadOpenId(target, actions.currentEnvironmentId, actions.workspaceFlow?.value)
            }
            val open = actions.onOpenThread
            val meta = remember(itemId, storeRevision) { TurnItemRichMetadataStore.itemDetail(itemId) }
            val lazyState = remember(itemId, storeRevision) { TurnItemLazyDetailStore.get(itemId) }
            val effectiveCanExpand = row.canExpand || (meta?.needsLazyFetch == true) || (meta?.hasRichContent == true)
            val displayActivity = if (row.activity.kind != ThreadFeedItemKind.FILE_CHANGE &&
                effectiveCanExpand && !row.activity.canExpand
            ) {
                row.activity.copy(patchOmitted = true)
            } else {
                row.activity
            }
            val onRetryLazy: () -> Unit = actions.onRetryTurnItemDetail?.let { retry ->
                { retry(row.activity.id) }
            } ?: {
                actions.onToggleWorkRow(row.activity.id, row.standInGroupId)
                actions.onToggleWorkRow(row.activity.id, row.standInGroupId)
            }
            Column(modifier = Modifier.fillMaxWidth()) {
                ThreadWorkActivityRow(
                    activity = displayActivity,
                    glyph = threadWorkGlyph(listOf(row.activity)),
                    expanded = row.expanded,
                    live = row.live,
                    copied = copied,
                    onTap = when {
                        child != null && open != null -> ({ open(child) })
                        effectiveCanExpand -> ({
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
                if (row.expanded && row.activity.kind != ThreadFeedItemKind.FILE_CHANGE) {
                    val loaded = lazyState as? TurnItemLazyDetailState.Loaded
                    val attachments = (meta?.attachments.orEmpty() + loaded?.images.orEmpty()).distinctBy { it.id }
                    val links = (meta?.outputLinks.orEmpty() + loaded?.links.orEmpty()).distinctBy { it.uri }
                    val lazyError = (lazyState as? TurnItemLazyDetailState.Error)?.message
                    WorkLogOutputLinksAndImages(
                        attachments = attachments,
                        links = links,
                        errorMessage = lazyError,
                        onRetry = onRetryLazy,
                        onOpenThread = actions.onOpenThread,
                    )
                }
            }
        }
        is ThreadFeedRow.ErrorRow -> {
            val meta = remember(row.key, storeRevision) { TurnItemRichMetadataStore.errorMeta(row.key) }
            val splitLines = remember(row.message) {
                val lines = row.message.trim().lines()
                lines.firstOrNull().orEmpty() to lines.drop(1).joinToString("\n").trim().ifEmpty { null }
            }
            val resolvedTitle = meta?.title ?: splitLines.first.ifBlank { row.message }
            val resolvedMessage = listOfNotNull(
                meta?.message ?: splitLines.second,
                meta?.errorLog,
            ).distinct().joinToString("\n").ifBlank { null }
            val resolvedTime = meta?.timeLabel
            val copyText = listOfNotNull(resolvedTitle, resolvedMessage).distinct().joinToString("\n")
            ThreadWorkErrorRow(
                title = resolvedTitle,
                message = resolvedMessage,
                timeLabel = resolvedTime,
                usageLimit = row.usageLimit,
                copied = copied,
                onLongPress = { onCopy(row.key, copyText) },
            )
        }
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
    isOffline: Boolean = false,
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
            GoatErrorState(
                title = title,
                message = detail,
                onRetry = onRetry,
                retryLabel = ThreadSheetActionHelper.retryLoadLabel(),
                icon = if (isOffline) Icons.Rounded.CloudOff else Icons.Rounded.WarningAmber,
            )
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
