package si.goat.mobile.features.threads.board

import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.SheetValue
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatFilterPill
import si.goat.mobile.designsystem.components.GoatSheetBack
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * The board sheet (RN MobileBoardSheet.tsx) in the iOS ThreadBoardScreenView.swift shape: a header with the
 * active / needs-you line, one scrolling column of flat cards on the recessed floor, and the Quick steer footer.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ThreadBoardSheet(
    viewModel: ThreadBoardViewModel,
    onDismiss: () -> Unit,
    onOpenEvent: (Long) -> Unit = {},
    modifier: Modifier = Modifier,
    rescueClient: BoardRescueClient? = null,
    onOpenThread: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val planEditor by viewModel.planEditor.collectAsStateWithLifecycle()
    // A swipe or a tap outside does not throw away an edited plan; its Cancel asks first.
    val sheetState = rememberModalBottomSheetState(
        skipPartiallyExpanded = false,
        confirmValueChange = { it != SheetValue.Hidden || viewModel.planEditor.value?.state?.value?.holdsSheet != true },
    )
    val dismissScope = rememberCoroutineScope()
    var dismissed by remember { mutableStateOf(false) }
    val dismissSheet: () -> Unit = {
        if (!dismissed) {
            dismissed = true
            viewModel.clearEventJump()
            viewModel.closePlanEditor()
            onDismiss()
        }
    }
    ModalBottomSheet(
        onDismissRequest = dismissSheet,
        modifier = modifier.clearFocusOnOutsideTouch(),
        sheetState = sheetState,
        containerColor = colors.screen,
        sheetMaxWidth = 880.dp,
        // RN MobileBoardHost.tsx:94-97 (U7-06): Back clears an active event jump/highlight before closing.
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = false),
    ) {
        GoatSheetBack {
            BackHandler(enabled = true) {
                if (!viewModel.handleBack()) {
                    dismissScope.launch {
                        try {
                            sheetState.hide()
                        } finally {
                            dismissSheet()
                        }
                    }
                }
            }
            // P0-10: Apply imePadding() OUTSIDE BoxWithConstraints so the keyboard lifts the sheet
            // instead of subtracting IME height from a fixed inner Column height and crushing QuickSteer.
            val imeVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
            BoxWithConstraints(Modifier.fillMaxWidth().imePadding()) {
                val wide = maxWidth >= GoatTokens.MediumBreakpoint + 100.dp
                val sheetHeight = resolveThreadBoardSheetHeight(
                    availableHeight = maxHeight,
                    wide = wide,
                    imeVisible = imeVisible || planEditor != null,
                )
                planEditor?.let { editor ->
                    ThreadBoardPlanEditorBody(editor, onClose = viewModel::closePlanEditor, modifier = Modifier.height(sheetHeight))
                    return@BoxWithConstraints
                }
                Column(Modifier.fillMaxWidth().height(sheetHeight)) {
                    BoardHeader(state, onEditPlan = viewModel::openPlanEditor, onDismiss = dismissSheet)
                    ThreadBoardBody(
                        viewModel = viewModel,
                        onOpenEvent = onOpenEvent,
                        wide = wide,
                        modifier = Modifier.weight(1f),
                        onDismiss = dismissSheet,
                        rescueClient = rescueClient,
                        onOpenThread = onOpenThread,
                    )
                }
            }
        }
    }
}

internal fun resolveThreadBoardSheetHeight(
    availableHeight: Dp,
    wide: Boolean,
    imeVisible: Boolean,
): Dp {
    val fraction = when {
        imeVisible && wide -> 0.90f
        imeVisible -> 0.88f
        wide -> 0.85f
        else -> 0.62f
    }
    return (availableHeight * fraction).coerceAtMost(availableHeight)
}

