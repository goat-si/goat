package si.goat.mobile.features.devtools.terminal

import si.goat.mobile.designsystem.components.ownsKeyboard
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.WrapText
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material.icons.rounded.AttachFile
import androidx.compose.material.icons.rounded.Keyboard
import androidx.compose.material.icons.rounded.RestartAlt
import androidx.compose.material.icons.rounded.TextDecrease
import androidx.compose.material.icons.rounded.TextIncrease
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.rememberBoundedClipboard
import si.goat.mobile.designsystem.components.requestFocusSafely
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.devicepreview.isGoatEntryOnTop
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.LocalGoatEntryKey
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatMenuGroup
import si.goat.mobile.designsystem.components.GoatMenuItem
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.theme.GoatTheme

/** A thread's terminals. Opened without a thread, it first asks for the machine and folder of a new one. */
@Composable
fun TerminalScreen(
    threadId: String?,
    coreClient: GoatCoreClient,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
    projectSubtitle: String? = null,
    environmentId: String? = null,
    terminalTarget: GoatTerminalTarget? = null,
) {
    if (terminalTarget == GoatTerminalTarget.New && namesNoThread(threadId, environmentId)) {
        val navigator = LocalGoatNavigator.current
        NewTerminalScreen(
            coreClient = coreClient,
            environmentId = environmentId,
            onNavigateBack = onNavigateBack,
            // The same entry becomes the opened terminal, so Back leaves it for the list the person came from.
            onOpened = { navigator.navigate(GoatRoute.ThreadTerminal(it.ref, GoatTerminalTarget.Existing(it.terminalId))) },
            modifier = modifier,
        )
    } else {
        ThreadTerminalScreen(threadId, coreClient, onNavigateBack, modifier, projectSubtitle, environmentId, terminalTarget)
    }
}

