package si.goat.mobile.features.wave11f

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material.icons.rounded.Smartphone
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
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.features.conversationfind.ConversationFindBar
import si.goat.mobile.features.conversationfind.ConversationFindSurface
import si.goat.mobile.features.conversationfind.FIND_THREAD_PLACEHOLDER
import si.goat.mobile.features.devicepreview.DevicePreview
import si.goat.mobile.features.remotebrowser.AutomationFeedEntry
import si.goat.mobile.features.remotebrowser.AutomationStripViewModel
import si.goat.mobile.features.remotebrowser.RemoteBrowserAutomationStrip
import si.goat.mobile.features.threadboard.ThreadBoardSheet
import si.goat.mobile.features.threadboard.ThreadBoardViewModel
import si.goat.mobile.features.voiceinput.LocalGlobalVoiceInputRegistry
import si.goat.mobile.features.voiceinput.VoiceInputBar
import si.goat.mobile.features.voiceinput.VoiceTranscriber
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.adaptive.threadChipClipHtml
import si.goat.mobile.ui.adaptive.threadChipReference
import si.goat.mobile.ui.components.GoatMenu
import si.goat.mobile.ui.components.GoatMenuAction
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private val EMPTY_BROWSER_TABS: StateFlow<List<Wave11FBrowserTab>> = MutableStateFlow(emptyList())
private val EMPTY_AUTOMATION_FEED: StateFlow<List<AutomationFeedEntry>> = MutableStateFlow(emptyList())
private val EMPTY_BOARD: StateFlow<Wave11FBoardBinding?> = MutableStateFlow(null)
private val EMPTY_DEVICES: StateFlow<List<DevicePreview>?> = MutableStateFlow(null)

/** RN ThreadBrowserFloat.tsx:31 (`PLAYER_LONG_SIDE = 184`). */
private val BROWSER_FLOAT_WIDTH = 184.dp

