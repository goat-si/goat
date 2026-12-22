package si.goat.mobile.features.liveview.overlay

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.adaptive.threadChipClipHtml
import si.goat.mobile.features.adaptive.threadChipReference
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.liveview.remotebrowser.AutomationFeedEntry
import si.goat.mobile.features.liveview.remotebrowser.AutomationStripViewModel
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserAutomationStrip
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserUiState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.board.ThreadBoardSheet
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import si.goat.mobile.features.threads.find.ConversationFindBar
import si.goat.mobile.features.threads.find.ConversationFindSurface
import si.goat.mobile.features.threads.find.FIND_THREAD_PLACEHOLDER
import si.goat.mobile.features.voice.LocalGlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoiceInputBar
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator

private val EMPTY_BROWSER_TABS: StateFlow<List<Wave11FBrowserTab>> = MutableStateFlow(emptyList())
private val EMPTY_AUTOMATION_FEED: StateFlow<List<AutomationFeedEntry>> = MutableStateFlow(emptyList())
private val EMPTY_BOARD: StateFlow<Wave11FBoardBinding?> = MutableStateFlow(null)
private val EMPTY_DEVICES: StateFlow<List<DevicePreview>?> = MutableStateFlow(null)

/**
 * Thread-scoped state holder connecting `ThreadDetailScreen` to the Wave 11F surfaces (automation
 * strip, floating browser cards, preview chips, Conversation Find, dictation, and Board sheet).
 */
@Stable
class Wave11FThreadSurfaces(
    val services: Wave11FServices,
    val environmentId: String,
    val threadId: String,
    /** The transcriber dictation may use, gated by [wave11fDictationTranscriber]; null shows no dictation entry. */
    val dictationTranscriber: VoiceTranscriber? = null,
    val coreClient: GoatCoreClient? = null,
) {
    val threadRef: GoatThreadRef get() = GoatThreadRef(environmentId, threadId)

    internal val scopedThreadKey: String
        get() {
            if (environmentId.isNotBlank() && !threadId.contains("::")) {
                return coreClient?.threadKey(environmentId, threadId)
                    ?: HostScopedThreadId.format(environmentId, threadId)
            }
            return threadId
        }

    val browserTabs: StateFlow<List<Wave11FBrowserTab>> =
        services.thread?.browserTabs(environmentId, threadId) ?: EMPTY_BROWSER_TABS

    val automationFeed: StateFlow<List<AutomationFeedEntry>> =
        services.thread?.automationFeed(environmentId, threadId) ?: EMPTY_AUTOMATION_FEED

    val board: StateFlow<Wave11FBoardBinding?> =
        services.thread?.board(environmentId, threadId) ?: EMPTY_BOARD

    val devicePreviewDevices: StateFlow<List<DevicePreview>?> =
        services.devicePreviewSource?.devices ?: EMPTY_DEVICES

    var isFindOpen by mutableStateOf(false)
        private set

    var findQuery by mutableStateOf("")
        private set

    var findStartEntryId by mutableStateOf<String?>(null)
        private set

    var findOpenId by mutableIntStateOf(0)
        private set

    var isBoardOpen by mutableStateOf(false)
        private set

    fun openFind(query: String? = null, startEntryId: String? = null) {
        if (query != null) findQuery = query
        findStartEntryId = startEntryId
        isFindOpen = true
        findOpenId += 1
    }

    fun closeFind() {
        isFindOpen = false
    }

    fun updateFindQuery(query: String) {
        findQuery = query
    }

    fun openBoard() {
        isBoardOpen = true
    }

    fun closeBoard() {
        isBoardOpen = false
    }
}

@Composable
fun rememberWave11FThreadSurfaces(
    coreClient: GoatCoreClient,
    environmentId: String,
    threadId: String,
): Wave11FThreadSurfaces = remember(coreClient, environmentId, threadId) {
    val services = wave11fServicesFor(coreClient)
    Wave11FThreadSurfaces(
        services = services,
        environmentId = environmentId,
        threadId = threadId,
        dictationTranscriber = wave11fDictationTranscriber(coreClient, services),
        coreClient = coreClient,
    )
}

