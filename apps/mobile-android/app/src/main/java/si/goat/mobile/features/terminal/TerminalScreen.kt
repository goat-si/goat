package si.goat.mobile.features.terminal

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.WrapText
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val storeHolder: TerminalDestinationStoreHolder = viewModel()
    val destinationKey = "terminal:${coreClient::class.java.name}:${threadId.orEmpty()}"
    val viewModel = remember(storeHolder, destinationKey) {
        val store = storeHolder.storeFor(destinationKey)
        ViewModelProvider(
            store,
            TerminalViewModel.factory(threadId = threadId, coreClient = coreClient),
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
                    Text("Kill Session", color = colors.danger)
                }
            },
            dismissButton = {
                TextButton(onClick = viewModel::cancelKillSession) {
                    Text("Cancel", color = colors.foreground)
                }
            },
        )
    }

    val hasActiveSession = state.activeSession != null

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        // PHIL-04 invariant header silhouette: all action slots stay fixed, dimmed in place when unavailable.
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = dismissDestination, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back", tint = colors.foreground)
            }
            Text(
                text = "Terminal",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f).padding(horizontal = 8.dp),
            )
            IconButton(
                onClick = viewModel::toggleSoftWrap,
                enabled = hasActiveSession,
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .semantics {
                        stateDescription = if (state.softWrapEnabled) "Wrapped" else "Horizontal scroll"
                    },
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.WrapText,
                    contentDescription = if (state.softWrapEnabled) {
                        "Disable line wrap"
                    } else {
                        "Enable line wrap"
                    },
                    tint = when {
                        !hasActiveSession -> colors.foregroundTertiary
                        state.softWrapEnabled -> colors.foreground
                        else -> colors.foregroundMuted
                    },
                )
            }
            IconButton(
                onClick = {
                    viewModel.copyActiveSessionOutput()?.let { text ->
                        clipboard.setText(AnnotatedString(text))
                    }
                },
                enabled = hasActiveSession,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.ContentCopy,
                    contentDescription = "Copy terminal output",
                    tint = if (hasActiveSession) colors.foreground else colors.foregroundTertiary,
                )
            }
            IconButton(
                onClick = viewModel::clearScrollback,
                enabled = hasActiveSession,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.DeleteOutline,
                    contentDescription = "Clear scrollback",
                    tint = if (hasActiveSession) colors.foreground else colors.foregroundTertiary,
                )
            }
            IconButton(
                onClick = viewModel::requestKillActiveSession,
                enabled = hasActiveSession,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = "Kill session",
                    tint = if (hasActiveSession) colors.danger else colors.foregroundTertiary,
                )
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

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
                    primaryLabel = "Retry",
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
                    TerminalSessionTabsBar(
                        sessions = state.sessions,
                        activeSessionId = state.activeSession?.sessionId,
                        onSelect = viewModel::selectSession,
                        onCreate = { viewModel.createSession() },
                    )
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

                    Column(
                        modifier = Modifier.weight(1f).fillMaxWidth().padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        val active = state.activeSession
                        if (state.showsDisconnectedBanner && active != null) {
                            Surface(
                                shape = RoundedCornerShape(GoatTokens.CardRadius),
                                color = colors.card,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.warningBorder),
                                modifier = Modifier.fillMaxWidth(),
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
                                        Text(if (state.isReconnecting) "Reconnecting…" else "Reconnect")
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
                                modifier = Modifier.fillMaxWidth(),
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
                                            Text("Retry")
                                        }
                                        OutlinedButton(
                                            onClick = viewModel::discardFailedInputs,
                                            shape = RoundedCornerShape(10.dp),
                                            border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
                                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                        ) {
                                            Text("Discard", color = colors.danger)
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
                            )
                        }
                        if (active != null) {
                            val activeIds = remember(state.sessions) { state.sessions.mapTo(mutableSetOf()) { it.sessionId } }
                            TerminalViewportCard(
                                session = active,
                                activeSessionIds = activeIds,
                                softWrapEnabled = state.softWrapEnabled,
                                pendingScrollToBottom = state.pendingScrollToBottomSessionId == active.sessionId,
                                onScrollToBottomConsumed = viewModel::consumeScrollToBottom,
                                modifier = Modifier.weight(1f),
                            )
                        }
                        val interactive = active?.status?.isInteractive == true
                        TerminalQuickKeysRow(
                            enabled = interactive,
                            ctrlModifierActive = state.ctrlModifierActive,
                            onToggleCtrlModifier = viewModel::toggleCtrlModifier,
                            onSendKey = viewModel::sendQuickKey,
                        )
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            OutlinedTextField(
                                value = state.commandInput,
                                onValueChange = viewModel::updateCommandInput,
                                enabled = interactive,
                                singleLine = true,
                                placeholder = {
                                    Text(
                                        text = if (state.ctrlModifierActive) {
                                            "Ctrl+ key (type a letter)…"
                                        } else {
                                            "Command or Enter…"
                                        },
                                        color = colors.foregroundTertiary,
                                    )
                                },
                                textStyle = GoatTokens.MonoStyle,
                                keyboardOptions = KeyboardOptions(
                                    keyboardType = KeyboardType.Ascii,
                                    autoCorrectEnabled = false,
                                    imeAction = ImeAction.Send,
                                ),
                                keyboardActions = KeyboardActions(
                                    onSend = { viewModel.submitCommand() },
                                ),
                                shape = RoundedCornerShape(12.dp),
                                colors = OutlinedTextFieldDefaults.colors(
                                    focusedBorderColor = colors.focus,
                                    unfocusedBorderColor = colors.border,
                                    focusedContainerColor = colors.groupedCard,
                                    unfocusedContainerColor = colors.groupedCard,
                                    focusedTextColor = colors.foreground,
                                    unfocusedTextColor = colors.foreground,
                                ),
                                modifier = Modifier.weight(1f),
                            )
                            Button(
                                onClick = viewModel::submitCommand,
                                enabled = interactive,
                                shape = RoundedCornerShape(12.dp),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = colors.primary,
                                    contentColor = colors.onPrimary,
                                ),
                                modifier = Modifier
                                    .widthIn(min = 76.dp)
                                    .height(GoatTokens.MinTouchTarget),
                            ) {
                                Text("Send")
                            }
                        }
                    }
                }
            }
        }
    }
}
