package si.goat.mobile.ui.features.bots

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.SmartToy
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.Dp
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
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme

@Composable
fun BotsScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onSelectBot: (BotSummary) -> Unit = { bot -> onOpenThread("bot:${bot.id}") },
    viewModel: BotsViewModel? = null,
    bottomContentPadding: Dp = 16.dp,
    modifier: Modifier = Modifier,
) {
    val activeViewModel = viewModel ?: rememberLocalBotsViewModel(coreClient, onOpenThread)
    val state by activeViewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors

    val quickPromptBot = state.quickPromptBot
    if (quickPromptBot != null) {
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

    val (pinnedBots, unpinnedBots) = remember(state.visibleBots, state.pinnedBotIds) {
        partitionBotRoster(state.visibleBots, state.pinnedBotIds)
    }
    val canPinMore = pinnedBots.size < MAX_PINNED_BOTS

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
        contentPadding = PaddingValues(top = 8.dp, bottom = bottomContentPadding + 16.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (state.feedbackMessage != null && state.quickPromptBot == null) {
            item(key = "bots-feedback", contentType = "feedback") {
                Box(modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
                    GoatFeedbackBanner(
                        message = state.feedbackMessage.orEmpty(),
                        isWarning = true,
                        onDismiss = activeViewModel::dismissFeedback,
                    )
                }
            }
        }

        if (state.visibleBots.isEmpty()) {
            item(key = "bots-filtered-empty", contentType = "empty") {
                Box(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Outlined.SmartToy,
                        headline = "No matching bots",
                        detail = "No bots match your current machine or filter selection.",
                        primaryLabel = "Reset filters",
                        onPrimaryClick = activeViewModel::clearFilters,
                    )
                }
            }
        } else {
            item(key = "bots-pinned-hero", contentType = "pinned-hero") {
                BotsPinnedHeroGrid(
                    pinnedBots = pinnedBots,
                    showHeroStatus = pinnedBots.size == 1,
                    onSelectBot = onSelectBot,
                    onQuickPrompt = activeViewModel::openQuickPrompt,
                    onUnpin = activeViewModel::togglePinBot,
                )
            }

            if (unpinnedBots.isNotEmpty()) {
                item(key = "bots-section-header", contentType = "section-header") {
                    BotsListSectionTitle("Bots")
                }
                items(
                    items = unpinnedBots,
                    key = { bot -> "bot:${bot.id}" },
                    contentType = { "bot-row" },
                ) { bot ->
                    BotPairedListRow(
                        bot = bot,
                        canPin = canPinMore,
                        onOpen = { onSelectBot(bot) },
                        onQuickPrompt = { activeViewModel.openQuickPrompt(bot) },
                        onPin = { activeViewModel.togglePinBot(bot.id) },
                    )
                }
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
    onOpenPairing: () -> Unit,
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
                primaryLabel = stringResource(R.string.action_pair_machine),
                onPrimaryClick = onOpenPairing,
                secondaryLabel = if (isError) "Retry" else null,
                onSecondaryClick = if (isError) onRetry else null,
            )
        }
    }
}
