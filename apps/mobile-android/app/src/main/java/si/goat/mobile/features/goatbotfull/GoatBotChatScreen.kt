package si.goat.mobile.features.goatbotfull

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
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
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.History
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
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
    /** True when hosted inside [si.goat.mobile.navigation.GoatNavigationHost]; standalone callers get a no-op fallback navigator for Markdown links. */
    useAmbientNavigator: Boolean = false,
) {
    if (useAmbientNavigator) {
        GoatBotChatScreenContent(
            viewModel = viewModel,
            modifier = modifier,
            onBack = onBack,
            onOpenArtifact = onOpenArtifact,
            onEditBot = onEditBot,
            onCustomize = onCustomize,
            onRoutineEdit = onRoutineEdit,
            onPairComputer = onPairComputer,
            canOpenThread = canOpenThread,
            onOpenThread = onOpenThread,
        )
    } else {
        val fallbackNavigator = remember { GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()) }
        CompositionLocalProvider(LocalGoatNavigator provides fallbackNavigator) {
            GoatBotChatScreenContent(
                viewModel = viewModel,
                modifier = modifier,
                onBack = onBack,
                onOpenArtifact = onOpenArtifact,
                onEditBot = onEditBot,
                onCustomize = onCustomize,
                onRoutineEdit = onRoutineEdit,
                onPairComputer = onPairComputer,
                canOpenThread = canOpenThread,
                onOpenThread = onOpenThread,
            )
        }
    }
}

@Composable
private fun GoatBotChatScreenContent(
    viewModel: GoatBotFullViewModel,
    modifier: Modifier,
    onBack: () -> Unit,
    onOpenArtifact: ((artifactId: String, version: Int?) -> Unit)?,
    onEditBot: (() -> Unit)?,
    onCustomize: (() -> Unit)?,
    onRoutineEdit: (() -> Unit)?,
    onPairComputer: (() -> Unit)?,
    canOpenThread: (environmentId: String, threadId: String) -> Boolean,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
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
            avatar = snapshot?.avatar.orEmpty(),
            avatarColor = snapshot?.avatarColor,
            avatarImageUrl = snapshot?.avatarImageUrl,
            avatarCrop = snapshot?.avatarCrop,
            loadAvatarImage = viewModel::loadAvatarImage,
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
        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            if (state.rows.isEmpty()) {
                GoatBotEmptyChat(
                    state = state,
                    botName = botName,
                    onSelectStarter = { draft -> viewModel.tryApplyDraft(draft, showOccupiedAlert = false) },
                    onRetry = viewModel::load,
                    loadAvatarImage = viewModel::loadAvatarImage,
                )
            } else {
                GoatBotTranscript(
                    state = state,
                    botName = botName,
                    focusedEntryId = selectedMatchEntryId,
                    loadAvatarImage = viewModel::loadAvatarImage,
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
    avatar: String,
    avatarColor: String?,
    avatarImageUrl: String?,
    avatarCrop: String?,
    loadAvatarImage: (suspend (String) -> ByteArray?)?,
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
        Row(
            modifier = Modifier.weight(1f),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Box(
                modifier = Modifier
                    .weight(1f, fill = false)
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
                        GoatBotFaceMark(
                            size = 26.dp,
                            botName = botName,
                            isMember = isMember,
                            avatar = avatar,
                            avatarColor = avatarColor,
                            avatarImageUrl = avatarImageUrl,
                            avatarCrop = avatarCrop,
                            loadAvatarImage = loadAvatarImage,
                        )
                        Text(
                            text = botName,
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.SemiBold,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.widthIn(max = 188.dp),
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
        }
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

@Composable
private fun GoatBotTranscript(
    state: GoatBotFullUiState,
    botName: String,
    focusedEntryId: String?,
    loadAvatarImage: (suspend (String) -> ByteArray?)?,
    onOpenArtifact: ((String, Int?) -> Unit)?,
    onAnswer: (String, Int) -> Unit,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
) {
    val listState = rememberLazyListState()
    LaunchedEffect(state.rows.lastOrNull()?.key) {
        val last = state.rows.lastIndex
        if (last >= 0 && focusedEntryId == null) listState.scrollToItem(last)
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
                            loadAvatarImage = loadAvatarImage,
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
    loadAvatarImage: (suspend (String) -> ByteArray?)?,
    onOpenArtifact: ((String, Int?) -> Unit)?,
    onAnswer: (String, Int) -> Unit,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
) {
    when (entry) {
        is GoatBotEntry.User -> GoatBotUserBubble(entry = entry, botName = botName, showReceipt = showReceipt)
        is GoatBotEntry.Bot -> {
            if (entry.text.isNotBlank()) {
                val snap = state.snapshot
                GoatBotProseRow(
                    text = entry.text,
                    botName = botName,
                    tone = entry.tone,
                    proactive = entry.proactive,
                    position = position,
                    isMember = snap?.isMember == true,
                    avatar = snap?.avatar.orEmpty(),
                    avatarColor = snap?.avatarColor,
                    avatarImageUrl = snap?.avatarImageUrl,
                    avatarCrop = snap?.avatarCrop,
                    loadAvatarImage = loadAvatarImage,
                    visualScopeId = "goat-bot:${entry.id}",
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
