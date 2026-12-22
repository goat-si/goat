package si.goat.mobile.features.devtools.terminal

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.WrapText
import androidx.compose.material.icons.outlined.Edit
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
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.liveview.devicepreview.isGoatEntryOnTop
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.LocalGoatEntryKey
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatMenuGroup
import si.goat.mobile.designsystem.components.GoatMenuItem
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Retains per-destination [ViewModelStore]s across configuration changes and compact/split layout
 * relocations, clearing only on explicit user dismissal or Activity destruction.
 */
internal class TerminalDestinationStoreHolder : ViewModel() {
    private val stores = mutableMapOf<String, ViewModelStore>()

    fun storeFor(key: String): ViewModelStore = stores.getOrPut(key) { ViewModelStore() }

    fun clear(key: String) {
        stores.remove(key)?.clear()
    }

    override fun onCleared() {
        stores.values.forEach { it.clear() }
        stores.clear()
        super.onCleared()
    }
}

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
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val uiScope = rememberCoroutineScope()
    val inputFocusRequester = remember { FocusRequester() }
    var pendingFocusAfterBrowse by remember { mutableStateOf(false) }
    var showComposeSheet by remember { mutableStateOf(false) }
    var isPasting by remember { mutableStateOf(false) }
    var pasteNotice by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    val context = LocalContext.current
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

    if (state.pendingKillSessionId != null) {
        AlertDialog(
            onDismissRequest = viewModel::cancelKillSession,
            containerColor = colors.card,
            title = { Text("Kill terminal session?", color = colors.foreground) },
            text = { Text("Closes the remote PTY session and discards its active scrollback.", color = colors.foregroundMuted) },
            confirmButton = { TextButton(onClick = viewModel::confirmKillSession) { Text(stringResource(R.string.terminal_kill_session), color = colors.danger) } },
            dismissButton = { TextButton(onClick = viewModel::cancelKillSession) { Text(stringResource(R.string.bot_roster_cancel), color = colors.foreground) } },
        )
    }

    if (state.pendingRestartSessionId != null) {
        AlertDialog(
            onDismissRequest = viewModel::cancelRestartSession,
            containerColor = colors.card,
            title = { Text(TerminalStrings.restartTitle, color = colors.foreground) },
            text = { Text(TerminalStrings.restartBody, color = colors.foregroundMuted) },
            confirmButton = { TextButton(onClick = viewModel::confirmRestartSession) { Text(TerminalStrings.restart, color = colors.danger) } },
            dismissButton = { TextButton(onClick = viewModel::cancelRestartSession) { Text(stringResource(R.string.bot_roster_cancel), color = colors.foreground) } },
        )
    }

    val activeSession = state.activeSession
    val hasActiveSession = activeSession != null
    val canPasteToSession = activeSession?.status?.isInteractive == true && !state.browseMode && state.restartingSessionId == null
    // One field per terminal: text still being composed for one shell can never end up in another.
    val liveInput = remember(viewModel, activeSession?.sessionId) { TerminalLiveInput() }
    // Composed text belongs in front of whatever comes next: a key, a paste, or leaving this terminal.
    val flushLiveInput: () -> Unit = { liveInput.flush().takeIf { it.isNotEmpty() }?.let(viewModel::sendLiveInput) }
    val headerSubtitle = projectSubtitle?.takeIf { it.isNotBlank() }
        ?: activeSession?.cwd?.trimEnd('/')?.substringAfterLast('/')?.takeIf { it.isNotBlank() }

    val pasteFromClipboard: () -> Unit = {
        flushLiveInput()
        val session = activeSession
        val raw = clipboard.getText()?.text.orEmpty()
        if (isPasting) {
            Unit
        } else if (session == null || !session.status.isInteractive || state.browseMode) {
            pasteNotice = "Terminal session is not ready for paste." to true
        } else if (raw.isEmpty()) {
            pasteNotice = "Clipboard is empty." to false
        } else {
            val encoded = encodeTerminalPlainPaste(raw)
            isPasting = true
            uiScope.launch {
                try {
                    when (val res = sendTerminalChunkedPayload(coreClient, session.sessionId, encoded)) {
                        is CoreValueResult.Success -> pasteNotice = null
                        is CoreValueResult.Failure -> pasteNotice = res.message to true
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Throwable) {
                    pasteNotice = (error.message ?: "Could not send paste.") to true
                } finally {
                    isPasting = false
                }
            }
        }
    }

    val openLink: (String) -> Unit = remember(uriHandler) {
        { url -> if (runCatching { uriHandler.openUri(url) }.isFailure) pasteNotice = TerminalStrings.linkFailed to true }
    }
    val openAttachSheet: () -> Unit = {
        val lines = terminalAttachableLines(activeSession?.outputLines.orEmpty())
        if (lines.isEmpty()) pasteNotice = TerminalStrings.attachEmpty to false else attachLines = lines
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
                    pasteNotice = TerminalStrings.attachUnavailable to true
                } else {
                    attachTerminalOutputToDraft(drafts, threadKey, terminalAttachmentText(activeSession?.metadata?.title ?: TerminalStrings.attachTitle, selected))
                    dismissDestination()
                }
            },
        )
    }

    if (showComposeSheet && activeSession != null) {
        TerminalComposeSheet(
            onDismiss = { showComposeSheet = false },
            onSendPayload = { payload ->
                sendTerminalChunkedPayload(coreClient, activeSession.sessionId, payload)
            },
        )
    }

    val openNewTerminalLabel = stringResource(R.string.threads_terminals_open_new)
    val disableLineWrapLabel = stringResource(R.string.rich_code_disable_line_wrap)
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
        openNewTerminalLabel,
        disableLineWrapLabel,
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
                                subtitle = "${session.status.label} · $folder",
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
                    subtitle = headerSubtitle?.let { "Start another shell in $it" } ?: "Start another shell",
                    icon = Icons.Rounded.Add,
                    onClick = { flushLiveInput(); viewModel.createSession() },
                ),
            )
            add(
                GoatMenuAction(
                    id = "terminal-open-tui",
                    title = TerminalTuiStrings.openTuiTitle(activeLocale),
                    subtitle = TerminalTuiStrings.openTuiSubtitle(activeLocale),
                    icon = Icons.Rounded.Terminal,
                    onClick = { flushLiveInput(); viewModel.openTuiSession() },
                ),
            )
            add(
                GoatMenuGroup(
                    id = "terminal-tools",
                    inline = true,
                    items = listOf(
                        GoatMenuAction(
                            id = "terminal-paste",
                            title = "Paste",
                            icon = Icons.Rounded.ContentPaste,
                            enabled = canPasteToSession,
                            onClick = pasteFromClipboard,
                        ),
                        GoatMenuAction(
                            id = "terminal-compose",
                            title = "Compose command",
                            subtitle = "Multi-line bracketed paste",
                            icon = Icons.Outlined.Edit,
                            enabled = canPasteToSession,
                            onClick = { flushLiveInput(); showComposeSheet = true },
                        ),
                        GoatMenuAction(
                            id = "terminal-live-input",
                            title = TerminalStrings.typeDirectly,
                            subtitle = TerminalStrings.typeDirectlySubtitle,
                            icon = Icons.Rounded.Keyboard,
                            enabled = hasActiveSession,
                            selected = state.liveInputEnabled,
                            onClick = { flushLiveInput(); viewModel.toggleLiveInput() },
                        ),
                        GoatMenuAction(
                            id = "terminal-attach",
                            title = TerminalStrings.attachOutput,
                            icon = Icons.Rounded.AttachFile,
                            enabled = hasActiveSession,
                            onClick = openAttachSheet,
                        ),
                        GoatMenuAction(
                            id = "terminal-copy",
                            title = "Copy output",
                            icon = Icons.Rounded.ContentCopy,
                            enabled = hasActiveSession,
                            onClick = {
                                viewModel.copyActiveSessionOutput()?.let { text ->
                                    clipboard.setText(AnnotatedString(text))
                                }
                            },
                        ),
                        GoatMenuAction(
                            id = "terminal-wrap",
                            title = if (state.softWrapEnabled) disableLineWrapLabel else "Enable line wrap",
                            icon = Icons.AutoMirrored.Rounded.WrapText,
                            enabled = hasActiveSession,
                            selected = state.softWrapEnabled,
                            onClick = viewModel::toggleSoftWrap,
                        ),
                        GoatMenuAction(
                            id = "terminal-text-smaller",
                            title = TerminalStrings.textSmaller,
                            subtitle = TerminalStrings.textSize(font.sizePt),
                            icon = Icons.Rounded.TextDecrease,
                            enabled = font.sizePt > TerminalFontSize.MIN_PT,
                            onClick = { font.step(-1) },
                        ),
                        GoatMenuAction(
                            id = "terminal-text-larger",
                            title = TerminalStrings.textLarger,
                            subtitle = TerminalStrings.textSize(font.sizePt),
                            icon = Icons.Rounded.TextIncrease,
                            enabled = font.sizePt < TerminalFontSize.MAX_PT,
                            onClick = { font.step(1) },
                        ),
                        GoatMenuAction(
                            id = "terminal-clear",
                            title = clearScrollbackLabel,
                            icon = Icons.Rounded.DeleteOutline,
                            enabled = hasActiveSession,
                            onClick = viewModel::clearScrollback,
                        ),
                    ),
                ),
            )
            add(
                GoatMenuAction(
                    id = "terminal-restart",
                    title = TerminalStrings.restart,
                    subtitle = TerminalStrings.restartSubtitle,
                    icon = Icons.Rounded.RestartAlt,
                    enabled = hasActiveSession && state.restartingSessionId == null,
                    destructive = true,
                    onClick = viewModel::requestRestartActiveSession,
                ),
            )
            add(
                GoatMenuAction(
                    id = "terminal-close",
                    title = "Close terminal",
                    subtitle = "Stops its shell and clears its history",
                    icon = Icons.Rounded.Close,
                    enabled = hasActiveSession,
                    destructive = true,
                    onClick = viewModel::requestKillActiveSession,
                ),
            )
        }
    }

    Column(
        modifier = modifier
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
            onToggleBrowseMode = {
                if (!state.browseMode) {
                    flushLiveInput()
                    keyboard?.hide()
                } else {
                    pendingFocusAfterBrowse = true
                }
                viewModel.toggleBrowseMode()
            },
        )

        when (val load = state.loadState) {
            is TerminalLoadState.Idle, is TerminalLoadState.Loading -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(Icons.Rounded.Terminal, "Connecting terminal sessions", "Loading remote PTY sessions from active host.", isLoading = true)
            }
            is TerminalLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(Icons.Rounded.Warning, "Terminal unavailable", load.message, primaryLabel = stringResource(R.string.library_rn_1c79d42e902ff431), onPrimaryClick = viewModel::load)
            }
            is TerminalLoadState.Loaded -> {
                if (state.sessions.isEmpty()) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        GoatStateCard(Icons.Rounded.Terminal, "No active terminal sessions", "Start a remote shell session on the active GOAT host.", primaryLabel = "New session", onPrimaryClick = { viewModel.createSession() })
                    }
                } else {
                    val active = state.activeSession
                    Column(modifier = Modifier.weight(1f).fillMaxWidth()) {
                        if (state.sessions.size > 1) {
                            TerminalSessionTabsBar(
                                sessions = state.sessions,
                                activeSessionId = active?.sessionId,
                                onSelect = { flushLiveInput(); viewModel.selectSession(it) },
                                onCreate = { flushLiveInput(); viewModel.createSession() },
                            )
                        }
                        if (state.showsDisconnectedBanner && active != null) {
                            TerminalConnectionBanner(
                                session = active,
                                ended = state.activeSessionEnded,
                                reconnecting = state.isReconnecting,
                                restarting = state.restartingSessionId != null,
                                onReconnect = viewModel::reconnectActiveSession,
                                onRestart = viewModel::requestRestartActiveSession,
                            )
                        }

                        // Persistent queue recovery card, strictly separate from transient notifications.
                        if (state.activeFailedQueuedCount > 0) {
                            Surface(
                                shape = RoundedCornerShape(GoatTokens.CardRadius),
                                color = colors.dangerSurface,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 12.dp, vertical = 6.dp),
                            ) {
                                Column(
                                    modifier = Modifier.padding(12.dp),
                                    verticalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Text(
                                        text = "${state.activeFailedQueueError ?: "Terminal send failed."} (${state.activeFailedQueuedCount} queued input(s) preserved)",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = colors.danger,
                                    )
                                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        Button(
                                            onClick = viewModel::retryFailedInputs,
                                            shape = RoundedCornerShape(10.dp),
                                            colors = ButtonDefaults.buttonColors(
                                                containerColor = colors.primary,
                                                contentColor = colors.onPrimary,
                                            ),
                                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                        ) {
                                            Text(stringResource(R.string.library_rn_1c79d42e902ff431))
                                        }
                                        OutlinedButton(
                                            onClick = viewModel::discardFailedInputs,
                                            shape = RoundedCornerShape(10.dp),
                                            border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
                                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                        ) {
                                            Text(stringResource(R.string.library_rn_bf5602410d695db3), color = colors.danger)
                                        }
                                    }
                                }
                            }
                        }

                        // Transient notifications: Dismiss ONLY clears the banner and never discards queued input.
                        val activeNotice = pasteNotice?.first ?: state.bannerMessage
                        val activeNoticeIsError = if (pasteNotice != null) pasteNotice!!.second else state.bannerIsError
                        if (activeNotice != null) {
                            GoatFeedbackBanner(
                                message = activeNotice,
                                isDanger = activeNoticeIsError,
                                onDismiss = { pasteNotice = null; viewModel.dismissBanner() },
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                            )
                        }

                        val interactive = active?.status?.isInteractive == true && !state.browseMode && state.restartingSessionId == null
                        if (active != null) {
                            val activeIds = remember(state.sessions) { state.sessions.mapTo(mutableSetOf()) { it.sessionId } }
                            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                                TerminalViewportCard(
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
                                    onRequestFocus = if (interactive) {
                                        {
                                            inputFocusRequester.requestFocus()
                                            keyboard?.show()
                                        }
                                    } else {
                                        null
                                    },
                                    onViewportResized = viewModel::resizeActiveSession,
                                    modifier = Modifier.fillMaxSize(),
                                )
                                state.localGrid?.takeIf { state.showsFitPill }?.let { grid ->
                                    TerminalFitPill(
                                        grid = grid,
                                        label = TerminalStrings.fit(grid.cols, grid.rows),
                                        onFit = viewModel::fitActiveSession,
                                        modifier = Modifier.align(Alignment.TopEnd).padding(8.dp),
                                    )
                                }
                            }
                        }

                        if (state.browseMode) {
                            TerminalBrowseModeBar(
                                onExitBrowseMode = {
                                    pendingFocusAfterBrowse = true
                                    viewModel.exitBrowseMode()
                                },
                                onAttachOutput = openAttachSheet,
                            )
                        } else {
                            LaunchedEffect(pendingFocusAfterBrowse) {
                                if (pendingFocusAfterBrowse) {
                                    pendingFocusAfterBrowse = false
                                    runCatching { inputFocusRequester.requestFocus() }
                                    keyboard?.show()
                                }
                            }
                            // Lightweight inline terminal input receiver feeding directly into the PTY while
                            // preserving a clean full-bleed canvas (command text renders inline on the prompt
                            // line inside TerminalViewportCard) and TalkBack / contact-sheet accessibility.
                            if (state.liveInputEnabled) TerminalLiveInputField(
                                input = liveInput,
                                enabled = interactive,
                                keyboardOptions = TERMINAL_KEYBOARD,
                                onKeys = { keys ->
                                    val modified = viewModel.uiState.value.pendingModifier != null
                                    val wantsPaste = viewModel.sendLiveInput(keys)
                                    if (modified) liveInput.reset()
                                    if (wantsPaste) pasteFromClipboard()
                                },
                                onPasteShortcut = pasteFromClipboard,
                                modifier = Modifier.focusRequester(inputFocusRequester),
                            ) else BasicTextField(
                                value = state.commandInput,
                                onValueChange = viewModel::updateCommandInput,
                                enabled = interactive,
                                singleLine = true,
                                textStyle = GoatTokens.MonoStyle.copy(color = Color.Transparent),
                                cursorBrush = SolidColor(Color.Transparent),
                                keyboardOptions = TERMINAL_KEYBOARD,
                                keyboardActions = KeyboardActions(
                                    onSend = { viewModel.submitCommand() },
                                ),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .focusRequester(inputFocusRequester)
                                    .padding(horizontal = 12.dp)
                                    .semantics {
                                        contentDescription = if (state.ctrlModifierActive) {
                                            "Ctrl+ key (type a letter)…"
                                        } else {
                                            "Command or Enter…"
                                        }
                                    },
                                decorationBox = { inner ->
                                    Box(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .heightIn(min = if (state.ctrlModifierActive && state.commandInput.isEmpty()) 24.dp else 1.dp),
                                        contentAlignment = Alignment.CenterStart,
                                    ) {
                                        if (state.ctrlModifierActive && state.commandInput.isEmpty()) {
                                            Text(
                                                text = "Ctrl+ key (type a letter)…",
                                                style = GoatTokens.MonoStyle,
                                                color = colors.foregroundMuted,
                                            )
                                        }
                                        Box(modifier = Modifier.alpha(0f)) { inner() }
                                    }
                                },
                            )
                            TerminalQuickKeysRow(
                                enabled = interactive,
                                platform = viewModel.hostPlatform(),
                                activeModifier = state.pendingModifier,
                                onToggleModifier = { flushLiveInput(); viewModel.toggleModifier(it) },
                                onSendKey = { flushLiveInput(); viewModel.sendQuickKey(it) },
                                onPaste = pasteFromClipboard,
                                onClear = viewModel::clearScrollback,
                                onOpenCompose = { flushLiveInput(); showComposeSheet = true },
                                onDismissKeyboard = { keyboard?.hide() },
                            )
                        }
                    }
                }
            }
        }
    }
}