/**
 * Header trailing actions menu (RN ThreadHeader.tsx:55-120, Screenshot 8): 48dp ellipsis
 * IconButton labelled "Thread actions" opening a titled [GoatMenu] ("Thread actions") with Board
 * (when available), Copy thread, Find in thread, Open side chat, and Computer use history.
 */
@Composable
fun Wave11FThreadActionsButton(
    surfaces: Wave11FThreadSurfaces,
    threadTitle: String = "",
    onCopyThreadFeedback: ((String) -> Unit)? = null,
    onOpenSideChat: (() -> Unit)? = null,
    computerUseHistoryEntries: List<String> = emptyList(),
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val boardBinding by surfaces.board.collectAsStateWithLifecycle()
    val boardSummary = boardBinding?.let { binding ->
        val summary by binding.summary.collectAsStateWithLifecycle()
        summary
    }
    val actions = wave11fThreadActionMenuItems(
        boardSummary = boardSummary,
        includeCopyThread = true,
        includeSideChat = onOpenSideChat != null,
        includeComputerUseHistory = true,
    )
    var expanded by remember(surfaces) { mutableStateOf(false) }
    var showComputerUseHistory by remember(surfaces) { mutableStateOf(false) }
    val copiedLabel = stringResource(R.string.adaptive_copy_thread_success)
    val menuTitle = stringResource(R.string.w11f_mount_thread_actions)

    val menuItems = actions.map { action ->
        val title = action.title.resolve()
        val subtitle = if (action.subtitleParts.isEmpty()) {
            null
        } else {
            action.subtitleParts.map { it.resolve() }.joinToString(" · ")
        }
        GoatMenuAction(
            id = action.id.name,
            title = title,
            subtitle = subtitle,
            onClick = {
                when (action.id) {
                    Wave11FThreadActionId.BOARD -> surfaces.openBoard()
                    Wave11FThreadActionId.COPY_THREAD -> {
                        val ref = surfaces.threadRef
                        val chipText = threadChipReference(ref, threadTitle.ifBlank { surfaces.threadId })
                        val chipHtml = threadChipClipHtml(ref, threadTitle.ifBlank { surfaces.threadId })
                        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                        clipboard?.setPrimaryClip(ClipData.newHtmlText("GOAT thread", chipText, chipHtml))
                        onCopyThreadFeedback?.invoke(copiedLabel)
                    }
                    Wave11FThreadActionId.FIND_IN_THREAD -> surfaces.openFind()
                    Wave11FThreadActionId.OPEN_SIDE_CHAT -> onOpenSideChat?.invoke()
                    Wave11FThreadActionId.COMPUTER_USE_HISTORY -> showComputerUseHistory = true
                }
            },
        )
    }

    Box {
        IconButton(
            onClick = { expanded = true },
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = Icons.Rounded.MoreHoriz,
                contentDescription = menuTitle,
                tint = colors.foreground,
            )
        }
        GoatMenu(
            expanded = expanded,
            onDismissRequest = { expanded = false },
            items = menuItems,
            title = menuTitle,
        )
    }

    if (showComputerUseHistory) {
        Wave11FComputerUseHistoryDialog(
            entries = computerUseHistoryEntries,
            onDismiss = { showComputerUseHistory = false },
        )
    }
}