@Composable
private fun ThreadTerminalScreen(
    threadId: String?,
    coreClient: GoatCoreClient,
    onNavigateBack: () -> Unit,
    modifier: Modifier,
    projectSubtitle: String?,
    environmentId: String?,
    terminalTarget: GoatTerminalTarget?,
) {
    val colors = GoatTheme.colors
    val clipboard = rememberBoundedClipboard()
    val keyboard = LocalSoftwareKeyboardController.current
    val uiScope = rememberCoroutineScope()
    val inputFocusRequester = remember { FocusRequester() }
    var pendingFocusAfterBrowse by remember { mutableStateOf(false) }
    var showComposeSheet by remember { mutableStateOf(false) }
    var isPasting by remember { mutableStateOf(false) }
    var pasteNotice by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    val context = LocalContext.current
    SideEffect { TerminalStrings.bind(context.resources) }
    val uriHandler = LocalUriHandler.current
    val font = rememberTerminalFontSize(coreClient)
    var attachLines by remember { mutableStateOf<List<String>?>(null) }
    val storeHolder: TerminalDestinationStoreHolder = viewModel()
    val targetKey = when (terminalTarget) {
        is GoatTerminalTarget.Existing -> "existing:${terminalTarget.terminalId}"
        is GoatTerminalTarget.ProjectScript -> "script:${terminalTarget.scriptId}"
        GoatTerminalTarget.New -> "new"
        null -> "default"
    }
    val destinationKey = "terminal:${coreClient::class.java.name}:${environmentId.orEmpty()}:${threadId.orEmpty()}:$targetKey"
    val viewModel = remember(storeHolder, destinationKey) {
        val store = storeHolder.storeFor(destinationKey)
        ViewModelProvider(
            store,
            TerminalViewModel.factory(
                threadId = threadId,
                coreClient = coreClient,
                environmentId = environmentId,
                terminalTarget = terminalTarget,
            ),
        )[TerminalViewModel::class.java]
    }
    viewModel.attachClient(coreClient)

    val dismissDestination: () -> Unit = {
        storeHolder.clear(destinationKey)
        onNavigateBack()
    }

    BackHandler(onBack = dismissDestination)

    val state by viewModel.uiState.collectAsStateWithLifecycle()

    // RN useTerminalExitNavigation: a shell that ends behind another screen waits until this one is on top again.
    val entryKey = LocalGoatEntryKey.current
    val isOnTop = entryKey == null || isGoatEntryOnTop(LocalGoatNavigator.current.stack, entryKey)
    LaunchedEffect(state.exitNavigationPending, isOnTop) {
        if (state.exitNavigationPending && isOnTop) {
            viewModel.consumeExitNavigation()
            dismissDestination()
        }
    }

    LaunchedEffect(viewModel) {
        if (state.loadState is TerminalLoadState.Idle) {
            viewModel.load()
        }
    }

    state.pendingKillSessionId?.let { closing ->
        val name = state.sessions.firstOrNull { it.sessionId == closing }?.metadata?.title.orEmpty()
        TerminalCloseDialog(name, viewModel::confirmKillSession, viewModel::cancelKillSession)
    }
    if (state.pendingRestartSessionId != null) TerminalRestartDialog(viewModel::confirmRestartSession, viewModel::cancelRestartSession)

    val activeSession = state.activeSession
    val hasActiveSession = activeSession != null
    val canOperate = state.access.canOperate
    val canPasteToSession = state.acceptsInput && !state.browseMode
    // Programs that draw the whole screen need an emulator; clients without the terminal's bytes show its lines.
    val rawOutput = remember(coreClient, activeSession?.sessionId) { activeSession?.let { coreClient.terminalRawOutput(viewModel.address(it.sessionId)) } }
    val surface = remember { TerminalSurfaceController() }
    // A full-screen program's output is no log of lines, so copying and attaching take what is on screen.
    val fullScreenLines: () -> List<String>? = { if (rawOutput?.showsFullScreenProgram == true) surface.screenLines() else null }
    // One field per terminal: text still being composed for one shell can never end up in another.
    val liveInput = remember(viewModel, activeSession?.sessionId) { TerminalLiveInput() }
    // Composed text belongs in front of whatever comes next: a key, a paste, or leaving this terminal.
    val flushLiveInput: () -> Unit = { liveInput.flush().takeIf { it.isNotEmpty() }?.let(viewModel::sendLiveInput) }
    val headerSubtitle = projectSubtitle?.takeIf { it.isNotBlank() }
        ?: activeSession?.cwd?.trimEnd('/')?.substringAfterLast('/')?.takeIf { it.isNotBlank() }

    val pasteFromClipboard: () -> Unit = paste@{
        flushLiveInput()
        val session = activeSession
        val raw = clipboard.getText()?.text.orEmpty()
        if (isPasting) {
            Unit
        } else if (session == null || !canPasteToSession) {
            pasteNotice = context.getString(R.string.b25_a4_paste_not_ready) to true
        } else if (raw.isEmpty()) {
            pasteNotice = context.getString(R.string.b25_a4_clipboard_empty) to false
        } else {
            val encoded = encodeTerminalPlainPaste(raw)
            if (viewModel.holdWhileReconnecting(encoded) != null) return@paste
            isPasting = true
            uiScope.launch {
                try {
                    when (val res = sendTerminalChunkedPayload(coreClient, viewModel.address(session.sessionId), encoded)) {
                        is CoreValueResult.Success -> pasteNotice = null
                        is CoreValueResult.Failure -> pasteNotice = res.message to true
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Throwable) {
                    pasteNotice = (error.message ?: context.getString(R.string.b25_a4_paste_failed)) to true
                } finally {
                    isPasting = false
                }
            }
        }
    }

    val toggleBrowse: () -> Unit = {
        if (!state.browseMode) {
            flushLiveInput()
            keyboard?.hide()
        } else {
            pendingFocusAfterBrowse = true
        }
        viewModel.toggleBrowseMode()
    }

    // Without an entry this screen is not part of a navigation stack, so links go to the browser.
    val navigator = if (entryKey == null) null else LocalGoatNavigator.current
    val openLink: (String) -> Unit = { url ->
        val computer = activeSession?.environmentId?.ifBlank { null } ?: environmentId
        openTerminalLink(url, coreClient, computer, navigator, context, uriHandler)?.let { pasteNotice = it to true }
    }
    var linkToConfirm by remember { mutableStateOf<String?>(null) }
    linkToConfirm?.let { url ->
        TerminalLinkDialog(url, onOpen = { linkToConfirm = null; openLink(url) }, onCopy = { linkToConfirm = null; clipboard.copy(url) }, onDismiss = { linkToConfirm = null })
    }
    val openAttachSheet: () -> Unit = {
        val lines = fullScreenLines() ?: terminalAttachableLines(activeSession?.outputLines.orEmpty())
        if (lines.isEmpty()) pasteNotice = context.getString(R.string.b25_a4_attach_empty) to false else attachLines = lines
    }
    attachLines?.let { lines ->
        TerminalContextSheet(
            lines = lines,
            onDismiss = { attachLines = null },
            onAttach = { selected ->
                attachLines = null
                val drafts = threadDraftStoreFor(context, coreClient)
                val threadKey = viewModel.resolvedThreadKey()
                if (drafts == null || threadKey == null) {
                    pasteNotice = context.getString(R.string.b25_a4_attach_unavailable) to true
                } else {
                    attachTerminalOutputToDraft(drafts, threadKey, terminalAttachmentText(activeSession?.metadata?.title ?: context.getString(R.string.b25_a4_attach_title), selected))
                    dismissDestination()
                }
            },
        )
    }

    if (showComposeSheet && activeSession != null) {
        val queueFullText = stringResource(R.string.b22_terminal_queue_full)
        TerminalComposeSheet(
            onDismiss = { showComposeSheet = false },
            onSendPayload = { payload ->
                when (viewModel.holdWhileReconnecting(payload)) {
                    true -> CoreValueResult.Success(activeSession)
                    false -> CoreValueResult.Failure(queueFullText)
                    null -> sendTerminalChunkedPayload(coreClient, viewModel.address(activeSession.sessionId), payload)
                }
            },
        )
    }

    val openNewTerminalLabel = stringResource(R.string.threads_terminals_open_new)
    val lineWrapLabel = stringResource(R.string.b23_terminal_line_wrap)
    val clearScrollbackLabel = stringResource(R.string.terminal_clear_scrollback)
    val config = LocalConfiguration.current
    val activeLocale = remember(config) { if (!config.locales.isEmpty) config.locales[0] ?: java.util.Locale.getDefault() else java.util.Locale.getDefault() }
    val optionsMenuItems = remember(
        state.sessions,
        activeSession?.sessionId,
        state.softWrapEnabled,
        hasActiveSession,
        canPasteToSession,
        state.liveInputEnabled,
        state.restartingSessionId,
        font.sizePt,
        canOperate,
        rawOutput,
        openNewTerminalLabel,
        lineWrapLabel,
        clearScrollbackLabel,
        activeLocale,
    ) {
        buildList<GoatMenuItem> {
            if (state.sessions.isNotEmpty()) {
                add(
                    GoatMenuGroup(
                        id = "terminal-sessions",
                        inline = true,
                        items = state.sessions.map { session ->
                            val folder = session.cwd.trimEnd('/').substringAfterLast('/').ifBlank { session.cwd }
                            GoatMenuAction(
                                id = "session:${session.sessionId}",
                                title = session.metadata.title,
                                subtitle = context.getString(session.status.labelRes) + " · $folder",
                                icon = Icons.Outlined.Terminal,
                                selected = session.sessionId == activeSession?.sessionId,
                                onClick = { flushLiveInput(); viewModel.selectSession(session.sessionId) },
                            )
                        },
                    ),
                )
            }
            add(
                GoatMenuAction(
                    id = "terminal-new",
                    title = openNewTerminalLabel,
                    subtitle = headerSubtitle?.let { context.getString(R.string.b25_a4_new_shell_in, it) } ?: context.getString(R.string.b25_a4_new_shell),
                    icon = Icons.Rounded.Add,
                    enabled = canOperate,
                    onClick = { flushLiveInput(); viewModel.createSession() },
                ),
            )
            add(
                GoatMenuAction(
                    id = "terminal-open-tui",
                    title = context.getString(R.string.b25_a4_tui_open),
                    subtitle = context.getString(R.string.b25_a4_tui_open_detail),
                    icon = Icons.Rounded.Terminal,
                    enabled = canOperate,
                    onClick = { flushLiveInput(); viewModel.openTuiSession() },
                ),
            )
            add(
                GoatMenuGroup(
                    id = "terminal-tools",
                    inline = true,
                    items = listOfNotNull(
                        GoatMenuAction(
                            id = "terminal-paste",
                            title = context.getString(R.string.b25_a4_paste),
                            icon = Icons.Rounded.ContentPaste,
                            enabled = canPasteToSession,
                            onClick = pasteFromClipboard,
                        ),
                        GoatMenuAction(
                            id = "terminal-compose",
                            title = context.getString(R.string.b25_a4_compose_command),
                            subtitle = context.getString(R.string.b25_a4_compose_command_detail),
                            icon = Icons.Outlined.Edit,
                            enabled = canPasteToSession,
                            onClick = { flushLiveInput(); showComposeSheet = true },
                        ),
                        GoatMenuAction(
                            id = "terminal-live-input",
                            title = context.getString(R.string.b25_a4_type_directly),
                            subtitle = context.getString(R.string.b25_a4_type_directly_detail),
                            icon = Icons.Rounded.Keyboard,
                            enabled = hasActiveSession && canOperate,
                            selected = state.liveInputEnabled,
                            onClick = { flushLiveInput(); viewModel.toggleLiveInput() },
                        ),
                        GoatMenuAction(
                            id = "terminal-attach",
                            title = context.getString(R.string.b25_a4_attach_to_chat),
                            icon = Icons.Rounded.AttachFile,
                            enabled = hasActiveSession && state.access.canRead,
                            onClick = openAttachSheet,
                        ),
                        GoatMenuAction(
                            id = "terminal-copy",
                            title = context.getString(R.string.b25_a4_copy_output),
                            icon = Icons.Rounded.ContentCopy,
                            enabled = hasActiveSession && state.access.canRead,
                            onClick = {
                                val text = fullScreenLines()?.joinToString("\n") ?: viewModel.copyActiveSessionOutput()
                                if (text != null) clipboard.copy(text)
                            },
                        ),
                        GoatMenuAction(
                            id = "terminal-wrap",
                            title = lineWrapLabel,
                            icon = Icons.AutoMirrored.Rounded.WrapText,
                            enabled = hasActiveSession,
                            selected = state.softWrapEnabled,
                            onClick = viewModel::toggleSoftWrap,
                            // The terminal grid is as wide as the phone; there is nothing to wrap.
                        ).takeIf { rawOutput == null },
                        GoatMenuAction(
                            id = "terminal-text-smaller",
                            title = context.getString(R.string.b25_a4_text_smaller),
                            subtitle = context.getString(R.string.b25_a4_text_size, font.sizePt.toString()),
                            icon = Icons.Rounded.TextDecrease,
                            enabled = font.sizePt > TerminalFontSize.MIN_PT,
                            onClick = { font.step(-1) },
                        ),
                        GoatMenuAction(
                            id = "terminal-text-larger",
                            title = context.getString(R.string.b25_a4_text_larger),
                            subtitle = context.getString(R.string.b25_a4_text_size, font.sizePt.toString()),
                            icon = Icons.Rounded.TextIncrease,
                            enabled = font.sizePt < TerminalFontSize.MAX_PT,
                            onClick = { font.step(1) },
                        ),
                        GoatMenuAction(
                            id = "terminal-clear",
                            title = clearScrollbackLabel,
                            icon = Icons.Rounded.DeleteOutline,
                            enabled = hasActiveSession && canOperate,
                            onClick = viewModel::clearScrollback,
                        ),
                    ),
                ),
            )
            add(
                GoatMenuAction(
                    id = "terminal-restart",
                    title = context.getString(R.string.b25_a4_restart),
                    subtitle = context.getString(R.string.b25_a4_restart_detail),
                    icon = Icons.Rounded.RestartAlt,
                    enabled = hasActiveSession && canOperate && state.restartingSessionId == null,
                    destructive = true,
                    onClick = viewModel::requestRestartActiveSession,
                ),
            )
            add(
                GoatMenuAction(
                    id = "terminal-close",
                    title = context.getString(R.string.b25_a4_close),
                    subtitle = context.getString(R.string.b25_a4_close_detail),
                    icon = Icons.Rounded.Close,
                    enabled = hasActiveSession && canOperate,
                    destructive = true,
                    onClick = viewModel::requestKillActiveSession,
                ),
            )
        }
    }

    Column(
        modifier = modifier
            .ownsKeyboard()
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        TerminalScreenHeader(
            subtitle = headerSubtitle,
            browseMode = state.browseMode,
            hasActiveSession = hasActiveSession,
            optionsMenuItems = optionsMenuItems,
            onBack = dismissDestination,
            canClose = canOperate,
            onClose = {
                if (canOperate) viewModel.requestKillActiveSession() else pasteNotice = context.getString(R.string.b26_terminal_close_not_allowed_here) to false
            },
            onToggleBrowseMode = toggleBrowse,
        )

        if (!state.access.canRead) {
            Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(Icons.Outlined.Lock, stringResource(R.string.b22_terminal_no_read_title), stringResource(R.string.b22_terminal_no_read_detail))
            }
            return@Column
        }
        when (val load = state.loadState) {
            is TerminalLoadState.Idle, is TerminalLoadState.Loading -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(Icons.Rounded.Terminal, stringResource(R.string.b25_a4_connecting), stringResource(R.string.b25_a4_connecting_detail), isLoading = true)
            }
            is TerminalLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(Icons.Rounded.Warning, stringResource(R.string.b25_a4_unavailable), load.message, primaryLabel = stringResource(R.string.library_rn_1c79d42e902ff431), onPrimaryClick = viewModel::load)
            }
            is TerminalLoadState.Loaded -> {
                if (state.sessions.isEmpty()) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        GoatStateCard(Icons.Rounded.Terminal, stringResource(R.string.b25_a4_none_title), stringResource(R.string.b25_a4_none_detail), primaryLabel = stringResource(R.string.b25_a4_new_session).takeIf { canOperate }, onPrimaryClick = { viewModel.createSession() })
                    }
                } else {
                    val active = state.activeSession
                    Column(modifier = Modifier.weight(1f).fillMaxWidth()) {
                        if (state.sessions.size > 1) {
                            TerminalSessionTabsBar(
                                sessions = state.sessions,
                                activeSessionId = active?.sessionId,
                                onSelect = { flushLiveInput(); viewModel.selectSession(it) },
                                onCreate = if (canOperate) ({ flushLiveInput(); viewModel.createSession() }) else null,
                            )
                        }
                        if (state.showsDisconnectedBanner && active != null) {
                            TerminalConnectionBanner(
                                session = active,
                                ended = state.activeSessionEnded,
                                reconnecting = state.isReconnecting,
                                restarting = state.restartingSessionId != null,
                                canRestart = canOperate,
                                onReconnect = viewModel::reconnectActiveSession,
                                onRestart = viewModel::requestRestartActiveSession,
                            )
                        }

                        TerminalFailedInputsCard(state, viewModel::retryFailedInputs, viewModel::discardFailedInputs)

                        // Transient notifications: Dismiss ONLY clears the banner and never discards queued input.
                        val heldNotice = when {
                            state.heldInputFull -> stringResource(R.string.b22_terminal_queue_full)
                            state.heldInputDropped -> stringResource(R.string.b22_terminal_queue_dropped)
                            else -> null
                        }
                        val activeNotice = heldNotice ?: pasteNotice?.first ?: state.bannerMessage
                        val activeNoticeIsError = heldNotice != null || (pasteNotice?.second ?: state.bannerIsError)
                        if (activeNotice != null) {
                            GoatFeedbackBanner(
                                message = activeNotice, isDanger = activeNoticeIsError, modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                onDismiss = { pasteNotice = null; viewModel.dismissBanner() },
                            )
                        }

                        val interactive = state.acceptsInput && !state.browseMode
                        val showKeyboard: (() -> Unit)? = if (!interactive) null else ({
                            if (inputFocusRequester.requestFocusSafely()) keyboard?.show()
                        })
                        if (active != null) {
                            val activeIds = remember(state.sessions) { state.sessions.mapTo(mutableSetOf()) { it.sessionId } }
                            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                                TerminalPinchBox(font.sizePt, font::set, Modifier.fillMaxSize()) { if (rawOutput != null) key(active.sessionId) { TerminalSurface(
                                    output = rawOutput,
                                    grid = active.dimensions,
                                    fontSizePt = font.sizePt,
                                    readOnly = !canOperate,
                                    composingText = if (state.liveInputEnabled) liveInput.pending else state.commandInput,
                                    scrollToBottom = state.pendingScrollToBottomSessionId == active.sessionId,
                                    onScrolledToBottom = viewModel::consumeScrollToBottom,
                                    onReply = { viewModel.sendTerminalReply(active.sessionId, it) },
                                    onGridMeasured = viewModel::resizeActiveSession,
                                    onOpenLink = { if (it.hidden) linkToConfirm = it.url else openLink(it.url) },
                                    onCopy = { text ->
                                        if (clipboard.copy(text)) pasteNotice = context.getString(R.string.b25_a4_program_copied) to false
                                    },
                                    onRequestKeyboard = showKeyboard,
                                    controller = surface,
                                    modifier = Modifier.fillMaxSize(),
                                ) } else TerminalViewportCard(
                                    session = active,
                                    activeSessionIds = activeIds,
                                    softWrapEnabled = state.softWrapEnabled,
                                    pendingScrollToBottom = state.pendingScrollToBottomSessionId == active.sessionId,
                                    onScrollToBottomConsumed = viewModel::consumeScrollToBottom,
                                    commandPreview = state.commandInput,
                                    livePending = if (state.liveInputEnabled) liveInput.pending else null,
                                    fontSizePt = font.sizePt,
                                    onOpenLink = openLink,
                                    showCursor = !state.browseMode,
                                    onRequestFocus = showKeyboard,
                                    onViewportResized = viewModel::resizeActiveSession,
                                    modifier = Modifier.fillMaxSize(),
                                ) }
                                if (state.isActiveReconnecting && canOperate) {
                                    TerminalReconnectPill(state.activeHeldInputCount, Modifier.align(Alignment.TopStart).padding(8.dp))
                                }
                                state.localGrid?.takeIf { state.showsFitPill && canOperate }?.let { grid ->
                                    TerminalFitPill(
                                        grid = grid,
                                        label = stringResource(R.string.b25_a4_fit, grid.cols, grid.rows),
                                        onFit = viewModel::fitActiveSession,
                                        modifier = Modifier.align(Alignment.TopEnd).padding(8.dp),
                                    )
                                }
                            }
                        }

                        TerminalInputArea(
                            state = state,
                            viewModel = viewModel,
                            liveInput = liveInput,
                            interactive = interactive,
                            focusRequester = inputFocusRequester,
                            focusAfterBrowse = pendingFocusAfterBrowse,
                            onFocusAfterBrowse = { pendingFocusAfterBrowse = it },
                            onPaste = pasteFromClipboard,
                            onFlush = flushLiveInput,
                            onOpenCompose = { flushLiveInput(); showComposeSheet = true },
                            onToggleBrowse = toggleBrowse,
                            onAttachOutput = openAttachSheet,
                        )
                    }
                }
            }
        }
    }
}
