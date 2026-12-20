package si.goat.mobile.ui.features.inbox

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
import androidx.compose.material.icons.outlined.Inbox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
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
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme

@Composable
fun InboxScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    viewModel: InboxViewModel? = null,
    bottomContentPadding: Dp = 16.dp,
    modifier: Modifier = Modifier,
) {
    val activeViewModel = viewModel ?: rememberLocalInboxViewModel(coreClient)
    val state by activeViewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors

    if (state.allItems.isEmpty()) {
        InboxEmptyState(
            connectionState = state.connectionState,
            isLoading = state.isLoading,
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
        contentPadding = PaddingValues(
            start = 16.dp,
            end = 16.dp,
            top = 6.dp,
            bottom = bottomContentPadding + 16.dp,
        ),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        item(key = "inbox-mode-header", contentType = "mode-header") {
            InboxModeHeaderRow(
                needsYouCount = state.needsYouCount,
                viewMode = state.viewMode,
                showModeToggle = state.waitingItems.isNotEmpty() || state.needsYouCount > 0,
                onSelectViewMode = activeViewModel::setViewMode,
            )
        }

        item(key = "inbox-filter-row", contentType = "filter-row") {
            InboxFilterChipRow(
                state = state,
                onSelectMachine = activeViewModel::selectMachine,
                onSelectKindFilter = activeViewModel::setKindFilter,
                onOpenPairing = onOpenPairing,
            )
        }

        val connectionBanner = resolveInboxConnectionBanner(state.connectionState)
        if (connectionBanner != null) {
            item(key = "inbox-connection-banner", contentType = "connection-banner") {
                GoatFeedbackBanner(
                    message = connectionBanner.message,
                    isWarning = connectionBanner.isWarning,
                    isDanger = connectionBanner.isDanger,
                    actionLabel = connectionBanner.actionLabel,
                    onAction = activeViewModel::refresh,
                )
            }
        }

        if (state.feedbackMessage != null) {
            item(key = "inbox-feedback", contentType = "feedback-banner") {
                GoatFeedbackBanner(
                    message = state.feedbackMessage.orEmpty(),
                    isWarning = true,
                    onDismiss = activeViewModel::dismissFeedback,
                )
            }
        }

        if (state.waitingItems.isEmpty()) {
            item(key = "inbox-filtered-empty", contentType = "empty") {
                val hasFilter = state.selectedMachine != null || state.kindFilter != InboxKindFilter.ALL
                GoatStateCard(
                    icon = Icons.Outlined.Inbox,
                    headline = if (hasFilter) "No matching requests" else "Nothing needs you",
                    detail = if (hasFilter) {
                        "Clear the machine or type filter to see all pending requests."
                    } else {
                        "Approvals, questions and sign-in codes from every machine land here."
                    },
                    primaryLabel = if (hasFilter) "Show all" else null,
                    onPrimaryClick = if (hasFilter) {
                        {
                            activeViewModel.selectMachine(null)
                            activeViewModel.setKindFilter(InboxKindFilter.ALL)
                        }
                    } else {
                        null
                    },
                )
            }
        } else if (state.viewMode == InboxViewMode.FOCUS) {
            val focused = resolveFocusInboxItem(state.waitingItems, state.focusIndex)
            if (focused != null) {
                val (item, position) = focused
                item(key = "focus:${item.id}", contentType = "focus-card") {
                    val threadTitle = state.threadTitlesById[item.threadId]
                        ?.takeIf { it.isNotBlank() }
                        ?: item.title
                    InboxFocusModePanel(
                        item = item,
                        position = position,
                        totalCount = state.waitingItems.size,
                        threadTitle = threadTitle,
                        draftAnswer = state.draftAnswers[item.id].orEmpty(),
                        selectedOption = state.selectedOptions[item.id],
                        isInFlight = item.id in state.inFlightItemIds,
                        onRespondApproval = { approve -> activeViewModel.respondApproval(item, approve) },
                        onSelectOption = { option -> activeViewModel.selectAnswerOption(item.id, option) },
                        onDraftAnswerChange = { value -> activeViewModel.updateDraftAnswer(item.id, value) },
                        onSubmitAnswer = { explicit -> activeViewModel.submitAnswer(item.id, explicit) },
                        onSnooze = { activeViewModel.snooze(item.id, "1h") },
                        onUnsnooze = { activeViewModel.unsnooze(item.id) },
                        onNext = activeViewModel::nextFocusItem,
                        onOpenThread = { onOpenThread(item.threadId) },
                    )
                }
            }
        } else {
            items(
                items = state.machineGroups,
                key = { group -> "group:${group.environmentName}" },
                contentType = { "machine-group" },
            ) { group ->
                InboxGroupedMachineCard(
                    group = group,
                    threadTitlesById = state.threadTitlesById,
                    expandedItemId = state.expandedItemId,
                    inFlightItemIds = state.inFlightItemIds,
                    draftAnswers = state.draftAnswers,
                    selectedOptions = state.selectedOptions,
                    onToggleExpand = activeViewModel::toggleExpandedItem,
                    onOpenThread = onOpenThread,
                    onRespondApproval = activeViewModel::respondApproval,
                    onSelectOption = activeViewModel::selectAnswerOption,
                    onDraftAnswerChange = activeViewModel::updateDraftAnswer,
                    onSubmitAnswer = activeViewModel::submitAnswer,
                    onSnooze = { itemId -> activeViewModel.snooze(itemId, "1h") },
                    onUnsnooze = activeViewModel::unsnooze,
                )
            }
        }
    }
}

@Composable
private fun rememberLocalInboxViewModel(coreClient: GoatCoreClient): InboxViewModel {
    val vmScope = remember(coreClient) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    return remember(coreClient, vmScope) {
        InboxViewModel(coreClient = coreClient, scope = vmScope)
    }
}

@Composable
private fun InboxEmptyState(
    connectionState: CoreConnectionState,
    isLoading: Boolean,
    feedbackMessage: String?,
    onDismissFeedback: () -> Unit,
    onOpenPairing: () -> Unit,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val presentation = resolveInboxEmptyPresentation(
        connectionState = connectionState,
        isLoading = isLoading,
    )
    val pairLabel = stringResource(R.string.action_pair_machine)
    val (primaryLabel, onPrimaryClick, secondaryLabel, onSecondaryClick) = when {
        presentation.showRetry && presentation.showPairing && presentation.retryIsPrimary ->
            Quad("Retry", onRetry, pairLabel, onOpenPairing)
        presentation.showRetry && presentation.showPairing ->
            Quad(pairLabel, onOpenPairing, "Retry", onRetry)
        presentation.showRetry ->
            Quad("Retry", onRetry, null, null)
        presentation.showPairing ->
            Quad(pairLabel, onOpenPairing, null, null)
        else -> Quad(null, null, null, null)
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
                icon = if (presentation.isError) Icons.Outlined.ErrorOutline else Icons.Outlined.Inbox,
                headline = presentation.headline,
                detail = presentation.detail,
                primaryLabel = primaryLabel,
                onPrimaryClick = onPrimaryClick,
                secondaryLabel = secondaryLabel,
                onSecondaryClick = onSecondaryClick,
                isLoading = presentation.isLoading,
            )
        }
    }
}

private data class Quad(
    val primaryLabel: String?,
    val onPrimaryClick: (() -> Unit)?,
    val secondaryLabel: String?,
    val onSecondaryClick: (() -> Unit)?,
)