/** Full Unicode keyboard (Korean, CJK) without autocorrect: what is typed is what the shell gets. */
private val TERMINAL_KEYBOARD = KeyboardOptions(
    keyboardType = KeyboardType.Text,
    autoCorrectEnabled = false,
    imeAction = ImeAction.Send,
)

private const val BRACKETED_PASTE_START = "\u001B[200~"
private const val BRACKETED_PASTE_END = "\u001B[201~"
private val UNSAFE_TERMINAL_PASTE_BYTES = Regex("[\\u0000-\\u0008\\u000B\\u000C\\u000E-\\u001F\\u007F]")
private val EMBEDDED_BRACKETED_PASTE_MARKERS = Regex("\\u001B\\[20[01]~")

/**
 * Plain clipboard paste encoding (RN `terminalInput.ts:75-78`, iOS `TerminalControls.swift:112`):
 * strips unsafe control bytes while preserving tabs and Unicode/Korean text, and normalizes newlines to CR.
 */
fun encodeTerminalPlainPaste(text: String): String =
    text.replace(UNSAFE_TERMINAL_PASTE_BYTES, " ").replace("\r\n", "\r").replace('\n', '\r')

/**
 * Bracketed paste encoding for multi-line compose commands (RN `terminalInput.ts:85-97`,
 * iOS `TerminalControls.swift:124-212`): strips embedded bracketed-paste markers and unsafe control
 * bytes so untrusted text cannot break out of bracketed paste mode.
 */
