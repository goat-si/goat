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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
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
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.features.snooze.CustomSnoozeSheet
import si.goat.mobile.ui.theme.GoatTheme

@Composable
fun InboxScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    viewModel: InboxViewModel? = null,
    modifier: Modifier = Modifier,
) {
    val activeViewModel = viewModel ?: rememberLocalInboxViewModel(coreClient)
    val state by activeViewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    var snoozingItemId by remember { mutableStateOf<String?>(null) }

    snoozingItemId?.let { targetItemId ->
        CustomSnoozeSheet(
            onClose = { snoozingItemId = null },
            onSnooze = { snoozedUntil -> activeViewModel.snooze(targetItemId, snoozedUntil) },
        )
    }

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
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item(key = "inbox-buckets", contentType = "bucket-bar") {
            InboxBucketBar(
                state = state,
                onSelectBucket = activeViewModel::selectBucketFilter,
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

        if (state.sections.isEmpty()) {
            item(key = "inbox-bucket-empty", contentType = "empty") {
                GoatStateCard(
                    icon = Icons.Outlined.Inbox,
                    headline = "Nothing in ${state.selectedBucketFilter?.label ?: "this view"}",
                    detail = "Switch to All buckets to see running jobs, completed summaries, or snoozed items.",
                    primaryLabel = "Show all",
                    onPrimaryClick = { activeViewModel.selectBucketFilter(null) },
                )
            }
        } else {
            state.sections.forEach { section ->
                item(key = "bucket:${section.bucket.name}", contentType = "bucket-header") {
                    InboxBucketHeader(
                        bucket = section.bucket,
                        count = section.items.size,
                    )
                }
                items(
                    items = section.items,
                    key = { item -> "inbox:${item.id}" },
                    contentType = { item -> item.kind },
                ) { item ->
                    InboxItemCard(
                        item = item,
                        draftAnswer = state.draftAnswers[item.id].orEmpty(),
                        isInFlight = item.id in state.inFlightItemIds,
                        onOpen = { onOpenThread(item.threadId) },
                        onRespond = { approve -> activeViewModel.respondApproval(item, approve) },
                        onDraftAnswerChange = { value -> activeViewModel.updateDraftAnswer(item.id, value) },
                        onSubmitAnswer = { explicit -> activeViewModel.submitAnswer(item.id, explicit) },
                        onSnooze = { snoozingItemId = item.id },
                        onUnsnooze = { activeViewModel.unsnooze(item.id) },
                        onMarkRead = { activeViewModel.markRead(item.id) },
                    )
                }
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
