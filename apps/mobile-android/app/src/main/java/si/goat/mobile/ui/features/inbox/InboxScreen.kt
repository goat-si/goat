package si.goat.mobile.ui.features.inbox

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Inbox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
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
import si.goat.mobile.ui.theme.GoatTheme

@Composable
fun InboxScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val vmScope = remember(coreClient) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    val viewModel = remember(coreClient, vmScope) {
        InboxViewModel(coreClient = coreClient, scope = vmScope)
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors

    if (state.allItems.isEmpty()) {
        InboxEmptyState(
            connectionState = state.connectionState,
            isLoading = state.isLoading,
            onOpenPairing = onOpenPairing,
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
                onSelectBucket = viewModel::selectBucketFilter,
                onMarkAllRead = viewModel::markAllRead,
            )
        }

        if (state.feedbackMessage != null) {
            item(key = "inbox-feedback", contentType = "feedback-banner") {
                GoatFeedbackBanner(
                    message = state.feedbackMessage.orEmpty(),
                    isWarning = true,
                    onDismiss = viewModel::dismissFeedback,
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
                    onPrimaryClick = { viewModel.selectBucketFilter(null) },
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
                        onOpen = { onOpenThread(item.threadId) },
                        onRespond = { approve -> viewModel.respondApproval(item.id, approve) },
                        onDraftAnswerChange = { value -> viewModel.updateDraftAnswer(item.id, value) },
                        onSubmitAnswer = { explicit -> viewModel.submitAnswer(item.id, explicit) },
                        onSnooze = { viewModel.snooze(item.id, "1h") },
                        onUnsnooze = { viewModel.unsnooze(item.id) },
                        onMarkRead = { viewModel.markRead(item.id) },
                    )
                }
            }
        }
    }
}

@Composable
private fun InboxEmptyState(
    connectionState: CoreConnectionState,
    isLoading: Boolean,
    onOpenPairing: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val isUnbound = connectionState is CoreConnectionState.Unbound
    val headline = when {
        isLoading -> "Loading inbox"
        isUnbound -> "Inbox awaiting connection"
        else -> "All caught up"
    }
    val detail = when {
        isLoading -> "Checking approvals, questions, and running threads."
        isUnbound -> (connectionState as CoreConnectionState.Unbound).reason
        else -> "Approvals, questions, failures, and completed handoffs appear here by priority."
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        GoatStateCard(
            icon = Icons.Outlined.Inbox,
            headline = headline,
            detail = detail,
            primaryLabel = if (isUnbound && !isLoading) stringResource(R.string.action_pair_machine) else null,
            onPrimaryClick = if (isUnbound && !isLoading) onOpenPairing else null,
            isLoading = isLoading,
        )
    }
}
