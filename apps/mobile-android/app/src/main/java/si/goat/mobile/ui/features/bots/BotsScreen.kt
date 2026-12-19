package si.goat.mobile.ui.features.bots

import si.goat.mobile.ui.workspace.LocalWorkspaceDockClearance
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.SmartToy
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.R
import si.goat.mobile.core.BotSummary
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens
import si.goat.mobile.ui.workspace.LocalWorkspacePaneVisible

@Composable
fun BotsScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: (() -> Unit)?,
    onOpenThread: (String) -> Unit,
    // Null leaves bot cards without a tap target (the shell passes null until GoatBot is registered).
    onSelectBot: ((BotSummary) -> Unit)? = null,
    viewModel: BotsViewModel? = null,
    modifier: Modifier = Modifier,
) {
    val activeViewModel = viewModel ?: rememberLocalBotsViewModel(coreClient, onOpenThread)
    val state by activeViewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors

    val quickPromptBot = state.quickPromptBot
    // A retained tab hidden behind another keeps its sheet state but not its window (WorkspaceTabPanes).
    if (quickPromptBot != null && LocalWorkspacePaneVisible.current) {
        BotQuickPromptSheet(
            bot = quickPromptBot,
            promptText = state.quickPromptText,
            isLaunching = state.isLaunchingPrompt,
            errorMessage = state.feedbackMessage,
            onPromptChange = activeViewModel::updateQuickPromptText,
            onLaunch = activeViewModel::submitQuickPrompt,
            onDismiss = activeViewModel::dismissQuickPrompt,
        )
    }

    if (state.isLoading && state.allBots.isEmpty()) {
        Box(
            modifier = modifier
                .fillMaxSize()
                .background(colors.screen)
                .padding(24.dp),
            contentAlignment = Alignment.Center,
        ) {
            GoatStateCard(
                icon = Icons.Outlined.SmartToy,
                headline = "Loading bots",
                detail = "Syncing active agents and schedules from connected environments.",
                isLoading = true,
            )
        }
        return
    }

    if (state.allBots.isEmpty()) {
        BotsEmptyOrErrorState(
            connectionState = state.connectionState,
            feedbackMessage = state.feedbackMessage,
            onDismissFeedback = activeViewModel::dismissFeedback,
            onOpenPairing = onOpenPairing,
            onRetry = activeViewModel::refresh,
            modifier = modifier,
        )
        return
    }

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
        // RN's list clearance above the floating dock (BotsTabScreen.tsx:784); 16 outside the phone shell.
        contentPadding = PaddingValues(start = 16.dp, top = 16.dp, end = 16.dp, bottom = maxOf(16.dp, LocalWorkspaceDockClearance.current)),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item(key = "bots-controls", contentType = "controls") {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                GoatSearchField(
                    query = state.searchQuery,
                    placeholder = "Search bots or routines",
                    onQueryChange = activeViewModel::updateSearchQuery,
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    GoatFilterPill(
                        label = "Owned agents only",
                        selected = state.ownedAgentsOnly,
                        onClick = activeViewModel::toggleOwnedAgentsOnly,
                    )
                    Text(
                        text = "${state.activeRunningCount} running · ${state.totalScheduleCount} routines",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                    )
                }
            }
        }

        if (state.feedbackMessage != null && state.quickPromptBot == null) {
            item(key = "bots-feedback", contentType = "feedback") {
                GoatFeedbackBanner(
                    message = state.feedbackMessage.orEmpty(),
                    isWarning = true,
                    onDismiss = activeViewModel::dismissFeedback,
                )
            }
        }

        if (state.visibleBots.isEmpty()) {
            item(key = "bots-filtered-empty", contentType = "empty") {
                GoatStateCard(
                    icon = Icons.Outlined.SmartToy,
                    headline = "No matching bots",
                    detail = "No bots match your current search or ownership filter.",
                    primaryLabel = "Reset filters",
                    onPrimaryClick = activeViewModel::clearFilters,
                )
            }
        } else {
            items(
                items = state.visibleBots,
                key = { bot -> "bot:${bot.id}" },
                contentType = { "bot-card" },
            ) { bot ->
                BotRosterCard(
                    bot = bot,
                    onOpenThread = onSelectBot?.let { select -> { select(bot) } },
                    onQuickPrompt = { activeViewModel.openQuickPrompt(bot) },
                )
            }
        }
    }
}

@Composable
private fun rememberLocalBotsViewModel(
    coreClient: GoatCoreClient,
    onOpenThread: (String) -> Unit,
): BotsViewModel {
    val latestOpenThread by rememberUpdatedState(onOpenThread)
    val vmScope = remember(coreClient) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    return remember(coreClient, vmScope) {
        BotsViewModel(
            coreClient = coreClient,
            scope = vmScope,
            onOpenThread = { threadId -> latestOpenThread(threadId) },
        )
    }
}

@Composable
private fun BotsEmptyOrErrorState(
    connectionState: CoreConnectionState,
    feedbackMessage: String?,
    onDismissFeedback: () -> Unit,
    onOpenPairing: (() -> Unit)?,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val isError = connectionState is CoreConnectionState.Error ||
        connectionState is CoreConnectionState.AuthExpired
    val headline = when (connectionState) {
        is CoreConnectionState.Unbound -> "No bots connected yet"
        is CoreConnectionState.Disconnected -> "Pair a GOAT 2 host"
        is CoreConnectionState.Connecting -> "Connecting to ${connectionState.targetLabel}"
        is CoreConnectionState.Reconnecting -> "Reconnecting to ${connectionState.targetLabel}"
        is CoreConnectionState.AuthExpired -> "Session expired on ${connectionState.environmentName}"
        is CoreConnectionState.Connected -> "No active bots on ${connectionState.environmentName}"
        is CoreConnectionState.Error -> "Could not load bot roster"
    }
    val detail = when (connectionState) {
        is CoreConnectionState.Unbound -> connectionState.reason
        is CoreConnectionState.Error -> connectionState.message
        is CoreConnectionState.AuthExpired -> connectionState.message
        else -> "Pair a desktop or cloud environment to monitor bots, schedules, and quick-launch runs."
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (feedbackMessage != null) {
                GoatFeedbackBanner(
                    message = feedbackMessage,
                    isWarning = true,
                    onDismiss = onDismissFeedback,
                )
            }
            GoatStateCard(
                icon = if (isError) Icons.Outlined.ErrorOutline else Icons.Outlined.SmartToy,
                headline = headline,
                detail = detail,
                // Pairing shows only while its route is registered; Retry then takes the primary slot.
                primaryLabel = if (onOpenPairing != null) stringResource(R.string.action_pair_machine) else if (isError) "Retry" else null,
                onPrimaryClick = onOpenPairing ?: if (isError) onRetry else null,
                secondaryLabel = if (isError && onOpenPairing != null) "Retry" else null,
                onSecondaryClick = if (isError && onOpenPairing != null) onRetry else null,
            )
        }
    }
}
