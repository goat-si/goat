package si.goat.mobile.features.goatbotfull

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.History
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * GOAT Bot chat screen (`apps/mobile/src/features/goat-bot/GoatBotScreen.tsx:949-1370`).
 * Header follows Android `MobileBotHomeChip.tsx:27-79` and `BotFindHeaderButton.tsx:64-99`.
 */
@Composable
fun GoatBotChatScreen(
    viewModel: GoatBotFullViewModel,
    modifier: Modifier = Modifier,
    onBack: () -> Unit,
    /** Opens RN ArtifactViewer; null while that screen is not registered, and artifact rows are then inert. */
    onOpenArtifact: ((artifactId: String, version: Int?) -> Unit)?,
    /** Opens RN Edit bot; null for main bot or when no Edit destination is registered (control stays hidden). */
    onEditBot: (() -> Unit)? = null,
    /** Opens Customize target from Home Suggested (`SettingsGoatBot` for main bot, Edit for member). */
    onCustomize: (() -> Unit)? = null,
    /** Opens Pair a computer from Home Suggested (`SettingsEnvironmentNew`); null when unregistered. */
    onRoutineEdit: (() -> Unit)? = null,
    onPairComputer: (() -> Unit)? = null,
    /** Whether a followed thread or task work thread can be drawn on the navigator. */
    canOpenThread: (environmentId: String, threadId: String) -> Boolean = { _, _ -> false },
    /** Opens a followed thread or task work thread; null when Thread is unregistered. */
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is GoatBotLoadState.Idle) {
            viewModel.load()
        }
    }
    BackHandler(enabled = state.findOpen) {
        viewModel.closeFind()
    }
    val snapshot = state.snapshot
    val botName = snapshot?.botName?.takeIf { it.isNotBlank() } ?: "GOAT Bot"
    val headerVis = GoatBotHeaderVisibility.resolve(snapshot, hasEditBotDestination = onEditBot != null)
    val selectedMatchEntryId = state.findMatchEntryIds.getOrNull(state.findSelectedIndex)

    val canDraftRoutine = snapshot?.isOnline == true &&
        snapshot.refusedBy == null &&
        snapshot.availability == GoatBotAvailability.READY

    if (state.homeSheetOpen) {
        GoatBotHomeSheet(
            state = state,
            botName = botName,
            viewModel = viewModel,
            onDismiss = viewModel::closeHomeSheet,
            onEditBot = if (headerVis.showEditBot) {
                {
                    viewModel.closeHomeSheet()
                    onEditBot?.invoke()
                }
            } else {
                null
            },
            onRoutineEdit = onRoutineEdit,
            onNewRoutine = if (canDraftRoutine) viewModel::requestNewRoutineDraft else null,
            onCustomize = onCustomize?.let { act ->
                {
                    viewModel.closeHomeSheet()
                    act()
                }
            },
            onPairComputer = onPairComputer?.let { act ->
                {
                    viewModel.closeHomeSheet()
                    act()
                }
            },
            canOpenThread = canOpenThread,
            onOpenThread = onOpenThread?.let { open ->
                { envId, threadId ->
                    viewModel.closeHomeSheet()
                    open(envId, threadId)
                }
            },
        )
    }
    GoatBotRunConfirmationDialog(state = state, viewModel = viewModel)
    GoatBotComposerDialogs(state = state, botName = botName, viewModel = viewModel)

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        GoatBotChatHeader(
            botName = botName,
            isMember = snapshot?.isMember == true,
            visibility = headerVis,
            switchingChat = state.isSwitchingChat,
            onBack = onBack,
            onOpenHome = viewModel::openHomeSheet,
            onNewChat = viewModel::openNewChat,
            onReopenChat = viewModel::reopenClosedChat,
            onOpenFind = viewModel::openFind,
        )
        if (state.findOpen) {
            GoatBotFindBar(
                query = state.findQuery,
                matchCount = state.findMatchEntryIds.size,
                selectedIndex = state.findSelectedIndex,
                onQueryChange = viewModel::updateFindQuery,
                onStep = viewModel::stepFind,
                onClose = viewModel::closeFind,
            )
        }
        val chatTabs = snapshot?.chatTabs.orEmpty()
        if (chatTabs.size > 1) {
            GoatBotChatTabStrip(
                tabs = chatTabs,
                activeTabId = snapshot?.activeChatTabId,
                switching = state.isSwitchingChat,
                onSelect = viewModel::selectChatTab,
            )
        }
        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            if (state.rows.isEmpty()) {
                GoatBotEmptyChat(
                    state = state,
                    botName = botName,
                    onSelectStarter = { draft -> viewModel.tryApplyDraft(draft, showOccupiedAlert = false) },
                    onRetry = viewModel::load,
                )
            } else {
                GoatBotTranscript(
                    state = state,
                    botName = botName,
                    focusedEntryId = selectedMatchEntryId,
                    onLoadOlderHistory = viewModel::loadOlderHistory,
                    onOpenArtifact = onOpenArtifact,
                    onAnswer = viewModel::answerQuestion,
                    onRespond = viewModel::respondToApproval,
                    onResolve = viewModel::resolveProposal,
                )
            }
        }
        state.actionErrorMessage?.let { message ->
            GoatBotNotice(message = message, danger = true, onDismiss = viewModel::dismissBanners)
        }
        state.statusBannerMessage?.let { message ->
            GoatBotNotice(message = message, danger = false, onDismiss = viewModel::dismissBanners)
        }
        if (state.isSending) {
            Text(
                text = GoatBotQuestionCopy.SENDING,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            )
        }
        GoatBotComposerBar(
            state = state,
            botName = botName,
            viewModel = viewModel,
        )
    }
}

