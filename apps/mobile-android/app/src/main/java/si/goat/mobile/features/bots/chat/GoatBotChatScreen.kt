package si.goat.mobile.features.bots.chat

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.Close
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
import androidx.compose.runtime.key
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.zIndex
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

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
    /** Opens Connected computers / Machines settings over the chat; null when unregistered. */
    onManageComputers: (() -> Unit)? = null,
    /** Whether a followed thread or task work thread can be drawn on the navigator. */
    canOpenThread: (environmentId: String, threadId: String) -> Boolean = { _, _ -> false },
    /** Opens a followed thread or task work thread; null when Thread is unregistered. */
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)? = null,
    /** True when hosted inside [si.goat.mobile.navigation.GoatNavigationHost]; standalone callers get a no-op fallback navigator for Markdown links. */
    useAmbientNavigator: Boolean = false,
    /** Rich content scope for inline images, LiveHTML, and GenUI actions inside GOAT Bot replies (`S5-05`). */
    richContentScope: RichContentScope? = null,
) {
    val body: @Composable () -> Unit = {
        GoatBotChatScreenContent(
            viewModel = viewModel,
            modifier = modifier,
            onBack = onBack,
            onOpenArtifact = onOpenArtifact,
            onEditBot = onEditBot,
            onCustomize = onCustomize,
            onRoutineEdit = onRoutineEdit,
            onPairComputer = onPairComputer,
            onManageComputers = onManageComputers,
            canOpenThread = canOpenThread,
            onOpenThread = onOpenThread,
        )
    }
    val wrappedBody: @Composable () -> Unit = {
        if (richContentScope != null) {
            ProvideRichContent(richContentScope) { body() }
        } else {
            body()
        }
    }
    if (useAmbientNavigator) {
        wrappedBody()
    } else {
        val fallbackNavigator = remember { GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()) }
        CompositionLocalProvider(LocalGoatNavigator provides fallbackNavigator) {
            wrappedBody()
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
    onManageComputers: (() -> Unit)?,
    canOpenThread: (environmentId: String, threadId: String) -> Boolean,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val transcript by viewModel.transcriptState.collectAsStateWithLifecycle()
    val avatarLoader: suspend (String) -> ByteArray? = remember(viewModel) { { url -> viewModel.loadAvatarImage(url) } }
    var pendingHomeNavigation by remember { mutableStateOf<(() -> Unit)?>(null) }
    val navigateAfterClosingHomeSheet: (() -> Unit) -> Unit = remember(viewModel) {
        { action ->
            pendingHomeNavigation = action
            viewModel.closeHomeSheet()
        }
    }
    LaunchedEffect(pendingHomeNavigation, state.homeSheetOpen) {
        val action = pendingHomeNavigation
        if (action != null && !state.homeSheetOpen) {
            pendingHomeNavigation = null
            action()
        }
    }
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
            loadAvatarImage = avatarLoader,
            onDismiss = {
                pendingHomeNavigation = null
                viewModel.closeHomeSheet()
            },
            onEditBot = if (headerVis.showEditBot) {
                { navigateAfterClosingHomeSheet { onEditBot?.invoke() } }
            } else {
                null
            },
            onRoutineEdit = onRoutineEdit?.let { act ->
                { navigateAfterClosingHomeSheet(act) }
            },
            onNewRoutine = if (canDraftRoutine) viewModel::requestNewRoutineDraft else null,
            onCustomize = onCustomize?.let { act ->
                { navigateAfterClosingHomeSheet(act) }
            },
            onPairComputer = onPairComputer?.let { act ->
                { navigateAfterClosingHomeSheet(act) }
            },
            onManageComputers = onManageComputers?.let { act ->
                { navigateAfterClosingHomeSheet(act) }
            },
            canOpenThread = canOpenThread,
            onOpenThread = onOpenThread?.let { open ->
                { envId, threadId ->
                    navigateAfterClosingHomeSheet { open(envId, threadId) }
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
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .zIndex(1f)
                .background(colors.screen)
                .testTag("goat-bot-header-backdrop"),
        ) {
            GoatBotChatHeader(
                botId = snapshot?.botId,
                botName = botName,
                isMember = snapshot?.isMember == true,
                avatar = snapshot?.avatar.orEmpty(),
                avatarColor = snapshot?.avatarColor,
                avatarImageUrl = snapshot?.avatarImageUrl,
                avatarCrop = snapshot?.avatarCrop,
                loadAvatarImage = avatarLoader,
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
                    canClose = snapshot?.chatTabsSupported == true,
                    onSelect = viewModel::selectChatTab,
                    onCloseTab = viewModel::closeChatTab,
                )
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        }
        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            if (!transcript.hasAnyRows) {
                GoatBotEmptyChat(
                    state = state,
                    botName = botName,
                    onSelectStarter = { draft -> viewModel.tryApplyDraft(draft, showOccupiedAlert = false) },
                    onRetry = viewModel::load,
                    loadAvatarImage = avatarLoader,
                )
            } else {
                key(snapshot?.activeChatTabId ?: snapshot?.activeThreadId ?: "main") {
                    GoatBotTranscript(
                        transcript = transcript,
                        streamingFlow = viewModel.streamingEntry,
                        botName = botName,
                        focusedEntryId = selectedMatchEntryId,
                        onLoadOlderHistory = viewModel::loadOlderHistory,
                        loadAvatarImage = avatarLoader,
                        onOpenArtifact = onOpenArtifact,
                        onAnswer = viewModel::answerQuestion,
                        onRespond = viewModel::respondToApproval,
                        onResolve = viewModel::resolveProposal,
                        onRetryMessage = viewModel::retryMessage,
                        onEditMessage = viewModel::editFailedMessage,
                        onDiscardMessage = viewModel::discardMessage,
                    )
                }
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
        GoatBotLiveStatusFooter(
            state = state,
            botName = botName,
            canOpenThread = canOpenThread,
            onOpenThread = onOpenThread,
            onOpenWorkSheet = {
                viewModel.selectHomeTab(GoatBotHomeTab.HOME)
                viewModel.openHomeSheet()
            },
        )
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
    botId: String?,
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
                contentDescription = stringResource(R.string.library_rn_d894f6cb29f7a3ea),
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
                            botId = botId,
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
                    contentDescription = stringResource(R.string.w11f_find_in_chat),
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
    }
}

/** Horizontally scrollable chat-tab switcher supporting >32 bot chat tabs with zero client cap and close affordance (`S3-04`). */
@Composable
internal fun GoatBotChatTabStrip(
    tabs: List<GoatBotChatTab>,
    activeTabId: String?,
    switching: Boolean,
    canClose: Boolean = false,
    onSelect: (tabId: String, threadId: String) -> Unit,
    onCloseTab: ((threadId: String) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val primaryThreadId = tabs.firstOrNull()?.threadId
    LazyRow(
        modifier = modifier.fillMaxWidth().padding(vertical = 4.dp),
        contentPadding = PaddingValues(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        items(items = tabs, key = { it.tabId }) { tab ->
            val selected = tab.tabId == activeTabId
            val closeable = canClose && onCloseTab != null && tab.threadId != primaryThreadId
            Surface(
                shape = CircleShape,
                color = if (selected) colors.primary else colors.groupedCard,
                modifier = Modifier
                    .heightIn(min = 32.dp)
                    .clickable(enabled = !switching, role = Role.Tab) { onSelect(tab.tabId, tab.threadId) },
            ) {
                Row(
                    modifier = Modifier.padding(
                        start = 12.dp,
                        end = if (closeable) 6.dp else 12.dp,
                        top = 6.dp,
                        bottom = 6.dp,
                    ),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = tab.title,
                        style = MaterialTheme.typography.labelMedium,
                        color = if (selected) colors.onPrimary else colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (closeable) {
                        Box(
                            modifier = Modifier
                                .size(20.dp)
                                .clickable(enabled = !switching, role = Role.Button) {
                                    onCloseTab?.invoke(tab.threadId)
                                }
                                .semantics { contentDescription = "Close ${tab.title}" },
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Close,
                                contentDescription = null,
                                tint = if (selected) colors.onPrimary else colors.foregroundMuted,
                                modifier = Modifier.size(14.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun GoatBotTranscript(
    transcript: GoatBotTranscriptState,
    streamingFlow: StateFlow<GoatBotEntry.Bot?>,
    botName: String,
    focusedEntryId: String?,
    onLoadOlderHistory: () -> Unit,
    loadAvatarImage: (suspend (String) -> ByteArray?)?,
    onOpenArtifact: ((String, Int?) -> Unit)?,
    onAnswer: (String, Int) -> Unit,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
    onRetryMessage: (String) -> Unit,
    onEditMessage: (String) -> Unit,
    onDiscardMessage: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val listState = rememberLazyListState()
    val rows = transcript.settledRows
    val keyedReversed = remember(rows) { deduplicateBotRowKeys(rows.asReversed()) }
    val bodyState = remember(transcript, botName) { transcript.toEntryBodyState(botName) }
    var prevTailKey by remember { mutableStateOf<String?>(null) }
    var lastRequestedOlderKey by remember { mutableStateOf<String?>(null) }

    val oldestKey = rows.firstOrNull()?.key
    val tailKey = transcript.streamingId ?: rows.lastOrNull()?.key
    LaunchedEffect(tailKey) {
        if (prevTailKey != null && tailKey != prevTailKey && focusedEntryId == null && listState.firstVisibleItemIndex <= 1) {
            listState.scrollToItem(0)
        }
        prevTailKey = tailKey
    }

    val nearTop by remember(listState) {
        derivedStateOf {
            val info = listState.layoutInfo
            val total = info.totalItemsCount
            val lastVisible = info.visibleItemsInfo.lastOrNull()?.index ?: -1
            total > 0 && lastVisible >= (total - 2).coerceAtLeast(0) &&
                (listState.firstVisibleItemIndex > 0 || info.visibleItemsInfo.size >= total)
        }
    }
    LaunchedEffect(nearTop) {
        if (!nearTop) lastRequestedOlderKey = null
    }
    LaunchedEffect(nearTop, transcript.hasMoreHistory, oldestKey) {
        if (
            nearTop &&
            transcript.hasMoreHistory &&
            !transcript.isLoadingOlderHistory &&
            oldestKey != null &&
            oldestKey != lastRequestedOlderKey
        ) {
            lastRequestedOlderKey = oldestKey
            onLoadOlderHistory()
        }
    }

    LaunchedEffect(focusedEntryId) {
        if (focusedEntryId != null) {
            if (transcript.hasStreaming && transcript.streamingId == focusedEntryId) {
                listState.scrollToItem(0)
            } else {
                val matchIdx = keyedReversed.indexOfFirst { (_, row) ->
                    row is GoatBotChatRow.Item && row.entry.id == focusedEntryId
                }
                if (matchIdx >= 0) {
                    listState.scrollToItem(matchIdx + if (transcript.hasStreaming) 1 else 0)
                }
            }
        }
    }
    LazyColumn(
        state = listState,
        reverseLayout = true,
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
    ) {
        if (transcript.hasStreaming) {
            item(key = transcript.streamingId ?: "streaming-tail") {
                GoatBotStreamingTailRow(
                    streamingFlow = streamingFlow, botName = botName, canAnswer = transcript.canAnswer,
                    bodyState = bodyState, loadAvatarImage = loadAvatarImage, onOpenArtifact = onOpenArtifact,
                    onAnswer = onAnswer, onRespond = onRespond, onResolve = onResolve,
                    onRetryMessage = onRetryMessage, onEditMessage = onEditMessage, onDiscardMessage = onDiscardMessage,
                )
            }
        }
        items(items = keyedReversed, key = { it.first }) { (_, row) ->
            when (row) {
                is GoatBotChatRow.DayStamp -> GoatBotDayStampRow(row.label)
                is GoatBotChatRow.Item -> {
                    val top = if (row.position == GoatBotGroupPosition.FIRST || row.position == GoatBotGroupPosition.SINGLE) 16.dp else 4.dp
                    Column(modifier = Modifier.fillMaxWidth().padding(top = top)) {
                        GoatBotEntryBody(
                            entry = row.entry, position = row.position, showReceipt = row.showReceipt,
                            botName = botName, canAnswer = transcript.canAnswer, state = bodyState,
                            loadAvatarImage = loadAvatarImage, onOpenArtifact = onOpenArtifact,
                            onAnswer = onAnswer, onRespond = onRespond, onResolve = onResolve,
                            onRetryMessage = onRetryMessage, onEditMessage = onEditMessage, onDiscardMessage = onDiscardMessage,
                        )
                    }
                }
            }
        }
        if (transcript.isLoadingOlderHistory) {
            item(key = "loading-older-history") {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(vertical = 10.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    CircularProgressIndicator(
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
    botName: String,
    canAnswer: Boolean,
    bodyState: GoatBotFullUiState,
    loadAvatarImage: (suspend (String) -> ByteArray?)?,
    onOpenArtifact: ((String, Int?) -> Unit)?,
    onAnswer: (String, Int) -> Unit,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
    onRetryMessage: (String) -> Unit,
    onEditMessage: (String) -> Unit,
    onDiscardMessage: (String) -> Unit,
) {
    val entry by streamingFlow.collectAsStateWithLifecycle()
    val current = entry ?: return
    Column(modifier = Modifier.fillMaxWidth().padding(top = 16.dp)) {
        GoatBotEntryBody(
            entry = current, position = GoatBotGroupPosition.SINGLE, showReceipt = false,
            botName = botName, canAnswer = canAnswer, state = bodyState,
            loadAvatarImage = loadAvatarImage, onOpenArtifact = onOpenArtifact,
            onAnswer = onAnswer, onRespond = onRespond, onResolve = onResolve,
            onRetryMessage = onRetryMessage, onEditMessage = onEditMessage, onDiscardMessage = onDiscardMessage,
        )
    }
}
