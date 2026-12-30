package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSpinner
import si.goat.mobile.designsystem.components.dismissKeyboardOnChatTouch
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.quotes.quoteHighlight
import si.goat.mobile.features.threads.detail.JumpToBottomPill
import si.goat.mobile.features.threads.detail.ThreadFeedEndFollow
import si.goat.mobile.features.adaptive.goatChatColumn
import si.goat.mobile.features.threads.detail.ThreadOlderHistory
import si.goat.mobile.features.threads.detail.ThreadOlderHistoryRow
import si.goat.mobile.features.threads.detail.dismissKeyboardOnTouch
import si.goat.mobile.features.threads.find.ConversationFindMatch

private const val TRAILING_STEPS_KEY = "goat-bot-steps-trailing"
private const val STREAMING_TAIL_KEY = "streaming-tail"
private const val OLDER_FAILED_KEY = "older-history-failed"
private const val OLDER_LOADING_KEY = "loading-older-history"

/** Starts with the "streaming-" by which [GoatBotScrollAnchor] knows the reply that is being written. */
private fun streamingListKey(id: String?): String = if (id == null) STREAMING_TAIL_KEY else "$STREAMING_TAIL_KEY:$id"
private fun rowListKey(rowKey: String): String = "row:$rowKey"

private sealed interface TranscriptRenderSlot {
    val key: String