/** ThreadBoardScreenView.swift:57-118: title, "N needs you · N active", read-only marker, close. */
@Composable
private fun BoardHeader(state: ThreadBoardUiState, onEditPlan: () -> Unit, onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = GoatTokens.HeaderEdgePadding, end = 4.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            BoardText(stringResource(R.string.w11f_board_title), BoardType.HeaderTitle, maxLines = 1)
            if (state.isReady) {
                val subtitle = buildList {
                    state.menuSubtitle.forEach { add(it.resolve()) }
                    if (state.plan.isReadOnly) add(stringResource(R.string.w11f_board_read_only))
                }.joinToString(" · ")
                if (subtitle.isNotEmpty()) {
                    BoardText(subtitle, BoardType.Caption, color = if (state.needsYou > 0) colors.attention else colors.foregroundMuted, maxLines = 1)
                }
            }
        }
        if (state.isReady && state.writable) {
            IconButton(onClick = onEditPlan, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.Outlined.Edit, contentDescription = stringResource(R.string.b22_plan_edit), tint = colors.foreground, modifier = Modifier.size(20.dp))
            }
        }
        IconButton(onClick = onDismiss, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
            Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.w11f_board_close), tint = colors.foreground, modifier = Modifier.size(20.dp))
        }
    }
}

@Composable
internal fun ThreadBoardBody(
    viewModel: ThreadBoardViewModel,
    onOpenEvent: (Long) -> Unit,
    wide: Boolean,
    modifier: Modifier = Modifier,
    onDismiss: () -> Unit = {},
    rescueClient: BoardRescueClient? = null,
    onOpenThread: ((String) -> Unit)? = null,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    BackHandler(enabled = state.hasActiveEventJump) { viewModel.handleBack() }
    if (state.isLoading) {
        val loadingLabel = stringResource(R.string.w11f_board_loading)
        Box(
            modifier = modifier.fillMaxWidth(),
            contentAlignment = Alignment.Center,
        ) {
            CircularProgressIndicator(
                color = GoatTheme.colors.foregroundMuted,
                strokeWidth = 2.dp,
                modifier = Modifier
                    .size(28.dp)
                    .semantics {
                        contentDescription = loadingLabel
                        liveRegion = LiveRegionMode.Polite
                    },
            )
        }
        return
    }
    if (state.showsLoadRetry) {
        Column(
            modifier = modifier
                .fillMaxWidth()
                .padding(horizontal = GoatTokens.HeaderEdgePadding),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
        ) {
            state.remoteFailureMessage?.let { failure ->
                BoardText(
                    text = failure.resolve(),
                    type = BoardType.Body,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            BoardTextButton(
                label = stringResource(R.string.w11f_board_try_again),
                onClick = viewModel::retryLoad,
            )
        }
        return
    }
    val edge = PaddingValues(horizontal = GoatTokens.HeaderEdgePadding, vertical = 12.dp)
    val reduceMotion = rememberSystemReduceMotionEnabled()
    val activityListState = rememberLazyListState()
    var staleOpen by remember(state.boardId) { mutableStateOf(false) }
    val handleEventTap: (Long) -> Unit = { seq ->
        viewModel.jumpToEvent(seq = seq, reduceMotion = reduceMotion, wide = wide)
        onOpenEvent(seq)
    }
    // RN MobileBoardTimeline.tsx:38-41: scroll the activity list whenever jumpNonce advances.
    LaunchedEffect(state.jumpNonce) {
        val jumpSeq = state.jumpedEventSeq ?: return@LaunchedEffect
        val targetIndex = resolveBoardLazyListJumpIndex(
            state = state,
            seq = jumpSeq,
            wide = wide,
            staleOpen = staleOpen,
        )
        activityListState.scrollToItem(targetIndex)
    }
    // RN MobileBoardTimeline.tsx:43-47: clear the temporary jump highlight after 200ms.
    LaunchedEffect(state.jumpNonce, state.highlightedEventSeq) {
        if (state.highlightedEventSeq == null) return@LaunchedEffect
        val nonce = state.jumpNonce
        delay(BOARD_JUMP_HIGHLIGHT_MS)
        viewModel.clearEventHighlight(expectedNonce = nonce)
    }
    Column(modifier.fillMaxWidth()) {
        state.errorMessage?.let { error ->
            GoatFeedbackBanner(message = error.resolve(), isDanger = true, modifier = Modifier.padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 8.dp))
        }
        if (wide) {
            Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(0.dp)) {
                LazyColumn(Modifier.weight(1f), contentPadding = edge, verticalArrangement = Arrangement.spacedBy(0.dp)) {
                    overviewItems(state, viewModel, handleEventTap, staleOpen = staleOpen, onToggleStale = { staleOpen = !staleOpen }, spaced = true)
                }
                LazyColumn(Modifier.weight(1f), state = activityListState, contentPadding = edge, verticalArrangement = Arrangement.spacedBy(0.dp)) {
                    activityItems(state, viewModel, handleEventTap)
                }
            }
        } else {
            LazyColumn(Modifier.weight(1f), state = activityListState, contentPadding = edge) {
                overviewItems(state, viewModel, handleEventTap, staleOpen = staleOpen, onToggleStale = { staleOpen = !staleOpen }, spaced = true)
                activityItems(state, viewModel, handleEventTap)
            }
        }
        QuickSteer(state, viewModel)
        if (onOpenThread != null && state.showsRescueSection(hasExternalRescueClient = rescueClient != null, canOpenThread = true)) {
            ThreadBoardRescueSection(
                state = state,
                onOpenThread = { memberThreadId ->
                    onDismiss()
                    onOpenThread(memberThreadId)
                },
                onStop = { memberId -> viewModel.stopMember(memberId, clientOverride = rescueClient) },
                onRequestForceStop = viewModel::requestForceStopMember,
                onDismissForceStop = viewModel::dismissForceStopConfirmation,
                onConfirmForceStop = { viewModel.confirmForceStopMember(clientOverride = rescueClient) },
                onDismissAlert = viewModel::dismissRescueAlert,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 180.dp),
            )
        }
    }
}

