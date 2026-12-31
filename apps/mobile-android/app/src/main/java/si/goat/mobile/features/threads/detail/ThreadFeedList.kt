package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.DisposableEffect
import si.goat.mobile.designsystem.components.fitsClipboard
import si.goat.mobile.designsystem.components.endCaptureOnRemoval
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.richcontent.rememberMessageLinkHandler
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.Beta18NoReplySuppression
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.core.rpc.GoatToolNames
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.core.rpc.HISTORY_GAP_STUCK
import si.goat.mobile.core.rpc.isHistoryGapId
import si.goat.mobile.core.rpc.isTooLargeLineId
import si.goat.mobile.features.liveview.overlay.Wave11FBoardBinding
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedSubagent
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
import si.goat.mobile.features.adaptive.goatChatColumn
import si.goat.mobile.designsystem.components.rememberGoatHaptics
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.GoatTheme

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
    olderHistory: ThreadOlderHistory = ThreadOlderHistory.IDLE,
    refresh: ThreadFeedRefresh? = null,
    extras: ThreadFeedExtras = ThreadFeedExtras(),
    /** The thread has messages, and the tool-call setting shows none of them. */
    hidesRows: Boolean = false,
    /** Holds the reader's place. The screen passes the one that outlives this list. */
    anchor: ThreadFeedAnchor = remember(listState) { ThreadFeedAnchor() },
) {
    onThreadFeedListComposeForTests?.invoke(actions)
    val tapToDismiss = Modifier.dismissKeyboardOnTouch()
    if (presentation is ThreadContentPresentation.Unavailable) {
        ThreadLoadFailure(
            presentation = presentation,
            onRetry = actions.onRetryLoad?.takeIf { canRetryThreadContentPresentation(presentation) },
            onCopyDetails = actions.onCopy,
            modifier = modifier.then(tapToDismiss),
        )
        return
    }
    if (presentation is ThreadContentPresentation.Loading && rows.isEmpty()) {
        ThreadOpenSkeleton(isSlow = presentation.link.state == ThreadLinkState.SLOW, modifier = modifier.then(tapToDismiss))
        return
    }
    var readerText by remember { mutableStateOf<String?>(null) }
    var openedAgent by remember { mutableStateOf<ThreadFeedSubagent?>(null) }
    // A plan on a saved page may be answered or replaced already, like a saved approval.
    val actionablePlan = remember(rows, presentation.confirmsRequests) { if (presentation.confirmsRequests) actionablePlanId(rows) else null }
    val messageMenu = remember { ThreadMessageMenuState() }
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
            if (fitsClipboard(text)) copiedKey = key
        }
    }
    val onToggleHaptic: () -> Unit = remember(haptics) { { haptics.selection() } }
    val onReadCallback: (String) -> Unit = remember { { text: String -> readerText = text } }
    val navigator = LocalGoatNavigator.current
    val richScope = LocalRichContentScope.current
    val hasRichScopeThreadId = !richScope?.threadId.isNullOrBlank()
    val visibleRows = rememberVisibleFeedRows(listState, rows, hasRichScopeThreadId)
    val terminalIds = remember(visibleRows) {
        visibleRows.filterIsInstance<ThreadFeedRow.Message>().filter { it.showsAssistantMeta }.map { it.message.item.id }
    }
    val artifacts = rememberTurnArtifacts(terminalIds)
    val keyedReversed = remember(visibleRows, anchor) { anchor.keyed(visibleRows.asReversed()) }
    ThreadFeedAnchorEffects(anchor, listState, remember(keyedReversed) { keyedReversed.map { it.first } })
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
                { checkpoint -> navigator.navigate(GoatRoute.ThreadReview(GoatThreadRef(envId, tid), turnRunId = checkpoint.runId)) }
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
    Column(modifier = modifier.goatChatColumn().fillMaxSize().then(tapToDismiss)) {
        ThreadSheetActionHelper.BlockerBanner(errorMessage = queueFeedback, onDismiss = { queueFeedback = null })
        ThreadFeedRefreshBox(
            isRefreshing = refresh?.isRefreshing == true,
            onRefresh = refresh?.onRefresh,
            modifier = Modifier.weight(1f).fillMaxWidth(),
        ) {
            if (keyedReversed.isEmpty() && olderHistory == ThreadOlderHistory.IDLE && rememberLiveWork(extras.controller?.liveWork).isEmpty) {
                ThreadFeedEmptyState(hidesRows)
            }
            LazyColumn(
                state = listState,
                reverseLayout = true,
                contentPadding = PaddingValues(
                    start = 16.dp, end = 16.dp, top = 12.dp, bottom = threadFeedBottomPadding(hasFloatingChips).dp,
                ),
                verticalArrangement = Arrangement.spacedBy(2.dp),
                modifier = Modifier.fillMaxSize().endCaptureOnRemoval(listState),
            ) {
                // Otherwise the newest row carries it.
                if (keyedReversed.isEmpty()) item(key = "live-work", contentType = "live-work") { ThreadLiveWorkSection(visibleRows, extras.controller) }
                items(items = keyedReversed, key = { it.first }, contentType = { stableFeedRowContentType(it.second) }) { (key, row) ->
                    val sourceThreadId = extras.sourceThreadOf(row)
                    val isNewest = key == keyedReversed.first().first
                    val growth = remember { FeedRowGrowth(anchor.heightBefore(key)) }
                    DisposableEffect(growth) { onDispose { anchor.drop(key, growth) } }
                    val place = Modifier.keepReadingPlace(listState, anchor, key, growth, canHold = isNewest || row is ThreadFeedRow.Message)
                    Column(place) { InSourceThread(sourceThreadId) { ThreadFeedRowView(
                        row = row,
                        extras = extras,
                        actionablePlan = actionablePlan,
                        onOpenAgent = { openedAgent = it },
                        artifacts = if (row is ThreadFeedRow.Message) artifacts[row.message.item.id].orEmpty() else emptyList(),
                        streamingState = streamingState,
                        copied = copiedKey == row.key,
                        firstServerQueuedId = firstServerQueuedId,
                        lastServerQueuedId = lastServerQueuedId,
                        foldRunIds = foldRunIds,
                        onOpenTurnDiff = if (sourceThreadId == null) effectiveOnOpenTurnDiff else effectiveOnOpenTurnDiff?.let {
                            val source = GoatThreadRef(richScope?.environmentId.orEmpty(), sourceThreadId)
                            val open: (ThreadFeedCheckpoint) -> Unit = { navigator.navigate(GoatRoute.ThreadReview(source, turnRunId = it.runId)) }
                            open
                        },
                        onMoveQueuedDown = effectiveMoveQueuedDown,
                        actions = actions,
                        onToggle = onToggleHaptic,
                        onCopy = copy,
                        onRead = onReadCallback,
                        messageMenu = messageMenu,
                    ) }
                        if (isNewest) ThreadLiveWorkSection(visibleRows, extras.controller)
                    }
                }
                if (extras.inherited?.isIncomplete == true) {
                    item(key = "inherited-incomplete", contentType = "inherited-incomplete") { ThreadInheritedIncompleteRow() }
                }
                if (olderHistory != ThreadOlderHistory.IDLE) {
                    item(key = "older-history", contentType = "older-history") {
                        ThreadOlderHistoryRow(olderHistory, onRetry = { actions.onLoadOlder?.invoke() })
                    }
                }
            }
        }
    }
    readerText?.let { text -> ThreadAssistantReader(text, onClose = { readerText = null }) }
    openedAgent?.let { opened ->
        // The row's own state goes on while the sheet is open.
        val current = rows.asSequence().filterIsInstance<ThreadFeedRow.Subagents>().flatMap { it.subagents }.firstOrNull { it.id == opened.id } ?: opened
        ThreadSubagentTranscriptSheet(current, extras.controller?.let { it::fetchTurnItem }, onClose = { openedAgent = null })
    }
    ThreadMessageMenuDialogs(messageMenu, actions)
}