@Composable
fun Wave11FComputerUseHistoryDialog(
    entries: List<String>,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = {
            Text(
                text = stringResource(R.string.w11f_mount_computer_use_history),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
        },
        text = {
            if (entries.isEmpty()) {
                Text(
                    text = "No computer use actions recorded in this thread yet.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            } else {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 280.dp)
                        .verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    entries.forEachIndexed { idx, entry ->
                        Text(
                            text = entry,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foreground,
                        )
                        if (idx < entries.lastIndex) {
                            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = onDismiss,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text("Close", color = colors.foreground)
            }
        },
    )
}

/**
 * Persistent top automation strip below the header (RN ThreadDetailScreen.tsx:1456-1467,
 * MobileAutomationStrip.tsx); emits nothing when computer use stop is unsupported or no automation
 * is active.
 */
@Composable
fun Wave11FAutomationStripSlot(surfaces: Wave11FThreadSurfaces) {
    val stopClient = surfaces.services.thread?.computerUseStop ?: return
    val feed by surfaces.automationFeed.collectAsStateWithLifecycle()
    val stripViewModel: AutomationStripViewModel = viewModel(
        key = "automation-strip:${surfaces.environmentId}:${surfaces.threadId}:${System.identityHashCode(stopClient)}",
    ) {
        AutomationStripViewModel(stopClient)
    }
    RemoteBrowserAutomationStrip(
        environmentId = surfaces.environmentId,
        feed = feed,
        supportsStop = true,
        viewModel = stripViewModel,
        threadId = surfaces.threadId,
    )
}

/**
 * Overlays over the thread feed:
 * `ConversationFindBar` at TopCenter when Find is open, searching chronological USER/ASSISTANT
 * items and scrolling the `reverseLayout` LazyListState to revealed matches.
 *
 * Active browser live-view and device/browser preview actions render in normal flow via
 * [Wave11FPreviewDockStrip] below the feed so they never overlay feed text or clip into
 * phantom empty pills.
 */
@Composable
fun BoxScope.Wave11FFeedOverlays(
    surfaces: Wave11FThreadSurfaces,
    items: List<ThreadFeedItem>,
    listState: LazyListState,
    chips: List<Wave11FPreviewChipModel> = visiblePreviewChips(surfaces),
    hasOlderHistory: Boolean? = null,
    isLoadingOlder: Boolean = false,
    onLoadOlder: (() -> Unit)? = null,
    indexForMessage: (String) -> Int = { wave11fFindScrollIndex(items, it) },
) {
    val navigator = LocalGoatNavigator.current

    if (surfaces.isFindOpen) {
        val entries = remember(items) { wave11fFindEntries(items) }
        val scrollScope = rememberCoroutineScope()
        val observedThreadFlow = remember(surfaces.coreClient, surfaces.scopedThreadKey) {
            surfaces.coreClient?.observeThread(surfaces.scopedThreadKey)
        }
        val observedSnapshot = observedThreadFlow?.collectAsStateWithLifecycle()?.value
        val effectiveHasOlder = hasOlderHistory ?: (observedSnapshot?.hasMoreHistory == true)
        var loadingOlderLocally by remember(surfaces.scopedThreadKey) { mutableStateOf(false) }
        val effectiveLoadingOlder = isLoadingOlder || loadingOlderLocally
        val effectiveOnLoadOlder: (() -> Unit)? = onLoadOlder ?: surfaces.coreClient?.let { client ->
            {
                if (!loadingOlderLocally) {
                    loadingOlderLocally = true
                    scrollScope.launch {
                        try {
                            client.loadOlderThreadHistory(surfaces.scopedThreadKey)
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } catch (_: Throwable) {
                            // Keep Find bar responsive if older-history fetch throws unexpectedly.
                        } finally {
                            loadingOlderLocally = false
                        }
                    }
                }
            }
        }
        ConversationFindBar(
            entries = entries,
            hasOlderHistory = effectiveHasOlder,
            isLoadingOlder = effectiveLoadingOlder,
            onLoadOlder = effectiveOnLoadOlder,
            onRevealMatch = { match ->
                val scrollIndex = indexForMessage(match.entryId)
                if (scrollIndex >= 0) {
                    scrollScope.launch { listState.animateScrollToItem(scrollIndex) }
                }
            },
            onClose = surfaces::closeFind,
            placeholder = FIND_THREAD_PLACEHOLDER.resolve(),
            startEntryId = surfaces.findStartEntryId,
            initialQuery = surfaces.findQuery,
            openId = surfaces.findOpenId,
            onQueryChange = surfaces::updateFindQuery,
            surface = ConversationFindSurface.THREAD,
            threadId = surfaces.scopedThreadKey,
            historySearchClient = surfaces.services.thread?.historySearch,
            onOpenHistoryHit = { hit, query ->
                if (isSameWave11FHistoryHitThread(surfaces.environmentId, surfaces.threadId, hit)) {
                    surfaces.openFind(query = query, startEntryId = hit.messageId)
                }
                when (
                    val action = resolveWave11FHistoryHitAction(
                        environmentId = surfaces.environmentId,
                        currentThreadId = surfaces.threadId,
                        items = items,
                        hit = hit,
                        canDrawThread = navigator::canDraw,
                    )
                ) {
                    is Wave11FHistoryHitAction.JumpInThread -> {
                        val index = indexForMessage(items[action.scrollIndex].id)
                        if (index >= 0) scrollScope.launch { listState.animateScrollToItem(index) }
                    }
                    is Wave11FHistoryHitAction.OpenThread -> {
                        navigator.selectDetail(action.route)
                    }
                    Wave11FHistoryHitAction.None -> Unit
                }
            },
            modifier = Modifier
                .align(Alignment.TopCenter)
                .padding(horizontal = 12.dp, vertical = 8.dp),
        )
    }

    // Preview chips and active browser live-view strip render in ThreadDetailScreen's normal-flow
    // Wave11FPreviewDockStrip below the feed Box so they never cover feed text.
    @Suppress("UNUSED_EXPRESSION")
    chips
}

/**
 * Normal-flow docked preview strip below the thread feed: renders a single browser card with its
 * live picture (when active browser tabs exist, never stacking duplicate cards or clipping into
 * phantom pills) and the device/browser preview pills without overlaying feed content.
 */
@Composable
fun Wave11FPreviewDockStrip(
    surfaces: Wave11FThreadSurfaces,
    chips: List<Wave11FPreviewChipModel>,
    modifier: Modifier = Modifier,
) {
    val navigator = LocalGoatNavigator.current
    val browserTabs by surfaces.browserTabs.collectAsStateWithLifecycle()
    val primaryBrowserCard = wave11fBrowserFloatCards(
        environmentId = surfaces.environmentId,
        threadId = surfaces.threadId,
        tabs = browserTabs,
        canOpenBrowserPreview = navigator.canOpen(GoatRouteName.ThreadBrowserPreview),
    ).firstOrNull { navigator.canDraw(it.route) }

    if (primaryBrowserCard == null && chips.isEmpty()) return

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (primaryBrowserCard != null) {
            Wave11FBrowserFloatCard(
                card = primaryBrowserCard,
                live = watchBrowserTab(surfaces, primaryBrowserCard.tabId),
                onOpen = { navigator.navigate(primaryBrowserCard.route) },
                modifier = Modifier.align(Alignment.End).padding(horizontal = 12.dp, vertical = 2.dp),
            )
        }
        Wave11FPreviewChipsBar(
            chips = chips,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

/** Holds the card's own view model, so its picture feed ends with the card and never outlives a closed tab. */
private class BrowserCardOwner : ViewModelStoreOwner {
    override val viewModelStore = ViewModelStore()
}

/**
 * Watches [tabId] for its card while the thread is on top and the app is open (RN ThreadBrowserFloat.tsx:60-66,94). Null when
 * nothing streams: no live source, or a thread on another machine, as on RN.
 */
@Composable
private fun watchBrowserTab(surfaces: Wave11FThreadSurfaces, tabId: String): RemoteBrowserUiState? {
    val source = surfaces.services.remoteBrowserSource ?: return null
    if (decodeRemoteMachineThreadId(surfaces.threadId) != null) return null
    val watchedThread = surfaces.scopedThreadKey
    val owner = remember(source, watchedThread, tabId) { BrowserCardOwner() }
    DisposableEffect(owner) { onDispose { owner.viewModelStore.clear() } }
    val watcher: RemoteBrowserViewModel = viewModel(viewModelStoreOwner = owner, key = "browser-card") {
        RemoteBrowserViewModel(
            client = source.client,
            initialControl = RemoteBrowserControlState(watchedThread, RemoteBrowserSurface.BROWSER, tabId),
            viewOnly = true,
        )
    }
    val focused = wave11fNavigationFocused(LocalGoatNavigator.current.stack, si.goat.mobile.navigation.LocalGoatEntryKey.current)
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(watcher, focused, lifecycle) {
        if (!focused) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            val feed = source.connect(watchedThread, watcher)
            try {
                awaitCancellation()
            } finally {
                feed.close()
            }
        }
    }
    return watcher.uiState.collectAsStateWithLifecycle().value
}

/**
 * The thread's browser card (RN Goat2FloatCard, ThreadBrowserFloat.tsx:102-140): the tab's live picture over a label with the
 * machine; a tap opens the full view. The host never sends page titles or addresses (preview_frames.rs:10), so none show.
 */
@Composable
private fun Wave11FBrowserFloatCard(
    card: Wave11FBrowserFloatCardModel,
    live: RemoteBrowserUiState?,
    onOpen: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val openLabel = stringResource(R.string.w11f_mount_open_live_view)
    val subtitle = formatBrowserFloatSubtitle(stringResource(R.string.w11f_mount_in_goat_browser), card.machine)
    val status = listOfNotNull(subtitle, live?.unavailableMessage?.resolve()).joinToString(". ")
    val icon = if (isBrowserFloatMasked(live?.unavailableReason)) Icons.Rounded.Lock else Icons.Rounded.Public
    // The card sits in the thread's own flow, so an open keyboard leaves it only its label row.
    val showsPicture = WindowInsets.ime.getBottom(LocalDensity.current) == 0
    Surface(
        onClick = onOpen,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .width(BROWSER_FLOAT_WIDTH_DP.dp)
            .semantics {
                contentDescription = openLabel
                stateDescription = status
            },
    ) {
        Column {
            if (showsPicture) {
                BrowserFloatPicture(live, icon)
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                // The picture well already shows the lock; the label shows it only when the well is gone.
                Icon(
                    imageVector = if (showsPicture) Icons.Rounded.Public else icon,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(16.dp),
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = stringResource(R.string.w11f_remote_browser),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = subtitle,
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.foregroundMuted,
                        // RN wraps the machine name (flex-wrap) instead of cutting it.
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

/** The top of the page at full card width, with the agent's cursor; a muted icon while there is no picture to show. */
@Composable
private fun BrowserFloatPicture(live: RemoteBrowserUiState?, emptyIcon: ImageVector) {
    val colors = GoatTheme.colors
    val frame = live?.frame?.takeIf { live.unavailableReason == null }
    val targetWidthPx = with(LocalDensity.current) { BROWSER_FLOAT_WIDTH_DP.dp.roundToPx() }
    var picture by remember { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(frame) {
        picture = if (frame == null) null else withContext(Dispatchers.Default) { decodeBrowserFloatPicture(frame, targetWidthPx) } ?: picture
    }
    Box(
        modifier = Modifier.fillMaxWidth().height(BROWSER_FLOAT_PICTURE_HEIGHT_DP.dp).background(colors.groupedCard),
        contentAlignment = Alignment.Center,
    ) {
        val shown = picture
        if (frame == null || shown == null) {
            Icon(emptyIcon, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(20.dp))
            return@Box
        }
        Image(
            bitmap = shown,
            contentDescription = null,
            contentScale = ContentScale.FillWidth,
            alignment = Alignment.TopCenter,
            modifier = Modifier.fillMaxSize().testTag("browser-float-picture"),
        )
        val point = browserFloatCursorOffset(frame.cursor.takeIf { live.showsCursor }, frame.width, frame.height)
        if (point != null) {
            Box(
                Modifier
                    .align(Alignment.TopStart)
                    .offset(point.first.dp, point.second.dp)
                    .size(8.dp)
                    .background(colors.primary, CircleShape)
                    .border(1.dp, colors.onPrimary, CircleShape),
            )
        }
    }
}

/**
 * Hoisted dictation control backed by [LocalGlobalVoiceInputRegistry], drawn inside the composer's toolbar row (RN
 * ComposerDictationPrimaryAction and ComposerDictationToolbar, ThreadComposer.tsx:1150-1197); emits nothing without a
 * transcriber ([wave11fDictationTranscriber]).
 */
@Composable
fun Wave11FDictationControl(
    surfaces: Wave11FThreadSurfaces,
    draftStore: si.goat.mobile.features.threads.detail.ThreadDraftStore?,
    title: String,
    disabled: Boolean,
    draftText: String,
    onDraftChange: (String) -> Unit,
    onSend: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val transcriber = surfaces.dictationTranscriber ?: return
    val ownerKey = wave11fDictationOwnerKey(surfaces.environmentId, surfaces.threadId)
    // A form sheet or a page over the thread unfocuses its dictation, so the app-root edge pill shows (RN useIsFocused).
    val focused = wave11fNavigationFocused(LocalGoatNavigator.current.stack, si.goat.mobile.navigation.LocalGoatEntryKey.current)
    if (draftStore != null) {
        // The shell's draft store outlives this screen, so the session keeps its draft when the thread is left
        // and the edge pill finishes it (RN ThreadComposer.tsx:385-398, useVoiceInputController.ts:42-50).
        val binding = remember(ownerKey, draftStore) { Wave11FStoreVoiceDraftBinding(ownerKey, surfaces.threadId, draftStore) }
        VoiceInputBar(
            ownerKey = ownerKey,
            draft = binding,
            onSend = onSend,
            showIdleSend = false,
            transcriber = transcriber,
            label = title,
            disabled = disabled,
            isFocused = focused,
            registry = LocalGlobalVoiceInputRegistry.current,
            embedded = true,
            modifier = modifier,
        )
    } else {
        // No store: the draft dies with this screen, so finishing after leaving follows RN's gone-composer rules.
        val draftBinding = remember(ownerKey) { Wave11FVoiceDraftBinding(ownerKey) }
        draftBinding.sync(draftText, onDraftChange)
        VoiceInputBar(
            ownerKey = ownerKey,
            draft = draftBinding,
            onSend = onSend,
            showIdleSend = false,
            transcriber = transcriber,
            label = title,
            disabled = disabled,
            isFocused = focused,
            unregisterDraftOnDispose = true,
            registry = LocalGlobalVoiceInputRegistry.current,
            embedded = true,
            modifier = modifier,
        )
    }
}

/** True while this thread's dictation is active, so it takes over the composer's toolbar row (RN ComposerDictationToolbar). */
@Composable
fun wave11fDictationActive(surfaces: Wave11FThreadSurfaces): Boolean {
    if (surfaces.dictationTranscriber == null) return false
    val snapshot by LocalGlobalVoiceInputRegistry.current.snapshot.collectAsStateWithLifecycle()
    return snapshot.ownerKey == wave11fDictationOwnerKey(surfaces.environmentId, surfaces.threadId) &&
        snapshot.state.phase != si.goat.mobile.features.voice.VoicePhase.IDLE
}

/**
 * Hosts [ThreadBoardSheet] while opened from the Thread actions menu (RN MobileBoardHost.tsx),
 * connecting the binding only while the sheet is shown and gating member thread navigation on
 * `navigator.canDraw`.
 */
@Composable
fun Wave11FBoardSheetHost(surfaces: Wave11FThreadSurfaces) {
    val binding by surfaces.board.collectAsStateWithLifecycle()
    if (!surfaces.isBoardOpen) return
    if (binding == null) {
        LaunchedEffect(surfaces) { surfaces.closeBoard() }
        return
    }
    val activeBinding = binding ?: return
    val boardViewModel: ThreadBoardViewModel = viewModel(
        key = "thread-board:${surfaces.environmentId}:${surfaces.threadId}:${activeBinding.boardId}:${System.identityHashCode(activeBinding.client)}",
    ) {
        ThreadBoardViewModel(
            client = activeBinding.client,
            boardId = activeBinding.boardId,
            canWrite = activeBinding.canWrite,
            threadId = surfaces.threadId,
            rescueClient = activeBinding.rescueClient,
        )
    }
    DisposableEffect(activeBinding, boardViewModel) {
        val handle = activeBinding.connect(boardViewModel)
        onDispose { handle.close() }
    }
    val navigator = LocalGoatNavigator.current
    val canDrawMemberThread = surfaces.environmentId.isNotBlank() &&
        navigator.canDraw(GoatRoute.Thread(GoatThreadTarget.Existing(surfaces.threadRef)))
    val onOpenThread: ((String) -> Unit)? = if (canDrawMemberThread) {
        { memberThreadId ->
            val target = GoatRoute.Thread(
                GoatThreadTarget.Existing(GoatThreadRef(surfaces.environmentId, memberThreadId)),
            )
            if (navigator.canDraw(target)) {
                navigator.push(target)
            }
        }
    } else {
        null
    }
    ThreadBoardSheet(
        viewModel = boardViewModel,
        onDismiss = surfaces::closeBoard,
        rescueClient = activeBinding.rescueClient,
        onOpenThread = onOpenThread,
    )
}
