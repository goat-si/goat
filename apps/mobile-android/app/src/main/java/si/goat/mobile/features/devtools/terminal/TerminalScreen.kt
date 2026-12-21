package si.goat.mobile.features.devtools.terminal

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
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
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.WrapText
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalClipboardManager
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
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.navigation.GoatTerminalTarget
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
    val inputFocusRequester = remember { FocusRequester() }
    var pendingFocusAfterBrowse by remember { mutableStateOf(false) }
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
            text = {
                Text(
                    "Closes the remote PTY session and discards its active scrollback.",
                    color = colors.foregroundMuted,
                )
            },
            confirmButton = {
                TextButton(onClick = viewModel::confirmKillSession) {
                    Text(stringResource(R.string.terminal_kill_session), color = colors.danger)
                }
            },
            dismissButton = {
                TextButton(onClick = viewModel::cancelKillSession) {
                    Text(stringResource(R.string.bot_roster_cancel), color = colors.foreground)
                }
            },
        )
    }

    val activeSession = state.activeSession
    val hasActiveSession = activeSession != null
    val headerSubtitle = projectSubtitle?.takeIf { it.isNotBlank() }
        ?: activeSession?.cwd?.trimEnd('/')?.substringAfterLast('/')?.takeIf { it.isNotBlank() }

    val openNewTerminalLabel = stringResource(R.string.threads_terminals_open_new)
    val disableLineWrapLabel = stringResource(R.string.rich_code_disable_line_wrap)
    val clearScrollbackLabel = stringResource(R.string.terminal_clear_scrollback)
    val optionsMenuItems = remember(
        state.sessions,
        activeSession?.sessionId,
        state.softWrapEnabled,
        hasActiveSession,
        openNewTerminalLabel,
        disableLineWrapLabel,
        clearScrollbackLabel,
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
                                onClick = { viewModel.selectSession(session.sessionId) },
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
                    onClick = { viewModel.createSession() },
                ),
            )
            add(
                GoatMenuGroup(
                    id = "terminal-tools",
                    inline = true,
                    items = listOf(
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
                    keyboard?.hide()
                } else {
                    pendingFocusAfterBrowse = true
                }
                viewModel.toggleBrowseMode()
            },
        )

        when (val load = state.loadState) {
            is TerminalLoadState.Idle, is TerminalLoadState.Loading -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Terminal,
                    headline = "Connecting terminal sessions",
                    detail = "Loading remote PTY sessions from active host.",
                    isLoading = true,
                )
            }
            is TerminalLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Warning,
                    headline = "Terminal unavailable",
                    detail = load.message,
                    primaryLabel = stringResource(R.string.library_rn_1c79d42e902ff431),
                    onPrimaryClick = viewModel::load,
                )
            }
            is TerminalLoadState.Loaded -> {
                if (state.sessions.isEmpty()) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        GoatStateCard(
                            icon = Icons.Rounded.Terminal,
                            headline = "No active terminal sessions",
                            detail = "Start a remote shell session on the active GOAT host.",
                            primaryLabel = "New session",
                            onPrimaryClick = { viewModel.createSession() },
                        )
                    }
                } else {
                    val active = state.activeSession
                    Column(modifier = Modifier.weight(1f).fillMaxWidth()) {
                        if (state.sessions.size > 1) {
                            TerminalSessionTabsBar(
                                sessions = state.sessions,
                                activeSessionId = active?.sessionId,
                                onSelect = viewModel::selectSession,
                                onCreate = { viewModel.createSession() },
                            )
                        }
                        if (state.showsDisconnectedBanner && active != null) {
                            Surface(
                                shape = RoundedCornerShape(GoatTokens.CardRadius),
                                color = colors.card,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.warningBorder),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 12.dp, vertical = 6.dp),
                            ) {
                                Row(
                                    modifier = Modifier.padding(12.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    Icon(Icons.Rounded.WifiOff, contentDescription = null, tint = colors.warning)
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = "Session ${active.status.label.lowercase()}",
                                            style = MaterialTheme.typography.titleMedium,
                                            color = colors.foreground,
                                        )
                                        Text(
                                            text = "Cursor epoch ${active.cursor.epoch} · byte ${active.cursor.byteOffset}",
                                            style = GoatTokens.TabularNumericStyle,
                                            color = colors.foregroundMuted,
                                        )
                                    }
                                    Button(
                                        onClick = viewModel::reconnectActiveSession,
                                        enabled = !state.isReconnecting,
                                        shape = RoundedCornerShape(12.dp),
                                        colors = ButtonDefaults.buttonColors(
                                            containerColor = colors.primary,
                                            contentColor = colors.onPrimary,
                                        ),
                                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                    ) {
                                        Text(
                                            if (state.isReconnecting) stringResource(R.string.threads_status_reconnecting)
                                            else stringResource(R.string.machines_reconnect),
                                        )
                                    }
                                }
                            }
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
                        if (state.bannerMessage != null) {
                            GoatFeedbackBanner(
                                message = state.bannerMessage.orEmpty(),
                                isDanger = state.bannerIsError,
                                onDismiss = viewModel::dismissBanner,
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                            )
                        }

                        val interactive = active?.status?.isInteractive == true && !state.browseMode
                        if (active != null) {
                            val activeIds = remember(state.sessions) { state.sessions.mapTo(mutableSetOf()) { it.sessionId } }
                            TerminalViewportCard(
                                session = active,
                                activeSessionIds = activeIds,
                                softWrapEnabled = state.softWrapEnabled,
                                pendingScrollToBottom = state.pendingScrollToBottomSessionId == active.sessionId,
                                onScrollToBottomConsumed = viewModel::consumeScrollToBottom,
                                commandPreview = state.commandInput,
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
                                modifier = Modifier.weight(1f),
                            )
                        }

                        if (state.browseMode) {
                            TerminalBrowseModeBar(
                                onExitBrowseMode = {
                                    pendingFocusAfterBrowse = true
                                    viewModel.exitBrowseMode()
                                },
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
                            BasicTextField(
                                value = state.commandInput,
                                onValueChange = viewModel::updateCommandInput,
                                enabled = interactive,
                                singleLine = true,
                                textStyle = GoatTokens.MonoStyle.copy(color = Color.Transparent),
                                cursorBrush = SolidColor(Color.Transparent),
                                keyboardOptions = KeyboardOptions(
                                    keyboardType = KeyboardType.Text,
                                    autoCorrectEnabled = false,
                                    imeAction = ImeAction.Send,
                                ),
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
                                ctrlModifierActive = state.ctrlModifierActive,
                                onToggleCtrlModifier = viewModel::toggleCtrlModifier,
                                onSendKey = viewModel::sendQuickKey,
                                onDismissKeyboard = { keyboard?.hide() },
                            )
                        }
                    }
                }
            }
        }
    }
}
