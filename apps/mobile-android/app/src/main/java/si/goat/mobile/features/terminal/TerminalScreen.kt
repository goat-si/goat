package si.goat.mobile.features.terminal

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
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Close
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
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun TerminalScreen(
    threadId: String?,
    coreClient: GoatCoreClient,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val vmScope = remember(coreClient, threadId) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) { onDispose { vmScope.cancel() } }
    val viewModel = remember(coreClient, threadId, vmScope) {
        TerminalViewModel(threadId = threadId, coreClient = coreClient, scope = vmScope)
    }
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

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onNavigateBack, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back", tint = colors.foreground)
            }
            Text(
                text = "Terminal",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f).padding(horizontal = 8.dp),
            )
            if (state.activeSession != null) {
                IconButton(onClick = viewModel::clearScrollback, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.Rounded.DeleteOutline, contentDescription = "Clear scrollback", tint = colors.foreground)
                }
                IconButton(onClick = viewModel::requestKillActiveSession, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.Rounded.Close, contentDescription = "Kill session", tint = colors.danger)
                }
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
                        if (state.bannerMessage != null) {
                            Text(
                                text = state.bannerMessage.orEmpty(),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                        if (active != null) {
                            TerminalViewportCard(
                                session = active,
                                modifier = Modifier.weight(1f),
                            )
                        }
                        val interactive = active?.status?.isInteractive == true
                        TerminalQuickKeysRow(
                            enabled = interactive && !state.isSendingInput,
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
                                placeholder = { Text("Run shell command…", color = colors.foregroundTertiary) },
                                textStyle = GoatTokens.MonoStyle,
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
                                enabled = interactive && state.commandInput.trim().isNotEmpty() && !state.isSendingInput,
                                shape = RoundedCornerShape(12.dp),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = colors.primary,
                                    contentColor = colors.onPrimary,
                                ),
                                modifier = Modifier.height(GoatTokens.MinTouchTarget),
                            ) {
                                Text("Run")
                            }
                        }
                    }
                }
            }
        }
    }
}