/**
 * Android top bar matching RN `MobileBotHomeChip.tsx:27-79` and `BotFindHeaderButton.tsx:64-99`
 * with iOS trunk floating capsule styling and zero divider below.
 */
@Composable
private fun GoatBotChatHeader(
    botName: String,
    isMember: Boolean,
    visibility: GoatBotHeaderVisibility,
    switchingChat: Boolean,
    onBack: () -> Unit,
    onOpenHome: () -> Unit,
    onNewChat: () -> Unit,
    onReopenChat: () -> Unit,
    onOpenFind: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.HeaderRowHeight)
            .padding(horizontal = 8.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        IconButton(onClick = onBack, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                contentDescription = "Back",
                tint = colors.foreground,
            )
        }
        Box(
            modifier = Modifier
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = onOpenHome)
                .semantics {
                    contentDescription = botName
                    stateDescription = "Opens $botName's home"
                },
            contentAlignment = Alignment.CenterStart,
        ) {
            Surface(
                shape = RoundedCornerShape(50),
                color = colors.groupedCard,
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Row(
                    modifier = Modifier.padding(start = 6.dp, end = 12.dp, top = 5.dp, bottom = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    GoatBotFaceMark(size = 26.dp, botName = botName, isMember = isMember)
                    Text(
                        text = botName,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.widthIn(max = 172.dp),
                    )
                    Icon(
                        imageVector = Icons.Rounded.KeyboardArrowDown,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
        }
        if (visibility.showNewChat) {
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .alpha(if (switchingChat) 0.5f else 1f)
                    .clickable(enabled = !switchingChat, role = Role.Button, onClick = onNewChat)
                    .semantics { contentDescription = "New chat" },
                contentAlignment = Alignment.Center,
            ) {
                Surface(
                    modifier = Modifier.size(36.dp),
                    shape = CircleShape,
                    color = colors.groupedCard,
                    tonalElevation = 0.dp,
                    shadowElevation = 0.dp,
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = Icons.Rounded.Add,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
        }
        Spacer(modifier = Modifier.weight(1f))
        if (visibility.showReopen) {
            IconButton(
                onClick = onReopenChat,
                enabled = !switchingChat,
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .alpha(if (switchingChat) 0.5f else 1f),
            ) {
                Icon(
                    imageVector = Icons.Outlined.History,
                    contentDescription = "Reopen closed chat",
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
        if (visibility.showFind) {
            IconButton(
                onClick = onOpenFind,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Search,
                    contentDescription = "Find in chat",
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
    }
}

/** Inline Find in chat bar matching RN `ConversationFindBar.tsx:146-195`. */
@Composable
private fun GoatBotFindBar(
    query: String,
    matchCount: Int,
    selectedIndex: Int,
    onQueryChange: (String) -> Unit,
    onStep: (Int) -> Unit,
    onClose: () -> Unit,
) {
    val colors = GoatTheme.colors
    val hasQuery = query.trim().isNotEmpty()
    val counter = when {
        !hasQuery -> ""
        matchCount == 0 -> "0/0"
        else -> "${selectedIndex + 1}/$matchCount"
    }
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 4.dp)
            .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(GoatTokens.CardRadius)),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Search,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(18.dp),
            )
            Box(
                modifier = Modifier.weight(1f).heightIn(min = 40.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                if (query.isEmpty()) {
                    Text(
                        text = "Find in chat",
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
                BasicTextField(
                    value = query,
                    onValueChange = onQueryChange,
                    singleLine = true,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.foreground),
                    cursorBrush = SolidColor(colors.foreground),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { onStep(-1) }),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (counter.isNotEmpty()) {
                Text(
                    text = counter,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }
            IconButton(
                onClick = { onStep(-1) },
                enabled = matchCount > 0,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowUp,
                    contentDescription = "Previous match",
                    tint = if (matchCount > 0) colors.foreground else colors.foregroundMuted,
                )
            }
            IconButton(
                onClick = { onStep(1) },
                enabled = matchCount > 0,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowDown,
                    contentDescription = "Next match",
                    tint = if (matchCount > 0) colors.foreground else colors.foregroundMuted,
                )
            }
            IconButton(
                onClick = onClose,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = "Close find",
                    tint = colors.foreground,
                )
            }
        }
    }
}

/** Horizontally scrollable chat-tab switcher supporting >32 bot chat tabs with zero client cap. */
@Composable
internal fun GoatBotChatTabStrip(
    tabs: List<GoatBotChatTab>,
    activeTabId: String?,
    switching: Boolean,
    onSelect: (tabId: String, threadId: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    LazyRow(
        modifier = modifier.fillMaxWidth().padding(vertical = 4.dp),
        contentPadding = PaddingValues(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        items(items = tabs, key = { it.tabId }) { tab ->
            val selected = tab.tabId == activeTabId
            Surface(
                shape = CircleShape,
                color = if (selected) colors.primary else colors.groupedCard,
                modifier = Modifier
                    .heightIn(min = 32.dp)
                    .clip(CircleShape)
                    .clickable(enabled = !switching, role = Role.Tab) { onSelect(tab.tabId, tab.threadId) },
            ) {
                Box(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = tab.title,
                        style = MaterialTheme.typography.labelMedium,
                        color = if (selected) colors.onPrimary else colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
private fun GoatBotTranscript(
    state: GoatBotFullUiState,
    botName: String,
    focusedEntryId: String?,
    onLoadOlderHistory: () -> Unit,
    onOpenArtifact: ((String, Int?) -> Unit)?,
    onAnswer: (String, Int) -> Unit,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
) {
    val listState = rememberLazyListState()
    val hasMoreHistory = state.snapshot?.hasMoreHistory == true
    var prevFirstKey by remember { mutableStateOf<String?>(null) }
    var prevLastKey by remember { mutableStateOf<String?>(null) }
    var prevRowCount by remember { mutableIntStateOf(0) }
    var initialScrollSettled by remember { mutableStateOf(false) }

    // Anchor to newest message on initial mount, preserve scroll anchor when older rows prepend at index 0,
    // and auto-scroll when a new message appends at the bottom.
    LaunchedEffect(state.rows.firstOrNull()?.key, state.rows.lastOrNull()?.key, state.rows.size) {
        val firstKey = state.rows.firstOrNull()?.key
        val lastKey = state.rows.lastOrNull()?.key
        val addedCount = state.rows.size - prevRowCount
        val prependedOlder = prevFirstKey != null && firstKey != prevFirstKey && lastKey == prevLastKey && addedCount > 0
        if (prependedOlder) {
            val anchorIdx = (listState.firstVisibleItemIndex + addedCount).coerceIn(0, state.rows.lastIndex.coerceAtLeast(0))
            listState.scrollToItem(anchorIdx, listState.firstVisibleItemScrollOffset)
        } else if (lastKey != prevLastKey && state.rows.isNotEmpty() && focusedEntryId == null) {
            listState.scrollToItem(state.rows.lastIndex)
        }
        prevFirstKey = firstKey
        prevLastKey = lastKey
        prevRowCount = state.rows.size
        if (state.rows.isNotEmpty()) initialScrollSettled = true
    }

    val nearTop by remember(listState) {
        derivedStateOf { listState.layoutInfo.totalItemsCount > 0 && listState.firstVisibleItemIndex <= 1 }
    }
    LaunchedEffect(initialScrollSettled, nearTop, hasMoreHistory, state.isLoadingOlderHistory, state.rows.firstOrNull()?.key) {
        if (initialScrollSettled && nearTop && hasMoreHistory && !state.isLoadingOlderHistory) {
            onLoadOlderHistory()
        }
    }

    LaunchedEffect(focusedEntryId) {
        if (focusedEntryId != null) {
            val matchRow = state.rows.indexOfFirst { row ->
                row is GoatBotChatRow.Item && row.entry.id == focusedEntryId
            }
            if (matchRow >= 0) listState.scrollToItem(matchRow)
        }
    }
    val canAnswer = state.snapshot?.isOnline == true
    LazyColumn(
        state = listState,
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
    ) {
        items(items = state.rows, key = { it.key }) { row ->
            when (row) {
                is GoatBotChatRow.DayStamp -> GoatBotDayStampRow(row.label)
                is GoatBotChatRow.Item -> {
                    val top = if (
                        row.position == GoatBotGroupPosition.FIRST ||
                        row.position == GoatBotGroupPosition.SINGLE
                    ) {
                        16.dp
                    } else {
                        4.dp
                    }
                    Column(modifier = Modifier.fillMaxWidth().padding(top = top)) {
                        GoatBotEntryBody(
                            entry = row.entry,
                            position = row.position,
                            showReceipt = row.showReceipt,
                            botName = botName,
                            canAnswer = canAnswer,
                            state = state,
                            onOpenArtifact = onOpenArtifact,
                            onAnswer = onAnswer,
                            onRespond = onRespond,
                            onResolve = onResolve,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun GoatBotEntryBody(
    entry: GoatBotEntry,
    position: GoatBotGroupPosition,
    showReceipt: Boolean,
    botName: String,
    canAnswer: Boolean,
    state: GoatBotFullUiState,
    onOpenArtifact: ((String, Int?) -> Unit)?,
    onAnswer: (String, Int) -> Unit,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
) {
    when (entry) {
        is GoatBotEntry.User -> GoatBotUserBubble(entry = entry, botName = botName, showReceipt = showReceipt)
        is GoatBotEntry.Bot -> {
            if (entry.text.isNotBlank()) {
                GoatBotProseRow(
                    text = entry.text,
                    botName = botName,
                    tone = entry.tone,
                    proactive = entry.proactive,
                    position = position,
                )
            }
            if (entry.options.isNotEmpty()) {
                GoatBotQuestionCard(
                    entry = entry,
                    canAnswer = canAnswer && entry.id !in state.answeringMessageIds,
                    onAnswer = { index -> onAnswer(entry.id, index) },
                )
            }
        }
        is GoatBotEntry.Approval -> GoatBotApprovalCard(
            entry = entry,
            respondingApprovalId = state.respondingApprovalId,
            closed = entry.request.requestId in state.closedApprovalIds,
            onRespond = { optionId -> onRespond(entry.request.requestId, optionId) },
        )
        is GoatBotEntry.Proposal -> GoatBotProposalCard(
            proposal = entry.proposal,
            settled = state.settledProposals[entry.proposal.proposalId],
            saving = entry.proposal.proposalId in state.savingProposalIds,
            nowMillis = state.nowMillis,
            onResolve = { accept -> onResolve(entry.proposal.proposalId, accept) },
        )
        is GoatBotEntry.Artifact -> GoatBotArtifactRow(
            title = entry.displayTitle,
            version = entry.version,
            onClick = onOpenArtifact?.let { open -> { open(entry.artifactId, entry.version) } },
        )
        is GoatBotEntry.Event -> GoatBotEventRow(entry.text)
    }
}