fun encodeTerminalBracketedPaste(text: String, sendEnter: Boolean): String {
    if (text.isEmpty()) return ""
    val sanitized = text
        .replace(EMBEDDED_BRACKETED_PASTE_MARKERS, "")
        .replace(UNSAFE_TERMINAL_PASTE_BYTES, " ")
        .replace("\r\n", "\r")
        .replace('\n', '\r')
    val wrapped = "$BRACKETED_PASTE_START$sanitized$BRACKETED_PASTE_END"
    return if (sendEnter) "$wrapped\r" else wrapped
}

/** Sends a terminal paste payload in UTF-16-safe <= 65,536-unit chunks (RN `ThreadTerminalRouteScreen.tsx:517-530`). */
suspend fun sendTerminalChunkedPayload(
    coreClient: GoatCoreClient,
    sessionId: String,
    payload: String,
): CoreValueResult<TerminalSessionItem> {
    val chunks = LiveGoatCoreClientDevSurfaces.chunkTerminalInputUtf16(payload).filter { it.isNotEmpty() }
    if (chunks.isEmpty()) return CoreValueResult.Failure("Paste payload is empty.")
    var latest: TerminalSessionItem? = null
    for (chunk in chunks) {
        when (val res = coreClient.sendTerminalInput(sessionId, chunk)) {
            is CoreValueResult.Failure -> return res
            is CoreValueResult.Success -> latest = res.value
        }
    }
    return latest?.let { CoreValueResult.Success(it) } ?: CoreValueResult.Failure("Paste send produced no response.")
}