private fun LazyListScope.overviewItems(
    state: ThreadBoardUiState,
    viewModel: ThreadBoardViewModel,
    onOpenEvent: (Long) -> Unit,
    staleOpen: Boolean,
    onToggleStale: () -> Unit,
    spaced: Boolean = false,
) {
    boardOverviewItems(state, viewModel, onOpenEvent, spaced = spaced)
    needsYouItems(
        state = state,
        staleOpen = staleOpen,
        onToggleStale = onToggleStale,
        onOpenEvent = onOpenEvent,
        onResolve = viewModel::resolve,
        onClearStale = viewModel::clearAllStale,
        spaced = spaced,
    )
}

/** ThreadBoardScreenView.swift:396-480: LazyRow filter strip, then windowed activity feed as card slices. */
private fun LazyListScope.activityItems(state: ThreadBoardUiState, viewModel: ThreadBoardViewModel, onOpenEvent: (Long) -> Unit) {
    if (state.channels.isNotEmpty()) {
        item(key = "channels") {
            val allLabel = stringResource(R.string.w11f_board_channel_all)
            LazyRow(
                Modifier.fillMaxWidth().padding(bottom = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                items(state.channels, key = { "ch:$it" }) { name ->
                    GoatFilterPill(
                        label = if (name == BOARD_CHANNEL_ALL) allLabel else "#$name",
                        selected = state.channel == name,
                        onClick = { viewModel.selectChannel(name) },
                    )
                }
            }
        }
    }
    item(key = "activity-head") {
        val colors = GoatTheme.colors
        Column(
            Modifier.fillMaxWidth()
                .background(colors.card, RoundedCornerShape(topStart = GoatTokens.CardRadius, topEnd = GoatTokens.CardRadius))
                .padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            BoardText(stringResource(R.string.w11f_board_activity), BoardType.SectionTitle)
            if (state.isJumpedEventMissing) {
                BoardText(
                    text = stringResource(R.string.w11f_board_update_unavailable),
                    type = BoardType.Body,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            if (state.timeline.isEmpty() && state.channel != BOARD_CHANNEL_ALL) {
                BoardText(stringResource(R.string.w11f_board_no_updates_in_channel, state.channel), BoardType.Caption, muted = true)
            }
        }
    }
    if (state.hasEarlierActivity) {
        item(key = "activity-load-earlier") {
            Column(Modifier.fillMaxWidth().background(GoatTheme.colors.card)) {
                BoardHairline()
                Box(Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 2.dp)) {
                    BoardTextButton(
                        label = stringResource(R.string.w11f_board_load_earlier, state.earlierActivityCount),
                        muted = true,
                        onClick = viewModel::loadEarlierActivity,
                    )
                }
            }
        }
    }
    items(state.visibleTimeline, key = { "event:${it.eventId}" }) { event ->
        TimelineRow(
            event = event,
            highlighted = state.highlightedEventSeq == event.seq,
            onOpenEvent = onOpenEvent,
        )
    }
    item(key = "activity-foot") {
        Box(
            Modifier.fillMaxWidth().height(GoatTokens.CardRadius)
                .background(GoatTheme.colors.card, RoundedCornerShape(bottomStart = GoatTokens.CardRadius, bottomEnd = GoatTokens.CardRadius)),
        )
    }
}

/** Virtualized Needs You card slices directly inside [LazyColumn] (zero eager loops over escalations). */
private fun LazyListScope.needsYouItems(
    state: ThreadBoardUiState,
    staleOpen: Boolean,
    onToggleStale: () -> Unit,
    onOpenEvent: (Long) -> Unit,
    onResolve: (String) -> Unit,
    onClearStale: () -> Unit,
    spaced: Boolean,
) {
    item(key = "needs-you-head") {
        val colors = GoatTheme.colors
        Row(
            Modifier.fillMaxWidth()
                .background(colors.card, RoundedCornerShape(topStart = GoatTokens.CardRadius, topEnd = GoatTokens.CardRadius))
                .padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp)
                .heightIn(min = GoatTokens.MinTouchTarget),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            BoardText(stringResource(R.string.w11f_board_needs_you), BoardType.SectionTitle)
            if (state.liveAttention.isNotEmpty()) {
                BoardText(state.liveAttention.size.toString(), BoardType.Badge, color = colors.attention)
            }
        }
    }
    if (state.liveAttention.isEmpty()) {
        item(key = "needs-you-empty") {
            Column(Modifier.fillMaxWidth().background(GoatTheme.colors.card)) {
                BoardHairline()
                BoardCardSection { BoardText(stringResource(R.string.w11f_board_nothing_needs_attention), BoardType.Caption, muted = true) }
            }
        }
    } else {
        items(state.liveAttention, key = { "needs-you-live:${it.rootEventId}" }) { item ->
            Column(Modifier.fillMaxWidth().background(GoatTheme.colors.card)) {
                BoardHairline()
                val latestAuthor = item.entries.lastOrNull()?.author
                val authorName = (latestAuthor as? BoardAuthor.Member)?.let { state.memberName(it.memberId) }
                AttentionRow(item, authorName, null, state.writable, item.rootEventId in state.resolvingRoots, onOpenEvent) { onResolve(item.rootEventId) }
            }
        }
    }
    if (state.staleAttention.isNotEmpty()) {
        item(key = "needs-you-stale-head") {
            val clearing = state.staleAttention.any { it.rootEventId in state.resolvingRoots }
            Column(Modifier.fillMaxWidth().background(GoatTheme.colors.card)) {
                BoardHairline()
                val header = boardStaleHeader(state.staleAttention.size).resolve()
                Row(Modifier.fillMaxWidth().padding(end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Box(
                        Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget)
                            .clickable(role = Role.Button, onClick = onToggleStale)
                            .semantics { contentDescription = header }
                            .padding(horizontal = 14.dp),
                        contentAlignment = Alignment.CenterStart,
                    ) { BoardText(header, BoardType.Caption, muted = true) }
                    if (state.writable) {
                        BoardTextButton(
                            stringResource(if (clearing) R.string.w11f_board_resolving else R.string.w11f_board_clear_all),
                            enabled = !clearing,
                            onClick = onClearStale,
                        )
                    }
                }
            }
        }
        if (staleOpen) {
            items(state.staleAttention, key = { "needs-you-stale:${it.rootEventId}" }) { item ->
                Column(Modifier.fillMaxWidth().background(GoatTheme.colors.card)) {
                    BoardHairline()
                    val latestAuthor = item.entries.lastOrNull()?.author
                    val authorName = (latestAuthor as? BoardAuthor.Member)?.let { state.memberName(it.memberId) }
                    AttentionRow(
                        item,
                        authorName,
                        state.staleBadgeFor(item.rootEventId)?.resolve(),
                        state.writable,
                        item.rootEventId in state.resolvingRoots,
                        onOpenEvent,
                    ) { onResolve(item.rootEventId) }
                }
            }
        }
    }
    item(key = "needs-you-foot") {
        Column(Modifier.fillMaxWidth()) {
            Box(
                Modifier.fillMaxWidth().height(GoatTokens.CardRadius)
                    .background(GoatTheme.colors.card, RoundedCornerShape(bottomStart = GoatTokens.CardRadius, bottomEnd = GoatTokens.CardRadius)),
            )
            if (spaced) Spacer(Modifier.height(12.dp))
        }
    }
}

/** RN MobileBoardAttention.tsx:60-98 escalation row: author + stale badge, body, Go to on the left, Resolve on the right. */
@Composable
private fun AttentionRow(
    item: BoardAttentionItem,
    authorName: String?,
    badge: String?,
    canWrite: Boolean,
    resolving: Boolean,
    onOpenEvent: (Long) -> Unit,
    onResolve: () -> Unit,
) {
    val latest = item.entries.lastOrNull()
    val seq = latest?.seq ?: item.latestSeq
    val body = latest?.text?.takeIf { it.isNotEmpty() } ?: stringResource(R.string.w11f_board_update_unavailable)
    Column(Modifier.fillMaxWidth().padding(start = 14.dp, end = 6.dp, top = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (authorName != null || badge != null) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                StatusDot(attentionKindColor(item.highest), 7.dp)
                if (authorName != null) BoardText(authorName, BoardType.Badge, maxLines = 1)
                if (badge != null) BoardText(badge, BoardType.Badge, muted = true, maxLines = 1)
            }
        }
        BoardText(body, BoardType.Body, muted = badge != null, maxLines = 4, modifier = Modifier.padding(end = 8.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            BoardTextButton(stringResource(R.string.w11f_board_go_to_seq, seq), muted = true, onClick = { onOpenEvent(seq) })
            Spacer(Modifier.weight(1f))
            if (canWrite) {
                BoardTextButton(
                    stringResource(if (resolving) R.string.w11f_board_resolving else R.string.w11f_board_resolve),
                    enabled = !resolving,
                    onClick = onResolve,
                )
            }
        }
    }
}

/** ThreadBoardScreenView.swift:484-583 post row: seq and channel, body, inside the activity card. */
@Composable
private fun TimelineRow(
    event: BoardEvent,
    highlighted: Boolean,
    onOpenEvent: (Long) -> Unit,
) {
    val colors = GoatTheme.colors
    val jump = stringResource(R.string.w11f_board_go_to_seq, event.seq)
    val unavailable = stringResource(R.string.w11f_board_update_unavailable)
    val externalLabel = if (event.isExternalContent) stringResource(R.string.b21_a14_external_content) else null
    Column(Modifier.fillMaxWidth().background(if (highlighted) colors.secondarySurface else colors.card)) {
        BoardHairline()
        Column(
            Modifier.fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = { onOpenEvent(event.seq) })
                .semantics {
                    contentDescription = jump
                    if (highlighted) selected = true
                    if (externalLabel != null) stateDescription = externalLabel
                }
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                BoardText("#" + event.seq, BoardType.Badge, muted = true)
                val channel = event.channel
                if (channel != null && channel != BOARD_CHANNEL_MAIN) BoardText("#$channel", BoardType.Badge, muted = true, maxLines = 1)
                // RN MobileBoardTimeline.tsx:96-100: a hairline tag beside the sequence and channel.
                if (externalLabel != null) {
                    BoardText(
                        externalLabel, BoardType.Badge, muted = true, maxLines = 1,
                        modifier = Modifier
                            .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(4.dp))
                            .padding(horizontal = 6.dp, vertical = 1.dp),
                    )
                }
            }
            BoardText(event.text.ifEmpty { unavailable }, BoardType.Body, maxLines = 4)
        }
    }
}

@Composable
private fun attentionKindColor(kind: BoardAttentionKind): Color {
    val colors = GoatTheme.colors
    return when (kind) {
        BoardAttentionKind.EMERGENCY -> colors.danger
        BoardAttentionKind.BLOCKED -> colors.warning
        BoardAttentionKind.URGENT -> colors.attention
        BoardAttentionKind.ASK -> colors.foreground
    }
}