/** Room at the end of the floating preview buttons for the feed's jump-to-latest button. */
private val PREVIEW_CHIPS_END_CLEARANCE = 112.dp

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
) {
    val threadRef: GoatThreadRef get() = GoatThreadRef(environmentId, threadId)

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
        AlertDialog(
            onDismissRequest = { showComputerUseHistory = false },
            containerColor = colors.card,
            title = {
                Text(
                    text = stringResource(R.string.w11f_mount_computer_use_history),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
            },
            text = {
                if (computerUseHistoryEntries.isEmpty()) {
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
                        computerUseHistoryEntries.forEachIndexed { idx, entry ->
                            Text(
                                text = entry,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foreground,
                            )
                            if (idx < computerUseHistoryEntries.lastIndex) {
                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                            }
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(
                    onClick = { showComputerUseHistory = false },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Close", color = colors.foreground)
                }
            },
        )
    }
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
 * (a) Floating browser cards at TopEnd (RN ThreadBrowserFloat.tsx:60-100,118-140), gated on
 *     `navigator.canOpen(ThreadBrowserPreview)` and non-empty tabs.
 * (b) `ConversationFindBar` at TopCenter when Find is open, searching chronological USER/ASSISTANT
 *     items and scrolling the `reverseLayout` LazyListState to revealed matches.
 */
@Composable
fun BoxScope.Wave11FFeedOverlays(
    surfaces: Wave11FThreadSurfaces,
    items: List<ThreadFeedItem>,
    listState: LazyListState,
) {
    val navigator = LocalGoatNavigator.current
    val browserTabs by surfaces.browserTabs.collectAsStateWithLifecycle()
    val floatCards = wave11fBrowserFloatCards(
        environmentId = surfaces.environmentId,
        threadId = surfaces.threadId,
        tabs = browserTabs,
        canOpenBrowserPreview = navigator.canOpen(GoatRouteName.ThreadBrowserPreview),
    ).filter { navigator.canDraw(it.route) }

    if (floatCards.isNotEmpty()) {
        Column(
            modifier = Modifier
                .align(Alignment.TopEnd)
                .padding(top = 8.dp, end = 12.dp)
                .width(BROWSER_FLOAT_WIDTH),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            for (card in floatCards) {
                Wave11FBrowserFloatCard(
                    card = card,
                    onOpen = { navigator.navigate(card.route) },
                )
            }
        }
    }

    if (surfaces.isFindOpen) {
        val entries = remember(items) { wave11fFindEntries(items) }
        val scrollScope = rememberCoroutineScope()
        ConversationFindBar(
            entries = entries,
            hasOlderHistory = false,
            onRevealMatch = { match ->
                val scrollIndex = wave11fFindScrollIndex(items, match.entryId)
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
            threadId = surfaces.threadId,
            historySearchClient = surfaces.services.thread?.historySearch,
            onOpenHistoryHit = { hit, query ->
                if (hit.threadId == surfaces.threadId) {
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
                        scrollScope.launch { listState.animateScrollToItem(action.scrollIndex) }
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

    Wave11FPreviewChips(surfaces)
}

@Composable
private fun Wave11FBrowserFloatCard(
    card: Wave11FBrowserFloatCardModel,
    onOpen: () -> Unit,
) {
    val colors = GoatTheme.colors
    val subtitle = formatBrowserFloatSubtitle(
        inGoatBrowserLabel = stringResource(R.string.w11f_mount_in_goat_browser),
        machine = card.machine,
    )
    Surface(
        onClick = onOpen,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = GoatTokens.MinTouchTarget),
    ) {
        Column(
            modifier = Modifier.padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Public,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = stringResource(R.string.w11f_remote_browser),
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Surface(
                shape = CircleShape,
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            ) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                )
            }
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Box(
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = stringResource(R.string.w11f_mount_open_live_view),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

/**
 * The device and browser preview buttons of RN's FloatingWorkingControl (floating-working-control.tsx:237-241,
 * device/browser-preview-button.tsx:15, ThreadDetailScreen.tsx:1638-1647): a floating control over the feed's bottom
 * edge with no layout height, so it never takes rows from the feed. The end stays clear for the feed's jump-to-latest
 * button, which RN draws in the same control.
 */
@Composable
private fun BoxScope.Wave11FPreviewChips(surfaces: Wave11FThreadSurfaces) {
    val navigator = LocalGoatNavigator.current
    val devices by surfaces.devicePreviewDevices.collectAsStateWithLifecycle()
    val browserTabs by surfaces.browserTabs.collectAsStateWithLifecycle()
    val chips = wave11fPreviewChips(
        environmentId = surfaces.environmentId,
        threadId = surfaces.threadId,
        devices = devices,
        browserTabs = browserTabs,
        canOpenDevicePreview = navigator.canOpen(GoatRouteName.ThreadDevicePreview),
        canOpenBrowserPreview = navigator.canOpen(GoatRouteName.ThreadBrowserPreview),
    ).filter { navigator.canDraw(it.route) }

    if (chips.isEmpty()) return

    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .align(Alignment.BottomStart)
            .padding(start = 12.dp, end = PREVIEW_CHIPS_END_CLEARANCE, bottom = 8.dp)
            .horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        for (chip in chips) {
            val icon = when (chip.kind) {
                Wave11FPreviewChipKind.DEVICE -> Icons.Rounded.Smartphone
                Wave11FPreviewChipKind.BROWSER -> Icons.Rounded.Public
            }
            Surface(
                onClick = { navigator.navigate(chip.route) },
                shape = CircleShape,
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                shadowElevation = 2.dp,
                modifier = Modifier.defaultMinSize(
                    minWidth = GoatTokens.MinTouchTarget,
                    minHeight = GoatTokens.MinTouchTarget,
                ),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = chip.label.resolve(),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        softWrap = false,
                    )
                }
            }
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
    draftStore: si.goat.mobile.ui.features.thread.ThreadDraftStore?,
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
    val snapshot by LocalGlobalVoiceInputRegistry.current.snapshot.collectAsState()
    return snapshot.ownerKey == wave11fDictationOwnerKey(surfaces.environmentId, surfaces.threadId) &&
        snapshot.state.phase != si.goat.mobile.features.voiceinput.VoicePhase.IDLE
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
