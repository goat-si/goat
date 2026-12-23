package si.goat.mobile.features.bots.chat

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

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
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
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
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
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
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.editor.MemberBotEditorSheet
import si.goat.mobile.features.bots.pool.BotPoolFailoverBanner
import si.goat.mobile.features.bots.proactive.BotProactiveBriefing
import si.goat.mobile.features.bots.work.BotBoardHandoffDialog
import si.goat.mobile.features.bots.work.BotChildApprovalsDock
import si.goat.mobile.features.bots.work.BotHandoffWorker
import si.goat.mobile.features.bots.work.BotQueuedSendNow
import si.goat.mobile.features.bots.work.BotStallDockHost
import si.goat.mobile.features.bots.work.LocalBotBoardHandoffOpener
import si.goat.mobile.features.bots.work.LocalBotWorkController
import si.goat.mobile.features.bots.work.rememberBotWorkController
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.features.voice.live.LiveVoiceCallEntry
import si.goat.mobile.features.voice.live.rememberLiveVoiceCallExpanded
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.ProvideBotLinks
import si.goat.mobile.features.bots.work.BotRequestDock
import si.goat.mobile.features.bots.work.ProvideBotChatRequests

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
    /** Opens the main bot's settings page from Home. A member bot opens its own editor here instead. */
    onCustomize: (() -> Unit)? = null,
    /** Opens Pair a computer from Home Suggested (`SettingsEnvironmentNew`); null when unregistered. */
    onRoutineEdit: (() -> Unit)? = null,
    onPairComputer: (() -> Unit)? = null,
    /** Opens Connected computers / Machines settings over the chat; null when unregistered. */
    onManageComputers: (() -> Unit)? = null,
    /** Opens Settings > Channels over the chat; null when unregistered. */
    onOpenChannels: (() -> Unit)? = null,
    /** Whether a followed thread or task work thread can be drawn on the navigator. */
    canOpenThread: (environmentId: String, threadId: String) -> Boolean = { _, _ -> false },
    /** Opens a followed thread or task work thread; null when Thread is unregistered. */
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)? = null,
    /** True when hosted inside [si.goat.mobile.navigation.GoatNavigationHost]; standalone callers get a no-op fallback navigator for Markdown links. */
    useAmbientNavigator: Boolean = false,
    /** Rich content scope for inline images, LiveHTML, and GenUI actions inside GOAT Bot replies (`S5-05`). */
    richContentScope: RichContentScope? = null,
    /** Voice dictation transcriber for [GoatBotComposerBar] (`S1-04`). */
    voiceTranscriber: VoiceTranscriber? = null,
    /** Opens the app's live call for this bot, enabling empty-draft hands-free voice (`S1-04`). */
    liveVoiceEntry: LiveVoiceCallEntry? = null,
    /** Host presence client notified when this bot chat enters/leaves foreground (`S1-01`). */
    presenceClient: ClientPresenceClient? = null,
    /** Biometric check a typed "yes" passes before it approves a card; without it only the card approves. */
    approvalAuthorizer: M4CBiometricAuthorizer? = null,
) {
    val body: @Composable () -> Unit = {
        GoatBotChatScreenContent(
            viewModel = viewModel,
            modifier = modifier,
            onBack = onBack,
            onOpenArtifact = onOpenArtifact,
            onCustomize = onCustomize,
            onRoutineEdit = onRoutineEdit,
            onPairComputer = onPairComputer,
            onManageComputers = onManageComputers,
            onOpenChannels = onOpenChannels,
            canOpenThread = canOpenThread,
            onOpenThread = onOpenThread,
            voiceTranscriber = voiceTranscriber,
            liveVoiceEntry = liveVoiceEntry,
            presenceClient = presenceClient,
            approvalAuthorizer = approvalAuthorizer,
        )
    }
    val wrappedBody: @Composable () -> Unit = {
        if (richContentScope != null) {
            ProvideRichContent(richContentScope) { ProvideBotLinks(viewModel) { ProvideBotChatRequests(viewModel, body) } }
        } else {
            ProvideBotLinks(viewModel, body)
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun GoatBotChatScreenContent(
    viewModel: GoatBotFullViewModel,
    modifier: Modifier,
    onBack: () -> Unit,
    onOpenArtifact: ((artifactId: String, version: Int?) -> Unit)?,
    onCustomize: (() -> Unit)?,
    onRoutineEdit: (() -> Unit)?,
    onPairComputer: (() -> Unit)?,
    onManageComputers: (() -> Unit)?,
    onOpenChannels: (() -> Unit)?,
    canOpenThread: (environmentId: String, threadId: String) -> Boolean,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
    voiceTranscriber: VoiceTranscriber?,
    liveVoiceEntry: LiveVoiceCallEntry?,
    presenceClient: ClientPresenceClient?,
    approvalAuthorizer: M4CBiometricAuthorizer?,
) {
    val colors = GoatTheme.colors
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val transcript by viewModel.transcriptState.collectAsStateWithLifecycle()
    val avatarLoader: suspend (String) -> ByteArray? = remember(viewModel) { { url -> viewModel.loadAvatarImage(url) } }
    val stepsOpenState = remember { GoatBotStepsOpenState() }
    val liveVoiceOpen = rememberLiveVoiceCallExpanded()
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
    val snapshot = state.snapshot
    val botName = snapshot?.botName?.takeIf { it.isNotBlank() } ?: "GOAT Bot"
    var editingBot by remember(snapshot?.environmentId, snapshot?.botId) { mutableStateOf(false) }
    val headerVis = GoatBotHeaderVisibility.resolve(snapshot, hasEditBotDestination = GoatBotHomeTargets.canEditBot(snapshot))
    val customize = if (headerVis.showEditBot) ({ editingBot = true }) else onCustomize
    val selectedMatchEntryId = state.focusedFindMatch?.entryId ?: state.findMatchEntryIds.getOrNull(state.findSelectedIndex)
    val conversationKey = "${snapshot?.environmentId.orEmpty()}:${snapshot?.activeChatTabId ?: snapshot?.activeThreadId ?: "main"}"

    // S1-01: Suppress foreground pushes & unread badges while this bot chat is foreground & uncovered.
    val lifecycleResumed = rememberGoatBotLifecycleResumed()
    val isReadingOnScreen = lifecycleResumed && !state.homeSheetOpen && !liveVoiceOpen
    GoatBotOnScreenEffect(
        visible = !state.homeSheetOpen && !liveVoiceOpen,
        environmentId = snapshot?.environmentId,
        threadId = snapshot?.activeThreadId,
        presenceClient = presenceClient,
        resumed = lifecycleResumed,
    )
    // The app stops following a thread that something covered. The live service follows it again on this call.
    LaunchedEffect(viewModel, isReadingOnScreen, snapshot?.activeThreadId) {
        if (isReadingOnScreen) viewModel.service.refreshFromLocalState()
    }

    val canDraftRoutine = snapshot?.isOnline == true &&
        snapshot.refusedBy == null &&
        snapshot.availability == GoatBotAvailability.READY

    val botWork = rememberBotWorkController(snapshot?.environmentId, snapshot?.botId)
    var handoffWorker by remember(snapshot?.environmentId, snapshot?.botId) { mutableStateOf<BotHandoffWorker?>(null) }
    handoffWorker?.let { worker ->
        BotBoardHandoffDialog(
            worker = worker,
            snapshot = snapshot,
            onClose = { handoffWorker = null },
            onOpenThread = { envId, threadId ->
                if (canOpenThread(envId, threadId)) {
                    handoffWorker = null
                    onOpenThread?.invoke(envId, threadId)
                }
            },
        )
    }

    if (editingBot && snapshot != null) {
        MemberBotEditorSheet(snapshot = snapshot, onClose = { editingBot = false }, onSaved = viewModel::load)
    }

    if (state.homeSheetOpen) CompositionLocalProvider(
        LocalBotWorkController provides botWork,
        LocalBotBoardHandoffOpener provides { worker -> navigateAfterClosingHomeSheet { handoffWorker = worker } },
    ) {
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
                { navigateAfterClosingHomeSheet { editingBot = true } }
            } else {
                null
            },
            onRoutineEdit = onRoutineEdit?.let { act ->
                { navigateAfterClosingHomeSheet(act) }
            },
            onNewRoutine = if (canDraftRoutine) viewModel::requestNewRoutineDraft else null,
            onCustomize = customize?.let { act ->
                { navigateAfterClosingHomeSheet(act) }
            },
            onPairComputer = onPairComputer?.let { act ->
                { navigateAfterClosingHomeSheet(act) }
            },
            onManageComputers = onManageComputers?.let { act ->
                { navigateAfterClosingHomeSheet(act) }
            },
            onOpenChannels = onOpenChannels?.let { act ->
                { navigateAfterClosingHomeSheet(act) }
            },
            canOpenThread = canOpenThread,
            onOpenThread = onOpenThread?.let { open ->
                { envId, threadId ->
                    navigateAfterClosingHomeSheet { open(envId, threadId) }
                }
            },
            onOpenArtifact = onOpenArtifact?.let { opener ->
                { artId, ver ->
                    navigateAfterClosingHomeSheet { opener(artId, ver) }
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
                val findEntries = remember(snapshot) {
                    GoatBotFindMatches.toFindEntries(GoatBotCleanView.filterEntries(snapshot))
                }
                GoatBotFindBar(
                    entries = findEntries,
                    query = state.findQuery,
                    openId = state.findOpenId,
                    hasOlderHistory = snapshot?.hasMoreHistory == true,
                    isLoadingOlder = state.isLoadingOlderHistory,
                    onQueryChange = viewModel::updateFindQuery,
                    onRevealMatch = viewModel::revealFindMatch,
                    onLoadOlder = if (snapshot?.hasMoreHistory == true) viewModel::loadOlderHistory else null,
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
        BotPoolFailoverBanner(snapshot)
        BotProactiveBriefing(snapshot, viewModel.proactive, lifecycleResumed, onOpenThread)
        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            if (!transcript.hasAnyRows) {
                PullToRefreshBox(
                    isRefreshing = state.isRefreshing,
                    onRefresh = viewModel::pullRefresh,
                    modifier = Modifier.fillMaxSize().testTag("goat-bot-chat-ptr"),
                ) {
                    GoatBotEmptyChat(
                        state = state,
                        botName = botName,
                        onSelectStarter = { draft -> viewModel.tryApplyDraft(draft, showOccupiedAlert = false) },
                        onRetry = viewModel::load,
                        loadAvatarImage = avatarLoader,
                    )
                }
            } else {
                key(conversationKey) {
                    GoatBotTranscript(
                        transcript = transcript,
                        streamingFlow = viewModel.streamingEntry,
                        botName = botName,
                        focusedEntryId = selectedMatchEntryId,
                        onLoadOlderHistory = viewModel::loadOlderHistory,
                        loadAvatarImage = avatarLoader,
                        onOpenArtifact = onOpenArtifact,
                        onAnswer = viewModel::answerQuestion,
                        onAnswerFreeform = viewModel::answerQuestionFreeform,
                        onRespond = viewModel::respondToApproval,
                        onResolve = viewModel::resolveProposal,
                        onRetryMessage = viewModel::retryMessage,
                        onEditMessage = viewModel::editFailedMessage,
                        onDiscardMessage = viewModel::discardMessage,
                        onQuoteMessage = viewModel::quoteMessage,
                        onCopyFeedback = viewModel::showStatusFeedback,
                        onActionError = viewModel::showActionError,
                        onRecordVisit = viewModel::recordConversationVisit,
                        stepsOpenState = stepsOpenState,
                        conversationKey = conversationKey,
                        isReadingOnScreen = isReadingOnScreen,
                        sendGeneration = state.sendGeneration,
                        isRefreshing = state.isRefreshing,
                        onRefresh = viewModel::pullRefresh,
                        focusedFindMatch = state.focusedFindMatch,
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
        snapshot?.deferredModelSwitch?.let { deferred ->
            GoatBotDeferredSwitchBanner(
                deferred = deferred,
                mayStop = canDraftRoutine,
                stopping = state.isStoppingRun,
                onSwitchNow = viewModel::switchModelNow,
            )
        }
        BotChildApprovalsDock(snapshot, approvalAuthorizer, canOpenThread, onOpenThread)
        BotRequestDock()
        BotStallDockHost(
            botWork,
            onOpenTask = onOpenThread?.let { open ->
                { item ->
                    val worker = LiveGoatBotFullSupport.stripRawThreadId(item.workerThreadId)
                    snapshot?.environmentId?.takeIf { canOpenThread(it, worker) }?.let { open(it, worker) }
                }
            },
        )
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
        GoatBotStopFeedback(state, onStopAgain = viewModel::stopActiveRun)
        BotQueuedSendNow(snapshot)
        GoatBotComposerBar(
            state = state,
            botName = botName,
            viewModel = viewModel,
            voiceTranscriber = voiceTranscriber,
            onStartLiveVoice = liveVoiceEntry?.let { entry -> entry::open },
            isFocused = !state.homeSheetOpen && !liveVoiceOpen,
            approvalAuthorizer = approvalAuthorizer,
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