@Composable
private fun ThreadFeedRowView(
    row: ThreadFeedRow,
    extras: ThreadFeedExtras,
    actionablePlan: String?,
    onOpenAgent: (ThreadFeedSubagent) -> Unit,
    artifacts: List<TurnArtifactTarget>,
    streamingState: State<String>,
    copied: Boolean,
    firstServerQueuedId: String?,
    lastServerQueuedId: String?,
    foldRunIds: Set<String>,
    onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Unit)?,
    onMoveQueuedDown: ((String) -> Unit)?,
    actions: ThreadFeedActions,
    onToggle: () -> Unit,
    onCopy: (String, String) -> Unit,
    onRead: (String) -> Unit,
    messageMenu: ThreadMessageMenuState,
) {
    val actionsMenu: @Composable () -> Unit = { ThreadMessageMenu(messageMenu, row.key, actions, onCopy) }
    val plainUserRow = remember(row, firstServerQueuedId, actions) {
        resolvePlainUserRowInput(row, firstServerQueuedId, actions)
    }
    if (row is ThreadFeedRow.CutOffBySteer) {
        ThreadCutOffBySteerRow()
        return
    }
    if (plainUserRow != null) {
        // A turn of another thread cannot be edited or branched from here.
        val isInherited = extras.sourceThreadOf(row) != null
        val runId = if (isInherited) null else (row as? ThreadFeedRow.Message)?.message?.runId ?: plainUserRow.item.runId
        val waitingLabel = (row as? ThreadFeedRow.PendingMessage)?.let { waitingMessageLabel(it.item) }
        ThreadUserMessageRow(
            item = plainUserRow.item,
            footer = if (waitingLabel == null) plainUserRow.footer else plainUserRow.footer.copy(pendingLabel = waitingLabel),
            onCopy = { onCopy(row.key, it) },
            onOpenThreadLink = actions.onOpenThread, onOpenQuote = actions.onOpenQuote,
            onOpenActions = if (!plainUserRow.footer.pending) {
                {
                    messageMenu.target = userMessageActionTarget(row.key, if (isInherited) plainUserRow.item.copy(runId = null) else plainUserRow.item, runId)
                }
            } else null,
            onQuote = actions.quoteSelected(plainUserRow.item).takeUnless { plainUserRow.footer.pending },
            actionsMenu = actionsMenu,
        )
        (row as? ThreadFeedRow.PendingMessage)?.let { waiting ->
            ThreadPendingMessageNotes(
                item = waiting.item, pending = actions.pendingMessages, coordinator = actions.controlCoordinator,
                onResend = actions.onRetryPending, onDiscard = actions.onCancelPending,
            )
        }
        return
    }
    when (row) {
        is ThreadFeedRow.CutOffBySteer -> Unit
        is ThreadFeedRow.McpApp -> {
            val scope = LocalRichContentScope.current ?: return
            val threadId = scope.threadId ?: return
            val fork = extras.controller?.openThreadId?.takeIf { extras.sourceThreadOf(row) != null }
            if (fork != null) ThreadInheritedMcpApp(scope.environmentId, threadId, fork, row.itemId, row.revision, scope.host)
            else ThreadMcpAppInline(scope.environmentId, threadId, threadId, row.itemId, row.revision, scope.host)
        }
        is ThreadFeedRow.HtmlRender -> {
            ThreadHtmlRenderRetainedCard(row = row)
        }
        is ThreadFeedRow.Message -> {
            val item = row.message.item
            if (isHistoryGapId(item.id)) {
                ThreadHistoryGapRow(isStuck = item.body == HISTORY_GAP_STUCK)
                return
            }
            if (isTooLargeLineId(item.id)) {
                ThreadTooLargeLineRow()
                return
            }
            if (isSessionClearedEntryId(item.id)) {
                SessionClearedDividerRow(entryId = item.id)
                return
            }
            val wake = rememberScopedStoreValue(item.id, flow = FeedRowFactsStore.revisionFlow) {
                FeedRowFactsStore.of(item.id)?.wake
            }
            if (wake != null) return ThreadWakeDividerRow(wake)
            val uriHandler = rememberMessageLinkHandler()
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
            val childResult = if (deliveryNotice != null) remember(item.id, item.body) { ThreadChildResult.parse(item.body) } else null
            when {
                remoteReports != null -> ThreadRemoteReportsCard(
                    parsed = remoteReports,
                    onCopy = { onCopy(row.key, it) },
                    onOpenThreadLink = actions.onOpenThread,
                    workspaceFlow = actions.workspaceFlow,
                    currentEnvironmentId = actions.currentEnvironmentId,
                    resolveSource = actions.resolveDeliverySource,
                    attachments = if (item.kind == ThreadMessageKind.USER) item.attachments else emptyList(),
                    feedTitles = row.sourceTitles,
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
                deliveryNotice != null -> ThreadDeliveryRow(
                    item = item,
                    notice = deliveryNotice,
                    childResult = childResult,
                    sourceTitles = row.sourceTitles,
                    actions = actions,
                    onCopy = { onCopy(row.key, it) },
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
                    onOpenThreadLink = actions.onOpenThread, onOpenQuote = actions.onOpenQuote,
                    onOpenActions = { messageMenu.target = userMessageActionTarget(row.key, item, row.message.runId ?: item.runId) },
                    onQuote = actions.quoteSelected(item),
                    actionsMenu = actionsMenu,
                )
                isProposedPlanFeedItem(item) -> ThreadProposedPlanCard(
                    markdown = item.body,
                    canOperateThread = actions.canOperateThread,
                    workspaceRoot = actions.workspaceRoot,
                    isStreaming = item.isStreaming,
                    planKey = item.id,
                    isActionable = item.id == actionablePlan,
                    decision = extras.planDecisions[item.id],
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
                            onCopy = { onCopy(row.key, InlineMarkScanner.strip(sanitizedResponse)) },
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
                    val checkpointRunId = row.message.runId?.takeIf { row.message.checkpoint == null && it !in foldRunIds }
                    val turnCheckpoint = row.message.checkpoint ?: if (checkpointRunId != null) {
                        rememberScopedStoreValue(checkpointRunId, flow = TurnItemRichMetadataStore.revisionFlow) {
                            TurnItemRichMetadataStore.checkpointForRun(checkpointRunId)
                        }
                    } else null
                    val targetsRunId = row.message.runId ?: item.runId
                    val threadTargets = if (targetsRunId.isNullOrBlank()) emptyList() else {
                        rememberScopedStoreValue(targetsRunId, row.cardThreadIds, flow = TurnItemRichMetadataStore.revisionFlow) {
                            // The cards after the reply already show these, with what was said and a title from the feed.
                            TurnItemRichMetadataStore.threadCreatedForRun(targetsRunId).filterNot { it.targetThreadId in row.cardThreadIds }
                        }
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
                                messageMenu.target = ThreadMessageActionTarget(
                                    key = row.key,
                                    item = item,
                                    isUser = false,
                                    rawMarkdown = sanitizedForActions,
                                    runId = row.message.runId ?: item.runId,
                                )
                            }
                        } else null,
                        onQuote = actions.quoteSelected(item),
                        actionsMenu = actionsMenu,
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
                    attachments = row.item.attachments, quote = row.item.quote, hostMessageId = row.item.hostMessageId,
                ),
                footer = ThreadUserMessageFooter(
                    intentBadge = steerIntentBadge(row.item.intent, true),
                    pending = true,
                    waitReason = row.waitReason,
                    onRetry = if (row.canRetry) ({ actions.onRetryPending(row.item.id) }) else null,
                    onEditPending = if (row.canEdit) ({ actions.onEditPending(row.item.id) }) else null,
                    onCancelQueued = if (row.canCancel) ({ actions.onCancelPending(row.item.id) }) else null,
                    onPromoteToSteer = if (isServerQueued && row.canEdit && row.item.canSteerNow) {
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
                ),
                onCopy = { onCopy(row.key, it) },
                onOpenThreadLink = actions.onOpenThread, onOpenQuote = actions.onOpenQuote,
            )
        }
        is ThreadFeedRow.RunFold -> {
            val resolvedCheckpoint = row.checkpoint ?: rememberScopedStoreValue(row.fold.runId, flow = TurnItemRichMetadataStore.revisionFlow) {
                TurnItemRichMetadataStore.checkpointForRun(row.fold.runId)
            }
            val (deferredLoading, deferredError) = rememberScopedStoreValue(row.fold.runId, flow = DeferredFoldStatusStore.revisionFlow) {
                DeferredFoldStatusStore.isLoading(row.fold.runId) to DeferredFoldStatusStore.errorFor(row.fold.runId)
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
            summary = if (row.live) remember(row.summary) { GoatToolNames.displayName(row.summary) ?: row.summary }.let(threadCopy()::phrase) else threadWorkSummary(row.summary, row.parts),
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
            val itemId = row.activity.resolvedTurnItemId
            if (isMediaGenRow(row)) {
                val mediaRevision = rememberScopedMediaRevision(itemId)
                ThreadMediaGenRow(row, mediaRevision)
                return
            }
            if (isSessionClearedEntryId(itemId)) {
                SessionClearedDividerRow(entryId = itemId)
                return
            }
            val facts = rememberScopedStoreValue(itemId, flow = FeedRowFactsStore.revisionFlow) { FeedRowFactsStore.of(itemId) }
            if (facts?.runEnd != null) {
                ThreadRunEndRow(facts.runEnd, row.activity.detail, copied, onLongPress = { onCopy(row.key, row.activity.copyText) })
                return
            }
            val (threadCreated, meta) = rememberScopedStoreValue(itemId, flow = TurnItemRichMetadataStore.revisionFlow) {
                TurnItemRichMetadataStore.threadCreatedForItem(itemId) to TurnItemRichMetadataStore.itemDetail(itemId)
            }
            val child = row.opensChildThreadId ?: threadCreated?.let { target ->
                resolveTurnThreadOpenId(target, actions.currentEnvironmentId, actions.workspaceFlow?.value)
            }
            val open = actions.onOpenThread
            val lazyState = rememberScopedStoreValue(itemId, flow = TurnItemLazyDetailStore.revisionFlow) { TurnItemLazyDetailStore.get(itemId) }
            val effectiveCanExpand = row.canExpand || (meta?.needsLazyFetch == true) || (meta?.hasRichContent == true) || facts?.innerCalls != null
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
            val meta = rememberScopedStoreValue(row.key, flow = TurnItemRichMetadataStore.revisionFlow) {
                TurnItemRichMetadataStore.errorMeta(row.key)
            }
            val splitLines = remember(row.message) {
                val lines = row.message.trim().lines()
                lines.firstOrNull().orEmpty() to lines.drop(1).joinToString("\n").trim().ifEmpty { null }
            }
            val facts = rememberScopedStoreValue(row.key, flow = FeedRowFactsStore.revisionFlow) {
                FeedRowFactsStore.of(row.key)
            }
            val resolvedTitle = when {
                facts?.preparation != null -> stringResource(R.string.b24f_preparation_failed)
                facts?.runEnd != null -> stringResource(R.string.b24f_run_failed)
                row.usageLimit -> threadCopy().phrase(meta?.title ?: splitLines.first.ifBlank { row.message })
                else -> meta?.title ?: splitLines.first.ifBlank { row.message }
            }
            val resolvedMessage = listOfNotNull(
                meta?.message ?: splitLines.second,
                meta?.errorLog,
            ).distinct().joinToString("\n").ifBlank { null }
            val resolvedTime = meta?.timeLabel
            val copyText = listOfNotNull(resolvedTitle, resolvedMessage).distinct().joinToString("\n")
            // One node: the list is laid out from the bottom up, so loose children would stand in reverse order.
            Column {
                ThreadWorkErrorRow(
                    title = resolvedTitle,
                    message = resolvedMessage,
                    timeLabel = resolvedTime,
                    usageLimit = row.usageLimit,
                    copied = copied,
                    onLongPress = { onCopy(row.key, copyText) },
                )
                val preparation = extras.preparation?.takeIf { facts?.preparation != null && it.itemId == facts.itemId }
                if (preparation != null) {
                    ThreadPreparationActions(
                        preparation, enabled = actions.canOperateThread, onRetry = { skip -> extras.controller?.retryPreparation(skip) },
                        modifier = Modifier.padding(start = ThreadWorkLogMetrics.DetailIndent, top = 8.dp, bottom = 8.dp),
                    )
                }
            }
        }
        is ThreadFeedRow.Subagents -> {
            ThreadSubagentsRow(
                row = row,
                controller = extras.controller,
                onToggle = {
                    onToggle()
                    actions.onToggleWorkGroup(row.key)
                },
                onOpenChild = actions.onOpenThread,
                onOpenWork = onOpenAgent,
            )
        }
        is ThreadFeedRow.TurnThreadCards -> {
            TurnThreadCardsView(
                runId = row.runId,
                targets = row.targets,
                workspaceFlow = actions.workspaceFlow,
                metadataFlow = actions.metadataFlow,
                currentEnvironmentId = actions.currentEnvironmentId,
                currentMachine = actions.currentMachine,
                onOpenThread = actions.onOpenThread,
                onOpenBot = actions.onOpenBot,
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

/** What the time says under a message this phone still holds. One that waits in the computer's own queue keeps "Pending". */
@Composable
private fun waitingMessageLabel(item: OutboxMessageItem): String? = when {
    ThreadControlCoordinator.isServerQueuedInputId(item.id) || isDeliveryUnconfirmed(item) -> null
    item.status == OutboxStatus.SENDING -> stringResource(R.string.b24o_queued_sending)
    item.status == OutboxStatus.QUEUED -> stringResource(R.string.b24o_queued_waiting)
    else -> null
}

/** RN floating-working-control.tsx:39-43,71-72. The overlay consumes 44 + 8 - 6 + 8 dp. */
internal fun threadFeedBottomPadding(hasFloatingChips: Boolean): Int = 12 + if (hasFloatingChips) 54 else 0

@Composable
private fun <T> rememberScopedStoreValue(vararg keys: Any?, flow: StateFlow<Long>, read: () -> T): T =
    androidx.compose.runtime.key(keys.toList()) {
        val initial = remember { read() }
        remember(flow) { flow.map { read() }.distinctUntilChanged() }.collectAsStateWithLifecycle(initialValue = initial).value
    }

@Composable
private fun rememberScopedMediaRevision(itemId: String): Long {
    val snap = rememberScopedStoreValue(itemId, flow = TurnItemRichMetadataStore.revisionFlow) {
        TurnItemRichMetadataStore.mediaGenForItem(itemId) to TurnItemRichMetadataStore.itemDetail(itemId)
    }
    val rev = remember(itemId) { longArrayOf(0L) }
    val prev = remember(itemId) { arrayOf<Any?>(snap) }
    if (prev[0] != snap) {
        prev[0] = snap
        rev[0] += 1L
    }
    return rev[0]
}
