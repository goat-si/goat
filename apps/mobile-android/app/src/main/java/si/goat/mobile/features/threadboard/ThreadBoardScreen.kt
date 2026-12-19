package si.goat.mobile.features.threadboard

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.features.wave11f.resolve
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        modifier = modifier,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = false),
        containerColor = colors.screen,
        sheetMaxWidth = 880.dp,
    ) {
        BoxWithConstraints {
            val wide = maxWidth >= GoatTokens.MediumBreakpoint + 100.dp
            Column(Modifier.fillMaxWidth().height(maxHeight * if (wide) 0.85f else 0.62f).imePadding()) {
                BoardHeader(state, onDismiss)
                ThreadBoardBody(
                    viewModel = viewModel,
                    onOpenEvent = onOpenEvent,
                    wide = wide,
                    modifier = Modifier.weight(1f),
                    onDismiss = onDismiss,
                    rescueClient = rescueClient,
                    onOpenThread = onOpenThread,
                )
            }
        }
    }
}

/** ThreadBoardScreenView.swift:57-118: title, "N needs you · N active", read-only marker, close. */
@Composable
private fun BoardHeader(state: ThreadBoardUiState, onDismiss: () -> Unit) {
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
    Column(modifier.fillMaxWidth()) {
        state.errorMessage?.let { error ->
            GoatFeedbackBanner(message = error.resolve(), isDanger = true, modifier = Modifier.padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 8.dp))
        }
        if (wide) {
            Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(0.dp)) {
                LazyColumn(Modifier.weight(1f), contentPadding = edge, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    overviewItems(state, viewModel, onOpenEvent)
                }
                LazyColumn(Modifier.weight(1f), contentPadding = edge, verticalArrangement = Arrangement.spacedBy(0.dp)) {
                    activityItems(state, viewModel, onOpenEvent)
                }
            }
        } else {
            LazyColumn(Modifier.weight(1f), contentPadding = edge) {
                overviewItems(state, viewModel, onOpenEvent, spaced = true)
                activityItems(state, viewModel, onOpenEvent)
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
                    .heightIn(max = 180.dp)
                    .verticalScroll(rememberScrollState()),
            )
        }
    }
}

private fun LazyListScope.overviewItems(
    state: ThreadBoardUiState,
    viewModel: ThreadBoardViewModel,
    onOpenEvent: (Long) -> Unit,
    spaced: Boolean = false,
) {
    item(key = "overview") {
        BoardOverviewCard(state, viewModel, onOpenEvent)
        if (spaced) Spacer(Modifier.height(12.dp))
    }
    item(key = "needs-you") {
        NeedsYouCard(state, onOpenEvent, viewModel::resolve, viewModel::clearAllStale)
        if (spaced) Spacer(Modifier.height(12.dp))
    }
}