    data class RowSlot(override val key: String, val row: GoatBotChatRow) : TranscriptRenderSlot
    data class UnreadDividerSlot(val count: Int) : TranscriptRenderSlot {
        override val key: String = "goat-bot-unread-divider"
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun GoatBotTranscript(
    transcript: GoatBotTranscriptState,
    streamingFlow: StateFlow<GoatBotEntry.Bot?>,
    botName: String,
    focusedEntryId: String?,
    onLoadOlderHistory: () -> Unit,
    loadAvatarImage: (suspend (String) -> ByteArray?)?,
    onOpenArtifact: ((String, Int?) -> Unit)?,
    onAnswer: (String, Int) -> Unit,
    onAnswerFreeform: (String, String) -> Unit,
    onAnswerForm: (String, Map<String, List<String>>) -> Unit,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
    onRetryMessage: (String) -> Unit,
    onEditMessage: (String) -> Unit,
    onDiscardMessage: (String) -> Unit,
    quotes: GoatBotQuoteActions? = null,
    onCopyFeedback: ((String) -> Unit)? = null,
    onActionError: ((String) -> Unit)? = null,
    onRecordVisit: (Long) -> Unit,
    stepsOpenState: GoatBotStepsOpenState,
    conversationKey: String,
    isReadingOnScreen: Boolean = true,
    sendGeneration: Int = 0,
    isRefreshing: Boolean = false,
    onRefresh: (() -> Unit)? = null,
    focusedFindMatch: ConversationFindMatch? = null,
) {
    val colors = GoatTheme.colors
    val listState = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val rows = transcript.settledRows
    val settledEntries = remember(rows) {
        rows.mapNotNull { (it as? GoatBotChatRow.Item)?.entry }
    }
    val newestBotMillis = remember(settledEntries) {
        settledEntries.mapNotNull(::goatBotEntrySpokeAtMillis).maxOrNull()
    }

    // S1-02: Capture prior read boundary once per open and latch newestAtOpenMillis on first load
    // (never sliding forward on later live replies), plus track away intervals when covered/backgrounded.
    val readUpToAtOpen = remember(conversationKey) {
        GoatBotVisitStore.lastVisitedAtMillis(transcript.environmentId, transcript.activeThreadId)
    }
    var hasLatchedOpen by remember(conversationKey) { mutableStateOf(false) }
    var latchedNewestAtOpen by remember(conversationKey) { mutableStateOf<Long?>(null) }
    if (!hasLatchedOpen && settledEntries.isNotEmpty()) {
        hasLatchedOpen = true
        latchedNewestAtOpen = newestBotMillis
    }
    var awayIntervals by remember(conversationKey) { mutableStateOf<List<GoatBotAwayInterval>>(emptyList()) }
    var wasPaused by remember(conversationKey) { mutableStateOf(false) }
    var lastSeenMillis by remember(conversationKey) { mutableStateOf(newestBotMillis) }
    var clearedAwayCount by remember(conversationKey) { mutableStateOf<Int?>(null) }
    LaunchedEffect(conversationKey, isReadingOnScreen, newestBotMillis) {
        if (!isReadingOnScreen && !wasPaused) {
            wasPaused = true
            awayIntervals = awayIntervals + GoatBotAwayInterval(afterMillis = lastSeenMillis, upToMillis = newestBotMillis)
        } else if (!isReadingOnScreen && awayIntervals.isNotEmpty() && awayIntervals.last().upToMillis != newestBotMillis) {
            awayIntervals = awayIntervals.dropLast(1) + awayIntervals.last().copy(upToMillis = newestBotMillis)
        } else if (isReadingOnScreen && wasPaused) {
            wasPaused = false
            if (awayIntervals.isNotEmpty() && awayIntervals.last().upToMillis != newestBotMillis) {
                awayIntervals = awayIntervals.dropLast(1) + awayIntervals.last().copy(upToMillis = newestBotMillis)
            }
            lastSeenMillis = newestBotMillis
        } else if (isReadingOnScreen) {
            lastSeenMillis = newestBotMillis
        }
    }
    var unreadSettledFirstId by remember(conversationKey) { mutableStateOf<String?>(null) }
    val unreadMark = remember(settledEntries, readUpToAtOpen, latchedNewestAtOpen, awayIntervals, clearedAwayCount) {
        val activeAway = awayIntervals.drop(clearedAwayCount ?: 0)
        if (clearedAwayCount != null) {
            computeGoatBotUnreadMark(entries = settledEntries, readUpToMillis = null, newestAtOpenMillis = null, away = activeAway)
        } else {
            computeGoatBotUnreadMark(entries = settledEntries, readUpToMillis = readUpToAtOpen, newestAtOpenMillis = latchedNewestAtOpen, away = activeAway)
        }
    }

    val trailingOffset = (if (transcript.showsTaskSteps && transcript.activityPlacement.trailing != null) 1 else 0) +
        (if (transcript.hasStreaming) 1 else 0)
    val anchor = remember(listState) { GoatBotScrollAnchor(listState) }

    // S1-02: Track bot messages arriving while scrolled up (new-below pill).
    val botIds = remember(settledEntries, transcript.streamingId) {
        val base = goatBotNewBelowIds(settledEntries)
        val streamId = transcript.streamingId
        if (streamId != null && streamId !in base) base + streamId else base
    }
    var newBelow by remember(conversationKey) {
        mutableStateOf(initialGoatBotNewBelow(conversationKey, botIds))
    }
    LaunchedEffect(botIds) {
        newBelow = reduceGoatBotNewBelow(newBelow, GoatBotNewBelowAction.Messages(botIds))
    }
    // Clear unread markers & new-below pill whenever the user sends a message.
    var lastObservedSendGen by remember(conversationKey) { mutableStateOf(sendGeneration) }
    LaunchedEffect(sendGeneration) {
        if (sendGeneration > lastObservedSendGen) {
            lastObservedSendGen = sendGeneration
            clearedAwayCount = awayIntervals.size
            newBelow = reduceGoatBotNewBelow(newBelow, GoatBotNewBelowAction.CaughtUp)
            anchor.jumpToNewest()
        }
    }

    val atEnd by remember(listState) {
        derivedStateOf {
            listState.firstVisibleItemIndex == 0 && listState.firstVisibleItemScrollOffset <= GOAT_BOT_END_SLOP_PX
        }
    }
    val awayFromEndPx = with(LocalDensity.current) { ThreadFeedEndFollow.DEFAULT_THRESHOLD_DP.roundToPx() }
    val isAwayFromEnd by remember(listState, awayFromEndPx) { derivedStateOf { ThreadFeedEndFollow.shouldShowJumpToBottom(listState, awayFromEndPx) } }
    LaunchedEffect(atEnd) {
        newBelow = reduceGoatBotNewBelow(newBelow, GoatBotNewBelowAction.Scroll(atEnd))
    }

    // S1-02: Persist visit cursor strictly when visible, resumed, uncovered, and caught up.
    LaunchedEffect(conversationKey, newestBotMillis, atEnd, isReadingOnScreen) {
        val ts = newestBotMillis ?: return@LaunchedEffect
        if (isReadingOnScreen && atEnd) onRecordVisit(ts)
    }

    val keyedChronological = remember(rows, unreadMark) {
        val deduped = deduplicateBotRowKeys(rows)
        val result = ArrayList<TranscriptRenderSlot>(deduped.size + 1)
        val targetId = unreadMark?.firstId
        var inserted = false
        for ((rowKey, row) in deduped) {
            if (!inserted && targetId != null && row is GoatBotChatRow.Item && row.entry.id == targetId) {
                result.add(TranscriptRenderSlot.UnreadDividerSlot(unreadMark.count))
                inserted = true
            }
            result.add(TranscriptRenderSlot.RowSlot(rowListKey(rowKey), row))
        }
        result
    }
    val reversedSlots = remember(keyedChronological) { keyedChronological.asReversed() }
    val replySlot = remember(reversedSlots) {
        reversedSlots.indexOfFirst { slot ->
            val entry = ((slot as? TranscriptRenderSlot.RowSlot)?.row as? GoatBotChatRow.Item)?.entry as? GoatBotEntry.Bot
            entry?.tone == GoatBotBotTone.REPLY
        }
    }
    val hasTrailingSteps = transcript.showsTaskSteps && transcript.activityPlacement.trailing != null
    // In the order of the list below.
    val listKeys = remember(reversedSlots, hasTrailingSteps, transcript.streamingId, transcript.hasStreaming, transcript.olderHistoryFailed, transcript.isLoadingOlderHistory) {
        buildList(reversedSlots.size + 4) {
            if (hasTrailingSteps) add(TRAILING_STEPS_KEY)
            if (transcript.hasStreaming) add(streamingListKey(transcript.streamingId))
            reversedSlots.mapTo(this) { it.key }
            if (transcript.olderHistoryFailed) add(OLDER_FAILED_KEY)
            if (transcript.isLoadingOlderHistory) add(OLDER_LOADING_KEY)
        }
    }
    GoatBotScrollAnchorEffects(
        anchor = anchor,
        list = listState,
        keys = listKeys,
        tailKey = transcript.streamingId?.let(::streamingListKey) ?: rows.lastOrNull()?.key?.let(::rowListKey),
        streamingKey = transcript.streamingId?.let(::streamingListKey),
        replyIndex = if (replySlot < 0) -1 else replySlot + trailingOffset,
        jumpHeld = focusedEntryId != null,
    )
    val longReplies = rememberGoatBotLongReplies(conversationKey)
    longReplies.followStream(
        streaming = transcript.streamingId,
        newestReplyId = ((reversedSlots.getOrNull(replySlot) as? TranscriptRenderSlot.RowSlot)?.row as? GoatBotChatRow.Item)?.entry?.id,
        readsNewestEnd = Snapshot.withoutReadObservation { anchor.followsNewest },
    )
    val bodyState = remember(transcript, botName) { transcript.toEntryBodyState(botName) }
    val placement = if (transcript.showsTaskSteps) transcript.activityPlacement else GoatBotActivityPlacement.EMPTY

    val dividerListIndex = remember(reversedSlots, trailingOffset) {
        val idx = reversedSlots.indexOfFirst { it is TranscriptRenderSlot.UnreadDividerSlot }
        if (idx >= 0) idx + trailingOffset else -1
    }
    val dividerAboveViewport by remember(listState, dividerListIndex) {
        derivedStateOf {
            if (dividerListIndex < 0) return@derivedStateOf false
            val visible = listState.layoutInfo.visibleItemsInfo
            if (visible.isEmpty()) return@derivedStateOf false
            val maxVisible = visible.maxOf { it.index }
            dividerListIndex > maxVisible
        }
    }
    val dividerVisible by remember(listState, dividerListIndex) {
        derivedStateOf {
            if (dividerListIndex < 0) return@derivedStateOf false
            listState.layoutInfo.visibleItemsInfo.any { it.index == dividerListIndex }
        }
    }
    LaunchedEffect(dividerVisible, unreadMark?.firstId) {
        if (dividerVisible && unreadMark != null) {
            unreadSettledFirstId = unreadMark.firstId
        }
    }

    GoatBotOlderHistoryEffect(listState, transcript, onLoadOlderHistory)

    val effectiveFocusedId = focusedFindMatch?.entryId ?: focusedEntryId
    LaunchedEffect(effectiveFocusedId, focusedFindMatch?.occurrence) {
        if (effectiveFocusedId != null) {
            if (transcript.hasStreaming && transcript.streamingId == effectiveFocusedId) {
                anchor.jumpToNewest()
            } else {
                val matchIdx = reversedSlots.indexOfFirst { slot ->
                    slot is TranscriptRenderSlot.RowSlot &&
                        slot.row is GoatBotChatRow.Item &&
                        slot.row.entry.id == effectiveFocusedId
                }
                if (matchIdx >= 0) {
                    longReplies.setOpen(effectiveFocusedId, true)
                    anchor.jumpTo(matchIdx + trailingOffset)
                }
            }
        }
    }

    val wrappedAnswer: (String, Int) -> Unit = { id, idx ->
        clearedAwayCount = awayIntervals.size
        onAnswer(id, idx)
    }
    val wrappedAnswerFreeform: (String, String) -> Unit = { id, text ->
        clearedAwayCount = awayIntervals.size
        onAnswerFreeform(id, text)
    }
    val wrappedAnswerForm: (String, Map<String, List<String>>) -> Unit = { id, answers ->
        clearedAwayCount = awayIntervals.size
        onAnswerForm(id, answers)
    }

    val transcriptBody: @Composable () -> Unit = {
        Box(modifier = Modifier.fillMaxSize()) {
            LazyColumn(
            state = listState,
            reverseLayout = true,
            modifier = Modifier.goatChatColumn().fillMaxHeight().dismissKeyboardOnTouch().dismissKeyboardOnChatTouch(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        ) {
            if (placement.trailing != null) {
                item(key = TRAILING_STEPS_KEY) {
                    GoatBotStepsAbove(
                        mark = placement.trailing,
                        conversationKey = conversationKey,
                        openState = stepsOpenState,
                        modifier = Modifier.padding(top = 8.dp),
                    )
                }
            }
            if (transcript.hasStreaming) {
                item(key = streamingListKey(transcript.streamingId)) {
                    GoatBotStreamingTailRow(
                        streamingFlow = streamingFlow, botName = botName, canAnswer = transcript.canAnswer,
                        position = transcript.streamingPosition,
                        bodyState = bodyState, placement = placement, stepsOpenState = stepsOpenState,
                        conversationKey = conversationKey, loadAvatarImage = loadAvatarImage, onOpenArtifact = onOpenArtifact,
                        onAnswer = wrappedAnswer, onAnswerFreeform = wrappedAnswerFreeform, onAnswerForm = wrappedAnswerForm,
                        onRespond = onRespond, onResolve = onResolve,
                        onRetryMessage = onRetryMessage, onEditMessage = onEditMessage, onDiscardMessage = onDiscardMessage,
                        quotes = quotes, onCopyFeedback = onCopyFeedback, onActionError = onActionError,
                    )
                }
            }
            items(items = reversedSlots, key = { it.key }) { slot ->
                when (slot) {
                    is TranscriptRenderSlot.UnreadDividerSlot -> GoatBotUnreadDividerRow()
                    is TranscriptRenderSlot.RowSlot -> {
                        when (val row = slot.row) {
                            is GoatBotChatRow.DayStamp -> GoatBotDayStampRow(row.label)
                            is GoatBotChatRow.Item -> {
                                val stepsMark = placement.beforeRow[row.entry.id]
                                val isOpen = longReplies.isOpen(row.entry.id)
                                val replyFold = remember(longReplies, anchor, row.entry.id, isOpen) {
                                    GoatBotReplyFold(isOpen) { grownPx ->
                                        if (isOpen) longReplies.setOpen(row.entry.id, false)
                                        else anchor.openKeepingTop(grownPx) { longReplies.setOpen(row.entry.id, true) }
                                    }
                                }
                                Column(modifier = Modifier.fillMaxWidth().padding(top = row.gapAbove).quoteHighlight(row.entry.id)) {
                                    if (stepsMark != null) {
                                        GoatBotStepsAbove(
                                            mark = stepsMark,
                                            conversationKey = conversationKey,
                                            openState = stepsOpenState,
                                        )
                                    }
                                    GoatBotEntryBody(
                                        entry = row.entry, position = row.position, showReceipt = row.showReceipt, hasFooter = row.hasFooter, footerReply = row.footerReply,
                                        botName = botName, canAnswer = transcript.canAnswer, state = bodyState,
                                        loadAvatarImage = loadAvatarImage, onOpenArtifact = onOpenArtifact,
                                        onAnswer = wrappedAnswer, onAnswerFreeform = wrappedAnswerFreeform, onAnswerForm = wrappedAnswerForm,
                                        onRespond = onRespond, onResolve = onResolve,
                                        onRetryMessage = onRetryMessage, onEditMessage = onEditMessage, onDiscardMessage = onDiscardMessage,
                                        quotes = quotes, onCopyFeedback = onCopyFeedback, onActionError = onActionError,
                                        replyFold = replyFold,
                                        isFound = focusedFindMatch?.entryId == row.entry.id, onReadGap = onRefresh,
                                    )
                                }
                            }
                        }
                    }
                }
            }
            if (transcript.olderHistoryFailed) {
                item(key = OLDER_FAILED_KEY) { ThreadOlderHistoryRow(ThreadOlderHistory.FAILED, onRetry = onLoadOlderHistory) }
            }
            if (transcript.isLoadingOlderHistory) {
                item(key = OLDER_LOADING_KEY) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        GoatSpinner(
                            modifier = Modifier.size(16.dp),
                            color = colors.foregroundMuted,
                            strokeWidth = 2.dp,
                        )
                        Text(
                            text = stringResource(R.string.bot_chat_loading_earlier),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
        }

        if (unreadMark != null && dividerAboveViewport && unreadSettledFirstId != unreadMark.firstId) {
            GoatBotUnreadAbovePill(
                count = unreadMark.count,
                onJump = {
                    unreadSettledFirstId = unreadMark.firstId
                    if (dividerListIndex >= 0) {
                        scope.launch { listState.animateScrollToItem(dividerListIndex) }
                    }
                },
                onDismiss = { unreadSettledFirstId = unreadMark.firstId },
                modifier = Modifier
                    .align(Alignment.TopCenter)
                    .padding(top = 8.dp),
            )
        }

        if (newBelow.pillCount == 0 && isAwayFromEnd) {
            JumpToBottomPill(
                onClick = { scope.launch { anchor.goToNewest() } },
                modifier = Modifier.align(Alignment.BottomEnd).padding(horizontal = 16.dp, vertical = 10.dp),
            )
        }
        if (newBelow.pillCount > 0) {
            GoatBotNewBelowPill(
                count = newBelow.pillCount,
                onJumpToNewest = {
                    newBelow = reduceGoatBotNewBelow(newBelow, GoatBotNewBelowAction.CaughtUp)
                    scope.launch { anchor.goToNewest() }
                },
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = 8.dp),
            )
        }
        }
    }
    if (onRefresh != null) {
        PullToRefreshBox(
            isRefreshing = isRefreshing,
            onRefresh = onRefresh,
            modifier = Modifier
                .fillMaxSize()
                .testTag("goat-bot-chat-ptr"),
        ) {
            transcriptBody()
        }
    } else {
        transcriptBody()
    }
}

internal fun deduplicateBotRowKeys(rows: List<GoatBotChatRow>): List<Pair<String, GoatBotChatRow>> {
    if (rows.isEmpty()) return emptyList()
    val seen = HashMap<String, Int>(rows.size)
    return rows.map { row ->
        val base = row.key
        val count = seen[base] ?: 0
        seen[base] = count + 1
        (if (count == 0) base else "$base#$count") to row
    }
}

@Composable
private fun GoatBotStreamingTailRow(
    streamingFlow: StateFlow<GoatBotEntry.Bot?>,
    position: GoatBotGroupPosition,
    botName: String,
    canAnswer: Boolean,
    bodyState: GoatBotFullUiState,
    placement: GoatBotActivityPlacement,
    stepsOpenState: GoatBotStepsOpenState,
    conversationKey: String,
    loadAvatarImage: (suspend (String) -> ByteArray?)?,
    onOpenArtifact: ((String, Int?) -> Unit)?,
    onAnswer: (String, Int) -> Unit,
    onAnswerFreeform: (String, String) -> Unit,
    onAnswerForm: (String, Map<String, List<String>>) -> Unit,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
    onRetryMessage: (String) -> Unit,
    onEditMessage: (String) -> Unit,
    onDiscardMessage: (String) -> Unit,
    quotes: GoatBotQuoteActions? = null,
    onCopyFeedback: ((String) -> Unit)? = null,
    onActionError: ((String) -> Unit)? = null,
) {
    val entry by streamingFlow.collectAsStateWithLifecycle()
    val current = entry ?: return
    val stepsMark = placement.beforeRow[current.id]
    Column(modifier = Modifier.fillMaxWidth().padding(top = position.gapAbove)) {
        if (stepsMark != null) {
            GoatBotStepsAbove(
                mark = stepsMark,
                conversationKey = conversationKey,
                openState = stepsOpenState,
            )
        }
        GoatBotEntryBody(
            entry = current, position = position, showReceipt = false, hasFooter = true,
            botName = botName, canAnswer = canAnswer, state = bodyState,
            loadAvatarImage = loadAvatarImage, onOpenArtifact = onOpenArtifact,
            onAnswer = onAnswer, onAnswerFreeform = onAnswerFreeform, onAnswerForm = onAnswerForm,
            onRespond = onRespond, onResolve = onResolve,
            onRetryMessage = onRetryMessage, onEditMessage = onEditMessage, onDiscardMessage = onDiscardMessage,
            quotes = quotes, onCopyFeedback = onCopyFeedback, onActionError = onActionError,
        )
    }
}