/** ThreadBoardScreenView.swift:396-480: filter strip, then the activity feed as one flat card of hairline rows. */
private fun LazyListScope.activityItems(state: ThreadBoardUiState, viewModel: ThreadBoardViewModel, onOpenEvent: (Long) -> Unit) {
    if (state.channels.isNotEmpty()) {
        item(key = "channels") {
            Row(
                Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(bottom = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                val allLabel = stringResource(R.string.w11f_board_channel_all)
                state.channels.forEach { name ->
                    GoatFilterPill(
                        label = if (name == BOARD_CHANNEL_ALL) allLabel else "#" + name,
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
            if (state.timeline.isEmpty() && state.channel != BOARD_CHANNEL_ALL) {
                BoardText(stringResource(R.string.w11f_board_no_updates_in_channel, state.channel), BoardType.Caption, muted = true)
            }
        }
    }
    items(state.timeline, key = { it.eventId }) { event -> TimelineRow(event, onOpenEvent) }
    item(key = "activity-foot") {
        Box(
            Modifier.fillMaxWidth().height(GoatTokens.CardRadius)
                .background(GoatTheme.colors.card, RoundedCornerShape(bottomStart = GoatTokens.CardRadius, bottomEnd = GoatTokens.CardRadius)),
        )
    }
}

/** ThreadBoardScreenView.swift:303-395: a flat 16dp card with the count and hairline rows; stale items fold below. */
@Composable
private fun NeedsYouCard(
    state: ThreadBoardUiState,
    onOpenEvent: (Long) -> Unit,
    onResolve: (String) -> Unit,
    onClearStale: () -> Unit,
) {
    val colors = GoatTheme.colors
    var staleOpen by remember { mutableStateOf(false) }
    val clearing = state.staleAttention.any { it.rootEventId in state.resolvingRoots }
    BoardCard {
        Row(
            Modifier.fillMaxWidth().padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp).heightIn(min = GoatTokens.MinTouchTarget),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            BoardText(stringResource(R.string.w11f_board_needs_you), BoardType.SectionTitle)
            if (state.liveAttention.isNotEmpty()) {
                BoardText(state.liveAttention.size.toString(), BoardType.Badge, color = colors.attention)
            }
        }
        if (state.liveAttention.isEmpty()) {
            BoardHairline()
            BoardCardSection { BoardText(stringResource(R.string.w11f_board_nothing_needs_attention), BoardType.Caption, muted = true) }
        }
        state.liveAttention.forEach { item ->
            BoardHairline()
            val latestAuthor = item.entries.lastOrNull()?.author
            val authorName = (latestAuthor as? BoardAuthor.Member)?.let { state.memberName(it.memberId) }
            AttentionRow(item, authorName, null, state.writable, item.rootEventId in state.resolvingRoots, onOpenEvent) { onResolve(item.rootEventId) }
        }
        if (state.staleAttention.isNotEmpty()) {
            BoardHairline()
            val header = boardStaleHeader(state.staleAttention.size).resolve()
            Row(Modifier.fillMaxWidth().padding(end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(
                    Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget)
                        .clickable(role = Role.Button) { staleOpen = !staleOpen }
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
            if (staleOpen) {
                state.staleAttention.forEach { item ->
                    BoardHairline()
                    val latestAuthor = item.entries.lastOrNull()?.author
                    val authorName = (latestAuthor as? BoardAuthor.Member)?.let { state.memberName(it.memberId) }
                    AttentionRow(
                        item,
                        authorName,
                        boardStaleBadge(item, state.events, state.memberships)?.resolve(),
                        state.writable,
                        item.rootEventId in state.resolvingRoots,
                        onOpenEvent,
                    ) { onResolve(item.rootEventId) }
                }
            }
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
private fun TimelineRow(event: BoardEvent, onOpenEvent: (Long) -> Unit) {
    val colors = GoatTheme.colors
    val jump = stringResource(R.string.w11f_board_go_to_seq, event.seq)
    val unavailable = stringResource(R.string.w11f_board_update_unavailable)
    Column(Modifier.fillMaxWidth().background(colors.card)) {
        BoardHairline()
        Column(
            Modifier.fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = { onOpenEvent(event.seq) })
                .semantics { contentDescription = jump }
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                BoardText("#" + event.seq, BoardType.Badge, muted = true)
                val channel = event.channel
                if (channel != null && channel != BOARD_CHANNEL_MAIN) BoardText("#$channel", BoardType.Badge, muted = true, maxLines = 1)
            }
            BoardText(event.text.ifEmpty { unavailable }, BoardType.Body, maxLines = 4)
        }
    }
}

/**
 * Quick steer (RN MobileBoardSteer.tsx:93-185) in the iOS composer footer shape (ThreadBoardScreenView.swift:585-693):
 * recipient capsules, the departed notice, and one card holding Hold/Resume, the draft and a round send button.
 */
@Composable
private fun QuickSteer(state: ThreadBoardUiState, viewModel: ThreadBoardViewModel) {
    val colors = GoatTheme.colors
    val recipientId = steerRecipientId(state.recipient)
    BoardHairline()
    Column(
        Modifier.fillMaxWidth().background(colors.screen).padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        BoardSectionLabel(stringResource(R.string.w11f_board_quick_steer))
        if (state.activeMemberIds.isNotEmpty()) {
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                state.activeMemberIds.forEach { memberId ->
                    RecipientCapsule(state.memberName(memberId), state.selectedMemberId == memberId) { viewModel.selectMember(memberId) }
                }
            }
        }
        state.departedNotice?.let {
            BoardText(it.resolve(), BoardType.Caption, muted = true, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
        }
        Row(
            Modifier.fillMaxWidth()
                .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
                .padding(horizontal = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            HoldToggle(held = state.steer.held, enabled = state.canToggleHold, onToggle = viewModel::toggleHold)
            SteerField(state, recipientId, viewModel, Modifier.weight(1f))
            SendButton(state, viewModel::post)
        }
        if (state.steer.held) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Icon(Icons.Rounded.Pause, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
                BoardText(BOARD_STEER_HELD_NOTICE.resolve(), BoardType.Caption, muted = true)
            }
        }
        if (state.showsTryAgain) {
            BoardTextButton(stringResource(R.string.w11f_board_try_again), enabled = state.writable && !state.steer.held, onClick = viewModel::retry)
        }
    }
}

/** ThreadBoardScreenView.swift:670-693: selected recipients get the row-selected capsule and semibold text. */
@Composable
private fun RecipientCapsule(label: String, selected: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Box(
        Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .widthIn(min = GoatTokens.MinTouchTarget)
            .background(if (selected) colors.secondarySurface else Color.Transparent, CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { this.selected = selected; contentDescription = label }
            .padding(horizontal = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        BoardText(
            label,
            if (selected) BoardType.Badge else BoardType.Caption,
            color = if (selected) colors.foreground else colors.foregroundMuted,
            maxLines = 1,
        )
    }
}

/** RN Hold/Resume, placed where iOS keeps its composer toggle. */
@Composable
private fun HoldToggle(held: Boolean, enabled: Boolean, onToggle: () -> Unit) {
    val colors = GoatTheme.colors
    val label = stringResource(if (held) R.string.w11f_board_resume else R.string.w11f_board_hold)
    val tint = when {
        !enabled -> colors.foregroundTertiary
        held -> colors.attention
        else -> colors.foregroundMuted
    }
    Row(
        Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(enabled = enabled, role = Role.Button, onClick = onToggle)
            .semantics { contentDescription = label }
            .padding(horizontal = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Icon(
            if (held) Icons.Rounded.PlayArrow else Icons.Rounded.Pause,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(16.dp),
        )
        BoardText(label, BoardType.Badge, color = tint)
    }
}

@Composable
private fun SteerField(state: ThreadBoardUiState, recipientId: String?, viewModel: ThreadBoardViewModel, modifier: Modifier) {
    val colors = GoatTheme.colors
    val guidance = stringResource(R.string.w11f_board_send_guidance_to, recipientId?.let(state::memberName) ?: "")
    val placeholder = stringResource(R.string.w11f_board_steer_placeholder)
    BasicTextField(
        value = state.draft,
        onValueChange = viewModel::updateDraft,
        enabled = state.writable && recipientId != null,
        maxLines = 4,
        textStyle = boardTextStyle(BoardType.Body).copy(color = colors.foreground),
        cursorBrush = SolidColor(colors.foreground),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
        keyboardActions = KeyboardActions(onSend = { viewModel.post() }),
        modifier = modifier.heightIn(min = GoatTokens.MinTouchTarget).semantics { contentDescription = guidance },
        decorationBox = { inner ->
            Box(Modifier.heightIn(min = GoatTokens.MinTouchTarget).padding(vertical = 10.dp), contentAlignment = Alignment.CenterStart) {
                if (state.draft.isEmpty()) BoardText(placeholder, BoardType.Body, color = colors.foregroundTertiary, maxLines = 1)
                inner()
            }
        },
    )
}

/** ThreadBoardScreenView.swift:632-656: a 34dp primary circle with an up arrow, a spinner while sending. */
@Composable
private fun SendButton(state: ThreadBoardUiState, onSend: () -> Unit) {
    val colors = GoatTheme.colors
    val label = stringResource(if (state.sending) R.string.w11f_board_sending else R.string.w11f_board_send)
    Box(
        Modifier
            .size(GoatTokens.MinTouchTarget)
            .clickable(enabled = state.canSend, role = Role.Button, onClick = onSend)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier.size(34.dp).alpha(if (state.canSend || state.sending) 1f else 0.35f).background(colors.primary, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            if (state.sending) {
                CircularProgressIndicator(color = colors.onPrimary, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
            } else {
                Icon(Icons.Rounded.ArrowUpward, contentDescription = null, tint = colors.onPrimary, modifier = Modifier.size(18.dp))
            }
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
